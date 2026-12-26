//! Unpadded tokenization preserves offsets and true lengths. Build a bounded
//! padded matrix immediately before each forward, shared by every backend.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use textflow_models::{Model, Task};
use textflow_neural::Input;
use tokenizers::{
    Encoding, PostProcessor, Tokenizer, TruncationParams, utils::truncation::truncate_encodings,
};

const TEXT_BYTES: usize = 256 * 1024;
const PADDED_TOKENS: usize = 8192;
// A legal long-context sequence can still require several GiB of activation
// memory. Ask the host to split the original text before allocating attention.
const SINGLE_SEQUENCE_TOKENS: usize = 2048;
const ATTENTION_CELLS: usize = SINGLE_SEQUENCE_TOKENS * SINGLE_SEQUENCE_TOKENS;

#[derive(Deserialize)]
struct Config {
    pad_token_id: i32,
    max_position_embeddings: usize,
}

pub struct Encoder {
    tokenizer: Tokenizer,
    model: &'static Model,
    pad: i32,
}

pub struct Encoded {
    pub value: Encoding,
    pub truncated: bool,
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
            tokenizer,
            pad: config.pad_token_id,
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
        // Drop overflow before applying a paired template: expanding every
        // combination of independent overflow windows is quadratic in length.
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
        let value = self
            .tokenizer
            .post_process(a, b, true)
            .map_err(anyhow::Error::from_boxed)?;
        ensure!(
            !value.is_empty() && value.len() <= model.max_tokens,
            "分词后超过模型长度"
        );
        let truncated = truncated || value.len() > SINGLE_SEQUENCE_TOKENS;
        Ok(Encoded { value, truncated })
    }

    pub fn tokenize(&self, items: &[Input]) -> Result<Vec<Encoded>> {
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                self.encode(item)
                    .with_context(|| format!("第 {} 条输入无效", i + 1))
            })
            .collect()
    }

    pub fn pad(&self, rows: &[Encoded]) -> Padded {
        pad(rows, self.pad)
    }
}

fn pad(rows: &[Encoded], pad: i32) -> Padded {
    let t = rows.iter().map(|r| r.value.len()).max().unwrap_or_default();
    let size = rows.len() * t;
    let mut ids = vec![pad; size];
    let mut segments = vec![0; size];
    let mut mask = vec![0; size];
    for (row, item) in rows.iter().enumerate() {
        let enc = &item.value;
        let start = row * t;
        for (i, &id) in enc.get_ids().iter().enumerate() {
            ids[start + i] = id as i32;
            segments[start + i] = enc.get_type_ids()[i] as i32;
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

/// Number of consecutive rows to consume and whether to execute a forward.
/// An overflow is a request for smaller windows, never a partial prediction.
/// Keep normal batches unchanged and process mixed batches in original order.
pub fn group_plan(rows: &[Encoded]) -> (usize, bool) {
    if rows.is_empty() || rows[0].truncated {
        return (rows.iter().take_while(|row| row.truncated).count(), false);
    }
    let mut width = 0;
    for (i, row) in rows.iter().enumerate() {
        if row.truncated {
            return (i, true);
        }
        width = width.max(row.value.len());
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
    use tokenizers::Token;
    fn row(len: usize) -> Encoded {
        let tokens = (0..len)
            .map(|i| Token {
                id: 42,
                value: String::new(),
                offsets: (i, i + 1),
            })
            .collect();
        Encoded {
            value: Encoding::from_tokens(tokens, 0),
            truncated: false,
        }
    }

    #[test]
    fn padding_is_model_specific_and_not_counted() {
        let m = pad(&[row(2), row(1)], 1);
        assert_eq!(m.shape, [2, 2]);
        assert_eq!(m.ids, [42, 42, 42, 1]);
        assert_eq!(m.mask, [1, 1, 1, 0]);
        assert!(m.column("other").is_err());
    }

    #[test]
    fn one_long_document_does_not_expand_a_whole_batch() {
        assert_eq!(group_plan(&[row(30), row(500), row(2048)]), (2, true));
        assert_eq!(group_plan(&[row(2048), row(10)]), (1, true));
        assert_eq!(group_plan(&[row(12), row(3)]), (2, true));
    }

    #[test]
    fn overflow_never_enters_a_forward() {
        let overflow = |len| Encoded {
            truncated: true,
            ..row(len)
        };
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
}
