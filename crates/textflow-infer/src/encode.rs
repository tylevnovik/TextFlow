//! Unpadded tokenization preserves offsets and true lengths. Includes a
//! conservative, bitwise-exact fast path for standard BERT WordPiece models
//! (single text, no pairs), falling back to `tokenizers` for anything else.
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use textflow_models::{Model, Task};
use textflow_neural::Input;
use tokenizers::{
    Encoding, PostProcessor, Tokenizer, TruncationParams, utils::truncation::truncate_encodings,
};

const TEXT_BYTES: usize = 256 * 1024;
pub(crate) const PADDED_TOKENS: usize = 8192;
const SINGLE_SEQUENCE_TOKENS: usize = 2048;
pub(crate) const ATTENTION_CELLS: usize = SINGLE_SEQUENCE_TOKENS * SINGLE_SEQUENCE_TOKENS;

#[derive(Deserialize)]
struct Config {
    pad_token_id: i32,
    max_position_embeddings: usize,
}

/// Lightweight encoded sequence. Non-NER tasks omit offsets & special masks.
pub struct Encoded {
    ids: Vec<u32>,
    type_ids: Vec<u32>,
    offsets: Vec<(usize, usize)>,
    special: Vec<u8>,
    pub truncated: bool,
}

impl Encoded {
    #[inline]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    #[inline]
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }

    #[inline]
    pub fn type_ids(&self) -> &[u32] {
        &self.type_ids
    }

    #[inline]
    pub fn offsets(&self) -> &[(usize, usize)] {
        &self.offsets
    }

    #[inline]
    pub fn special(&self) -> &[u8] {
        &self.special
    }

    pub fn from_encoding(enc: Encoding, truncated: bool, need_offsets: bool) -> Self {
        let offsets = if need_offsets {
            enc.get_offsets().to_vec()
        } else {
            Vec::new()
        };
        let special = if need_offsets {
            enc.get_special_tokens_mask()
                .iter()
                .map(|&v| v as u8)
                .collect()
        } else {
            Vec::new()
        };
        Self {
            ids: enc.get_ids().to_vec(),
            type_ids: enc.get_type_ids().to_vec(),
            offsets,
            special,
            truncated,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_row(len: usize, truncated: bool) -> Self {
        Self {
            ids: vec![42; len],
            type_ids: vec![0; len],
            offsets: (0..len).map(|i| (i, i + 1)).collect(),
            special: vec![0; len],
            truncated,
        }
    }
}

/// Exact fast-path WordPiece encoder for standard single-sequence BERT models.
struct FastWordPiece {
    bmp: Box<[u32; 65536]>,
    vocab: HashMap<Box<str>, u32>,
    cls_id: u32,
    sep_id: u32,
    unk_id: u32,
    lowercase: bool,
    max_word_chars: usize,
}

impl FastWordPiece {
    fn from_tokenizer_json(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 2 * 1024 * 1024 {
            return None;
        }
        let head = &bytes[..bytes.len().min(8192)];
        if !head
            .windows(b"BertNormalizer".len())
            .any(|w| w == b"BertNormalizer")
        {
            return None;
        }
        let root: Value = serde_json::from_slice(bytes).ok()?;
        let norm = root.get("normalizer")?;
        if norm.get("type")?.as_str()? != "BertNormalizer"
            || !norm.get("clean_text")?.as_bool()?
            || !norm.get("handle_chinese_chars")?.as_bool()?
            || !norm.get("strip_accents").is_none_or(Value::is_null)
        {
            return None;
        }
        let lowercase = norm.get("lowercase")?.as_bool()?;
        if root.get("pre_tokenizer")?.get("type")?.as_str()? != "BertPreTokenizer" {
            return None;
        }
        let post = root.get("post_processor")?;
        if post.get("type")?.as_str()? != "TemplateProcessing" {
            return None;
        }
        let single = post.get("single")?.as_array()?;
        if single.len() != 3 {
            return None;
        }
        if single[0].get("SpecialToken")?.get("id")?.as_str()? != "[CLS]"
            || single[0].get("SpecialToken")?.get("type_id")?.as_u64()? != 0
            || single[1].get("Sequence")?.get("id")?.as_str()? != "A"
            || single[1].get("Sequence")?.get("type_id")?.as_u64()? != 0
            || single[2].get("SpecialToken")?.get("id")?.as_str()? != "[SEP]"
            || single[2].get("SpecialToken")?.get("type_id")?.as_u64()? != 0
        {
            return None;
        }
        let cls_id = post
            .get("special_tokens")?
            .get("[CLS]")?
            .get("ids")?
            .get(0)?
            .as_u64()? as u32;
        let sep_id = post
            .get("special_tokens")?
            .get("[SEP]")?
            .get("ids")?
            .get(0)?
            .as_u64()? as u32;
        let model = root.get("model")?;
        if model.get("type")?.as_str()? != "WordPiece"
            || model.get("continuing_subword_prefix")?.as_str()? != "##"
        {
            return None;
        }
        let max_word_chars = model.get("max_input_chars_per_word")?.as_u64()? as usize;
        let unk_token = model.get("unk_token")?.as_str()?;
        let vocab_obj = model.get("vocab")?.as_object()?;
        let unk_id = vocab_obj.get(unk_token)?.as_u64()? as u32;

        // Reject any added token that isn't a bracketed special token, since
        // the fast path skips `[`/`]` and bypasses the added-token automaton.
        if let Some(added) = root.get("added_tokens").and_then(Value::as_array) {
            for entry in added {
                let is_special = entry
                    .get("special")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let content = entry.get("content").and_then(Value::as_str)?;
                if !is_special || !content.starts_with('[') || !content.ends_with(']') {
                    return None;
                }
            }
        }
        let mut bmp = vec![u32::MAX; 65536].into_boxed_slice();
        let bmp_arr: &mut [u32; 65536] = (&mut *bmp).try_into().ok()?;
        let mut vocab = HashMap::with_capacity(vocab_obj.len());
        for (tok, id_val) in vocab_obj {
            let id = id_val.as_u64()? as u32;
            let mut chars = tok.chars();
            if let (Some(ch), None) = (chars.next(), chars.next())
                && (ch as u32) < 65536
            {
                bmp_arr[ch as usize] = id;
            }
            vocab.insert(tok.clone().into_boxed_str(), id);
        }
        let bmp_boxed: Box<[u32; 65536]> = bmp.try_into().ok()?;
        Some(Self {
            bmp: bmp_boxed,
            vocab,
            cls_id,
            sep_id,
            unk_id,
            lowercase,
            max_word_chars,
        })
    }

    #[inline]
    fn is_cjk_char(ch: char) -> bool {
        (0x4E00..=0x9FFF).contains(&(ch as u32))
    }

    #[inline]
    fn is_safe_cjk_punct(ch: char) -> bool {
        matches!(
            ch,
            '，' | '。'
                | '！'
                | '？'
                | '；'
                | '：'
                | '、'
                | '（'
                | '）'
                | '《'
                | '》'
                | '【'
                | '】'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '『'
                | '』'
                | '—'
                | '…'
                | '·'
        )
    }

    /// Encode `text` if every character falls inside the strictly verified
    /// fast-path whitelist and does not exceed `max_tokens`.
    /// Returns `None` to fall back cleanly to `tokenizers::Tokenizer`.
    fn encode_single(&self, text: &str, max_tokens: usize, need_offsets: bool) -> Option<Encoded> {
        let bytes = text.as_bytes();
        let est = bytes.len().min(max_tokens).saturating_add(2);
        let mut ids = Vec::with_capacity(est);
        ids.push(self.cls_id);
        let mut offsets = if need_offsets {
            Vec::with_capacity(est)
        } else {
            Vec::new()
        };
        if need_offsets {
            offsets.push((0, 0));
        }
        let mut special = if need_offsets {
            Vec::with_capacity(est)
        } else {
            Vec::new()
        };
        if need_offsets {
            special.push(1);
        }

        let mut word_buf = String::new();
        let mut sub_buf = String::new();
        let mut i = 0;
        let len = bytes.len();
        while i < len {
            let b = bytes[i];
            if b < 0x80 {
                if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                    i += 1;
                    continue;
                }
                if b < 0x20 || b == 0x7F || b == b'[' || b == b']' {
                    return None;
                }
                if b.is_ascii_punctuation() {
                    let id = self.bmp[b as usize];
                    let tok_id = if id != u32::MAX { id } else { self.unk_id };
                    ids.push(tok_id);
                    if need_offsets {
                        offsets.push((i, i + 1));
                        special.push(0);
                    }
                    if ids.len() >= max_tokens {
                        return None;
                    }
                    i += 1;
                    continue;
                }
                // Contiguous ASCII alphanumeric run -> greedy WordPiece.
                let start = i;
                while i < len {
                    let c = bytes[i];
                    if c.is_ascii_alphanumeric() {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let word = &text[start..i];
                if word.len() > self.max_word_chars {
                    ids.push(self.unk_id);
                    if need_offsets {
                        offsets.push((start, i));
                        special.push(0);
                    }
                    if ids.len() >= max_tokens {
                        return None;
                    }
                    continue;
                }
                let slice = if self.lowercase && word.bytes().any(|c| c.is_ascii_uppercase()) {
                    word_buf.clear();
                    word_buf.push_str(word);
                    word_buf.make_ascii_lowercase();
                    word_buf.as_str()
                } else {
                    word
                };
                if let Some(&id) = self.vocab.get(slice) {
                    ids.push(id);
                    if need_offsets {
                        offsets.push((start, i));
                        special.push(0);
                    }
                    if ids.len() >= max_tokens {
                        return None;
                    }
                } else if slice.len() == 1 {
                    ids.push(self.unk_id);
                    if need_offsets {
                        offsets.push((start, i));
                        special.push(0);
                    }
                    if ids.len() >= max_tokens {
                        return None;
                    }
                } else {
                    // Greedy longest-match subword split.
                    let saved_len = ids.len();
                    let saved_off = offsets.len();
                    let mut pos = 0;
                    let mut bad = false;
                    while pos < slice.len() {
                        let mut end = slice.len();
                        let mut matched = None;
                        while end > pos {
                            let cand = if pos == 0 {
                                &slice[pos..end]
                            } else {
                                sub_buf.clear();
                                sub_buf.push_str("##");
                                sub_buf.push_str(&slice[pos..end]);
                                sub_buf.as_str()
                            };
                            if let Some(&id) = self.vocab.get(cand) {
                                matched = Some(id);
                                break;
                            }
                            end -= 1;
                        }
                        if let Some(id) = matched {
                            ids.push(id);
                            if need_offsets {
                                offsets.push((start + pos, start + end));
                                special.push(0);
                            }
                            if ids.len() >= max_tokens {
                                return None;
                            }
                            pos = end;
                        } else {
                            bad = true;
                            break;
                        }
                    }
                    if bad {
                        ids.truncate(saved_len);
                        offsets.truncate(saved_off);
                        special.truncate(saved_off);
                        ids.push(self.unk_id);
                        if need_offsets {
                            offsets.push((start, i));
                            special.push(0);
                        }
                        if ids.len() >= max_tokens {
                            return None;
                        }
                    }
                }
            } else {
                // Non-ASCII UTF-8 char
                let ch = text[i..].chars().next()?;
                let clen = ch.len_utf8();
                if ch == '\u{3000}' {
                    i += clen;
                    continue;
                }
                if Self::is_cjk_char(ch) || Self::is_safe_cjk_punct(ch) {
                    let id = self.bmp[ch as usize];
                    let tok_id = if id != u32::MAX { id } else { self.unk_id };
                    ids.push(tok_id);
                    if need_offsets {
                        offsets.push((i, i + clen));
                        special.push(0);
                    }
                    if ids.len() >= max_tokens {
                        return None;
                    }
                    i += clen;
                } else {
                    return None;
                }
            }
        }
        if ids.len() + 1 > max_tokens {
            return None;
        }
        ids.push(self.sep_id);
        if need_offsets {
            offsets.push((0, 0));
            special.push(1);
        }
        let type_ids = vec![0u32; ids.len()];
        Some(Encoded {
            ids,
            type_ids,
            offsets,
            special,
            truncated: false,
        })
    }
}

pub struct Encoder {
    tokenizer: Tokenizer,
    fast_wp: Option<FastWordPiece>,
    model: &'static Model,
    pad: i32,
    need_offsets: bool,
}

pub struct Padded {
    pub shape: [usize; 2],
    ids: Vec<i32>,
    segments: Vec<i32>,
    mask: Vec<i32>,
}

impl Padded {
    pub fn column(&self, key: &str) -> Result<&[i32]> {
        match key {
            "input_ids" => Ok(&self.ids),
            "attention_mask" => Ok(&self.mask),
            "token_type_ids" => Ok(&self.segments),
            _ => bail!("模型存在不受支持的输入"),
        }
    }
    pub fn output_shape(&self, model: &Model) -> Vec<usize> {
        let [n, t] = self.shape;
        if matches!(model.task, Task::Embedding | Task::Ner) {
            vec![n, t, model.dimensions]
        } else {
            vec![n, model.dimensions]
        }
    }
    pub fn output_width(&self, model: &Model) -> usize {
        if matches!(model.task, Task::Embedding | Task::Ner) {
            self.shape[1] * model.dimensions
        } else {
            model.dimensions
        }
    }
}

impl Encoder {
    pub fn new(model: &'static Model, bytes: Vec<u8>, config: Vec<u8>) -> Result<Self> {
        let config: Config = serde_json::from_slice(&config).context("模型位置或填充配置无效")?;
        ensure!(
            model.max_tokens <= config.max_position_embeddings,
            "配置的最大长度超过模型限制"
        );
        let fast_wp = if !matches!(model.task, Task::ZeroShot | Task::Rerank) {
            FastWordPiece::from_tokenizer_json(&bytes)
        } else {
            None
        };
        let mut tokenizer = Tokenizer::from_bytes(&bytes).map_err(anyhow::Error::from_boxed)?;
        tokenizer.with_padding(None);
        tokenizer
            .with_truncation(None)
            .map_err(anyhow::Error::from_boxed)?;
        ensure!(
            tokenizer.get_post_processor().is_some(),
            "模型分词器缺少特殊词元模板"
        );
        Ok(Self {
            model,
            fast_wp,
            tokenizer,
            pad: config.pad_token_id,
            need_offsets: model.task == Task::Ner,
        })
    }

    fn encode(&self, item: &Input) -> Result<Encoded> {
        let model = self.model;
        ensure!(!item.text.trim().is_empty(), "待分析文本不能为空");
        ensure!(
            item.text.len() <= TEXT_BYTES
                && item.pair.as_ref().is_none_or(|x| x.len() <= TEXT_BYTES),
            "单段文本超过 256 KiB，请先分段"
        );
        if matches!(model.task, Task::ZeroShot | Task::Rerank) {
            ensure!(
                item.pair.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "模型需要输入一对文本"
            );
        } else {
            ensure!(item.pair.is_none(), "当前模型只接受单段文本");
        }
        let prefix = if item.query {
            &model.query_prefix
        } else {
            &model.document_prefix
        };
        let text = if prefix.is_empty() {
            std::borrow::Cow::Borrowed(item.text.as_str())
        } else {
            std::borrow::Cow::Owned(format!("{prefix}{}", item.text))
        };

        // Fast path for standard single-sequence BERT WordPiece.
        if item.pair.is_none()
            && let Some(fast) = &self.fast_wp
            && let Some(enc) = fast.encode_single(
                &text,
                model.max_tokens.min(SINGLE_SEQUENCE_TOKENS),
                self.need_offsets,
            )
        {
            return Ok(enc);
        }

        let encode = |s: &str| {
            self.tokenizer
                .encode(s, false)
                .map_err(anyhow::Error::from_boxed)
        };
        let a = encode(&text)?;
        let b = item.pair.as_deref().map(encode).transpose()?;
        let specials = self
            .tokenizer
            .get_post_processor()
            .context("缺少特殊词元模板")?
            .added_tokens(b.is_some());
        let budget = model
            .max_tokens
            .checked_sub(specials)
            .context("模型的最大长度不足")?;
        let truncated = a.len() + b.as_ref().map_or(0, Encoding::len) > budget;
        let (a, b) = if truncated {
            let (mut a, mut b) = truncate_encodings(
                a,
                b,
                &TruncationParams {
                    max_length: budget,
                    ..Default::default()
                },
            )
            .map_err(anyhow::Error::from_boxed)?;
            a.take_overflowing();
            if let Some(second) = b.as_mut() {
                second.take_overflowing();
            }
            (a, b)
        } else {
            (a, b)
        };
        let value = self
            .tokenizer
            .post_process(a, b, true)
            .map_err(anyhow::Error::from_boxed)?;
        ensure!(
            !value.is_empty() && value.len() <= model.max_tokens,
            "分词后超过模型长度"
        );
        let truncated = truncated || value.len() > SINGLE_SEQUENCE_TOKENS;
        Ok(Encoded::from_encoding(value, truncated, self.need_offsets))
    }

    pub fn tokenize(
        &self,
        items: &[Input],
        dispatch: Option<&rayon::ThreadPool>,
    ) -> Result<Vec<Encoded>> {
        let encode = |(i, item): (usize, &Input)| {
            self.encode(item)
                .with_context(|| format!("第 {} 条输入无效", i + 1))
        };
        if let Some(pool) = dispatch
            && items.len() >= 4
        {
            let rows: Vec<_> = pool.install(|| items.par_iter().enumerate().map(encode).collect());
            rows.into_iter().collect()
        } else {
            items.iter().enumerate().map(encode).collect()
        }
    }

    #[allow(dead_code)]
    pub fn pad(&self, rows: &[Encoded]) -> Padded {
        pad(rows, self.pad, 1, usize::MAX)
    }

    pub fn pad_aligned(&self, rows: &[Encoded], align: usize, max_tokens: usize) -> Padded {
        pad(rows, self.pad, align, max_tokens)
    }
}

fn pad(rows: &[Encoded], pad: i32, align: usize, max_tokens: usize) -> Padded {
    let mut t = rows.iter().map(|r| r.len()).max().unwrap_or_default();
    if align > 1 && t > 0 {
        t = t.next_multiple_of(align).min(max_tokens.max(t));
    }
    let size = rows.len() * t;
    let mut ids = vec![pad; size];
    let mut segments = vec![0; size];
    let mut mask = vec![0; size];
    for (row, item) in rows.iter().enumerate() {
        let start = row * t;
        for (i, &id) in item.ids().iter().enumerate() {
            ids[start + i] = id as i32;
            segments[start + i] = item.type_ids()[i] as i32;
            mask[start + i] = 1;
        }
    }
    Padded {
        shape: [rows.len(), t],
        ids,
        segments,
        mask,
    }
}

pub fn group_plan(rows: &[Encoded]) -> (usize, bool) {
    if rows.is_empty() || rows[0].truncated {
        return (rows.iter().take_while(|row| row.truncated).count(), false);
    }
    let mut width = 0;
    for (i, row) in rows.iter().enumerate() {
        if row.truncated {
            return (i, true);
        }
        width = width.max(row.len());
        let tokens = (i + 1) * width;
        if i > 0 && (tokens > PADDED_TOKENS || tokens * width > ATTENTION_CELLS) {
            return (i, true);
        }
    }
    (rows.len(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(len: usize) -> Encoded {
        Encoded::test_row(len, false)
    }

    #[test]
    fn padding_is_model_specific_and_not_counted() {
        let m = pad(&[row(2), row(1)], 1, 1, usize::MAX);
        assert_eq!(m.shape, [2, 2]);
        assert_eq!(m.ids, [42, 42, 42, 1]);
        assert_eq!(m.mask, [1, 1, 1, 0]);
        assert!(m.column("other").is_err());
    }

    #[test]
    fn pad_aligned_rounds_up_within_max_tokens() {
        let m = pad(&[row(17), row(5)], 0, 16, 512);
        assert_eq!(m.shape, [2, 32]);
        assert_eq!(m.mask[16], 1);
        assert_eq!(m.mask[17], 0);
        assert_eq!(m.ids[31], 0);
        let capped = pad(&[row(509), row(1)], 0, 16, 512);
        assert_eq!(capped.shape, [2, 512]);
    }

    #[test]
    fn one_long_document_does_not_expand_a_whole_batch() {
        assert_eq!(group_plan(&[row(30), row(500), row(2048)]), (2, true));
        assert_eq!(group_plan(&[row(2048), row(10)]), (1, true));
        assert_eq!(group_plan(&[row(12), row(3)]), (2, true));
    }

    #[test]
    fn overflow_never_enters_a_forward() {
        let overflow = |len| Encoded::test_row(len, true);
        let mixed = [row(5), overflow(512), row(17)];
        assert_eq!(group_plan(&mixed), (1, true));
        assert_eq!(group_plan(&mixed[1..]), (1, false));
        assert_eq!(group_plan(&mixed[2..]), (1, true));
        assert_eq!(group_plan(&[overflow(512), overflow(512)]), (2, false));
        assert_eq!(group_plan(&[overflow(8192), row(1)]), (1, false));
        assert_eq!(group_plan(&[row(2048), overflow(2049)]), (1, true));
        assert_eq!(group_plan(&[overflow(2049)]), (1, false));
        assert_eq!(group_plan(&[]), (0, false));
    }

    #[test]
    fn fast_wordpiece_matches_tokenizers_on_edge_cases() {
        let json = r###"{
          "version": "1.0",
          "truncation": null,
          "padding": null,
          "added_tokens": [
            {"id": 0, "content": "[PAD]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
            {"id": 1, "content": "[UNK]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
            {"id": 2, "content": "[CLS]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
            {"id": 3, "content": "[SEP]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true}
          ],
          "normalizer": {"type": "BertNormalizer", "clean_text": true, "handle_chinese_chars": true, "strip_accents": null, "lowercase": true},
          "pre_tokenizer": {"type": "BertPreTokenizer"},
          "post_processor": {
            "type": "TemplateProcessing",
            "single": [
              {"SpecialToken": {"id": "[CLS]", "type_id": 0}},
              {"Sequence": {"id": "A", "type_id": 0}},
              {"SpecialToken": {"id": "[SEP]", "type_id": 0}}
            ],
            "pair": [
              {"SpecialToken": {"id": "[CLS]", "type_id": 0}},
              {"Sequence": {"id": "A", "type_id": 0}},
              {"SpecialToken": {"id": "[SEP]", "type_id": 0}},
              {"Sequence": {"id": "B", "type_id": 1}},
              {"SpecialToken": {"id": "[SEP]", "type_id": 1}}
            ],
            "special_tokens": {
              "[CLS]": {"id": "[CLS]", "ids": [2], "tokens": ["[CLS]"]},
              "[SEP]": {"id": "[SEP]", "ids": [3], "tokens": ["[SEP]"]}
            }
          },
          "decoder": null,
          "model": {
            "type": "WordPiece",
            "unk_token": "[UNK]",
            "continuing_subword_prefix": "##",
            "max_input_chars_per_word": 100,
            "vocab": {
              "[PAD]": 0, "[UNK]": 1, "[CLS]": 2, "[SEP]": 3,
              "中": 4, "文": 5, "北": 6, "京": 7,
              "hello": 8, "he": 9, "##llo": 10, "##l": 11,
              ",": 12, "，": 13, "2026": 14, "a": 15, "!": 16
            }
          }
        }"###;
        let fast = FastWordPiece::from_tokenizer_json(json.as_bytes()).unwrap();
        let tok = Tokenizer::from_bytes(json.as_bytes()).unwrap();
        for text in [
            "中文北京",
            "Hello, world!",
            "hello 2026，中文!",
            "HELLO HELLO!",
            "  中文   a,b  ",
            "unseenword",
            "hel",
            "中文[CLS]北京",
            "中文“北京”",
            "中文‘南京’「上海」『深圳』—…·\u{3000}Hello!",
            "🚄中文",
            "café中文",
            "中".repeat(20).leak(),
        ] {
            if let Some(f) = fast.encode_single(text, 64, true) {
                let r = tok.encode(text, true).unwrap();
                assert_eq!(f.ids(), r.get_ids(), "ids mismatch for {text:?}");
                assert_eq!(
                    f.type_ids(),
                    r.get_type_ids(),
                    "type_ids mismatch for {text:?}"
                );
                assert_eq!(
                    f.offsets(),
                    r.get_offsets(),
                    "offsets mismatch for {text:?}"
                );
                assert_eq!(
                    f.special()
                        .iter()
                        .map(|&v| u32::from(v))
                        .collect::<Vec<_>>(),
                    r.get_special_tokens_mask(),
                    "special mismatch for {text:?}"
                );
            }
        }
        // Bracket literal and emoji must fall back.
        assert!(fast.encode_single("中文[CLS]北京", 64, true).is_none());
        assert!(fast.encode_single("🚄中文", 64, true).is_none());
        assert!(fast.encode_single("中文", 3, true).is_none());
        // Over-2MiB files and non-special added tokens must be rejected.
        assert!(FastWordPiece::from_tokenizer_json(&vec![b' '; 2 * 1024 * 1024 + 1]).is_none());
        let bad_added = br#"{"normalizer":{"type":"BertNormalizer","clean_text":true,"handle_chinese_chars":true,"strip_accents":null,"lowercase":true},"added_tokens":[{"id":1,"content":"foo","special":false}]}"#;
        assert!(FastWordPiece::from_tokenizer_json(bad_added).is_none());
    }
}
