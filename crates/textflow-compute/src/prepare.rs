mod filter;
mod program;
mod substitutions;
pub(crate) mod versions;
mod words;
use crate::{
    Audit, ConflictResolution, Document, Kind, LanguageMode, NormalizationOrder, Options,
    PhraseMatching, Preparation, Rule, Stage, TokenizerBackend,
};
use anyhow::{Context, Result, ensure};
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use jieba_rs::Jieba;
pub use program::ProgramCache;
use regex::Regex;
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock, OnceLock},
};
pub(crate) use substitutions::pattern;
pub(crate) use words::phrase_labels;
pub use words::{PhrasePreview, phrase_key, preview_phrase};

macro_rules! pattern {
    ($name:ident, $pattern:literal) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("built-in pattern"));
    };
}
pattern!(HTML, r"<[^>]+>");
pattern!(URLS, r"https?://\S+|www\.\S+");
pattern!(MAIL, r"\b[\w.-]+@[\w.-]+\.\w+\b");
pattern!(PHONE, r"\b(?:\+?\d[\d -]{7,}\d)\b");
pattern!(EMOJI, r"[\x{10000}-\x{10ffff}]");
pattern!(EMOJI_SYMBOLS, r"[\x{10000}-\x{10ffff}&&\p{Emoji}]");
pattern!(SPECIAL, r"[^\w\s一-鿿-]");
pattern!(
    DATE,
    r"\b(?:\d{4}[-/年.]\d{1,2}[-/月.]\d{1,2}日?|\d{1,2}[:：]\d{2}(?::\d{2})?)\b"
);
pattern!(NUMBERS, r"\d+(?:\.\d+)?");
pattern!(DIGITS, r"^\d+$");
pattern!(CJK, r"[一-鿿]");
pattern!(TOKEN, r"[一-鿿]+|[A-Za-z0-9_]+(?:[-/][A-Za-z0-9_]+)*");
pattern!(
    UNICODE_TOKEN,
    r"\p{Han}+|[\w&&\P{Han}]+(?:[-/][\w&&\P{Han}]+)*"
);
pattern!(HAS_HAN, r"\p{Han}");
pattern!(ENGLISH, r"^[\p{Latin}\p{M}0-9_/-]+$");
pattern!(UNRECOGNIZED, r"[\p{L}\p{M}\p{N}\p{S}]");
pattern!(CAMEL, r"([a-z])([A-Z])");

pub(crate) fn has_han(text: &str) -> bool {
    !text.is_ascii() && HAS_HAN.is_match(text)
}

fn missed(gap: &str) -> usize {
    if gap.is_empty() || gap == " " {
        0
    } else {
        UNRECOGNIZED.find_iter(gap).count()
    }
}

// The embedded OpenCC converter owns mutable scratch space. Initialize
// lazily per thread and reuse it across documents without a global lock.
thread_local! {
    static SIMPLIFIED: zhhz::Converter = zhhz::Converter::new(zhhz::Config::T2s);
}

#[derive(Default, Clone)]
pub(crate) struct Prepared {
    pub id: Arc<str>,
    pub year: Option<i64>,
    pub source: Arc<str>,
    pub institution: Option<Arc<str>>,
    pub title: Arc<str>,
    pub keyword_field: Option<Arc<str>>,
    pub synthetic_title: bool,
    pub tokens: Vec<String>,
    /// In an ordered raw stream the tokenizer appends generated n-grams
    /// after the original tokens. Keep the split through mapping/filtering.
    pub(crate) keyword_end: Option<usize>,
    /// Derived after filtering, shared across keyword passes, never cached.
    pub keyword_gaps: Vec<bool>,
    pub phrases: Vec<String>,
    pub audit: Vec<Audit>,
    pub preview: Option<Box<serde_json::Value>>,
    pub early: EarlyDrops,
}

/// Store only counts available before any corpus-dependent filtering. A
/// cache hit can be reused with different thresholds and an entirely new DF.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct EarlyDrops {
    input_empty: bool,
    clean_empty: bool,
    normalized_empty: bool,
    unrecognized: usize,
    language: usize,
    before_filter_length: usize,
    exclusion: usize,
    stopwords: usize,
}

impl EarlyDrops {
    pub fn empty(&self) -> bool {
        *self == Self::default()
    }
    fn summary(&self, after_dictionary: usize) -> Preparation {
        let tokenized = after_dictionary + self.exclusion + self.stopwords;
        Preparation {
            input_documents: usize::from(!self.input_empty),
            clean_documents: usize::from(!self.clean_empty),
            normalized_documents: usize::from(!self.normalized_empty),
            tokenized_documents: usize::from(tokenized > 0),
            tokenized_terms: tokenized,
            dictionary_documents: usize::from(after_dictionary > 0),
            dictionary_terms: after_dictionary,
            unrecognized: self.unrecognized,
            language: self.language,
            before_filter_length: self.before_filter_length,
            exclusion: self.exclusion,
            stopwords: self.stopwords,
            ..Default::default()
        }
    }
}

/// Only per-document work. Corpus-wide filters run on a private copy for
/// each consumer, including when two paths reuse the same tokenizer.
#[derive(Clone)]
pub(crate) struct BeforeFilter {
    pub docs: Vec<Prepared>,
    pub enabled: usize,
    single: Arc<HashSet<String>>,
}

impl BeforeFilter {
    pub(crate) fn single_weight(&self) -> usize {
        // Each entry contains exactly one Unicode scalar (at most four bytes).
        self.single.capacity() * (size_of::<String>() + 24)
    }
}

struct Phrase {
    row: usize,
    target: String,
    pattern: OnceLock<Result<Regex, regex::Error>>,
}

enum Piece<'a> {
    Text(&'a str, usize),
    Protected(&'a str, &'a Phrase),
}

/// Indexed after corpus selection. Only immutable raw bodies in the same
/// request can match. A fixed per-row allowance keeps retention independent
/// of worker completion order.
pub(crate) struct Prefix {
    rows: Vec<OnceLock<Normalized>>,
    limit: usize,
    used: std::sync::atomic::AtomicBool,
}
struct Normalized {
    raw: Arc<str>,
    id: Arc<str>,
    text: String,
    clean: Option<String>,
    early: EarlyDrops,
    audit: Vec<Audit>,
}
impl Prefix {
    pub fn new(limit: usize) -> Self {
        Self {
            rows: vec![],
            limit,
            used: false.into(),
        }
    }
    pub fn allocate(&mut self, count: usize) {
        if self.rows.is_empty()
            && count > 0
            && self.limit / count > size_of::<OnceLock<Normalized>>()
        {
            self.limit = self.limit / count - size_of::<OnceLock<Normalized>>();
            self.rows.resize_with(count, OnceLock::new);
        }
    }
    pub fn used(&self) -> bool {
        self.used.load(std::sync::atomic::Ordering::Relaxed)
    }
}

pub(crate) struct Program<'a> {
    options: &'a Options,
    stage: Stage,
    rules: &'a [Rule],
    compiled: Arc<Compiled>,
}

// Rule indices always refer to the same immutable slice. Keeping indices
// instead of borrowed entries allows one request to lend the code to another
// without self-referential data or copying the rule/audit strings.
struct Compiled {
    substitutions: Vec<(substitutions::RuleRegex, usize)>,
    phrases: Vec<Phrase>,
    index: textflow_kernels::phrases::PhraseIndex,
    entries: HashMap<Kind, HashMap<Box<str>, usize>>,
    phrase_aliases: HashMap<String, String>,
    lemma_exceptions: HashSet<String>,
    single: Arc<HashSet<String>>,
    jieba: Option<Arc<Jieba>>,
    enabled_rules: usize,
}

/// Most dictionary labels are already lower-case or entirely Han. Keep
/// references into the immutable request for those entries. Non-trivial
/// Unicode casing (including titlecase characters) stays with the standard library.
fn lower(s: &str) -> Cow<'_, str> {
    if s.chars()
        .all(|c| (c.is_ascii() && !c.is_ascii_uppercase()) || ('一'..='鿿').contains(&c))
    {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.to_lowercase())
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
#[inline]
fn is_builtin_punct(c: char) -> bool {
    matches!(
        c,
        '，' | '、' | '；' | '：' | '。' | '！' | '？' | '!' | '?' | ',' | '.' | ';' | ':'
    )
}

#[inline]
fn is_special_char(c: char) -> bool {
    if c.is_ascii() {
        !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c.is_whitespace())
    } else if ('\u{4e00}'..='\u{9fff}').contains(&c) || c.is_whitespace() {
        false
    } else if matches!(
        c,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '（'
            | '）'
            | '《'
            | '》'
            | '【'
            | '】'
            | '「'
            | '」'
            | '『'
            | '』'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '—'
            | '…'
            | '·'
            | '～'
            | '￥'
            | '〔'
            | '〕'
            | '〈'
            | '〉'
            | '＋'
            | '＝'
            | '／'
            | '｜'
            | '＊'
            | '＆'
            | '％'
            | '＃'
            | '＠'
            | '＾'
            | '｀'
    ) {
        true
    } else {
        let mut buf = [0u8; 4];
        SPECIAL.is_match(c.encode_utf8(&mut buf))
    }
}

fn clean(mut s: String, options: &Options) -> String {
    if options.strip_html
        && s.as_bytes().contains(&b'<')
        && let Cow::Owned(cleaned) = HTML.replace_all(&s, " ")
    {
        s = cleaned;
    }
    if options.strip_urls
        && (s.contains("://") || s.contains("www."))
        && let Cow::Owned(cleaned) = URLS.replace_all(&s, " ")
    {
        s = cleaned;
    }
    if options.strip_email
        && s.as_bytes().contains(&b'@')
        && let Cow::Owned(cleaned) = MAIL.replace_all(&s, " ")
    {
        s = cleaned;
    }
    let legacy = options.phrase_matching == PhraseMatching::Legacy;
    let dates_first = !legacy
        && options.normalize_time_expr
        && (!options.normalize_numbers
            || options.normalization_order == NormalizationOrder::DatesFirst);
    if options.strip_phone && s.as_bytes().iter().any(u8::is_ascii_digit) {
        let cleaned = if dates_first {
            words::remove_phones(&s)
        } else {
            PHONE.replace_all(&s, " ")
        };
        if let Cow::Owned(cleaned) = cleaned {
            s = cleaned;
        }
    }
    if options.remove_emoji
        && s.as_bytes().iter().any(|&b| b >= 0xF0)
        && let Cow::Owned(cleaned) =
            if legacy { &EMOJI } else { &EMOJI_SYMBOLS }.replace_all(&s, "")
    {
        s = cleaned;
    }

    let strip_ctrl = options.strip_control_chars;
    let width_norm = options.full_half_width_normalize;
    let lower_en = options.lowercase_english;
    let keep_date_separators =
        dates_first && (options.normalize_punctuation || options.remove_special_chars);
    let norm_punct = options.normalize_punctuation && !keep_date_separators;
    let norm_ws = options.normalize_whitespace || options.remove_special_chars;
    let rm_special = options.remove_special_chars && !keep_date_separators;

    // Single-pass fused character stream: control filtering, full/half-width
    // normalization, casing, punctuation/special replacement, and whitespace
    // collapsing without intermediate Vec<&str> / regex allocations.
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    let mut emit = |ch: char| {
        if norm_ws && ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            return;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    };

    for mut c in s.chars() {
        if strip_ctrl
            && ((!c.is_whitespace() && c.is_control())
                || matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}'))
        {
            continue;
        }
        if width_norm {
            c = match c {
                '\u{3000}' => ' ',
                '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
                _ => c,
            };
        }
        if lower_en {
            if c.is_ascii() {
                c = c.to_ascii_lowercase();
            } else if !('\u{4e00}'..='\u{9fff}').contains(&c) && !c.is_lowercase() {
                for lc in c.to_lowercase() {
                    if (norm_punct && is_builtin_punct(lc)) || (rm_special && is_special_char(lc)) {
                        emit(' ');
                    } else {
                        emit(lc);
                    }
                }
                continue;
            }
        }
        if (norm_punct && is_builtin_punct(c)) || (rm_special && is_special_char(c)) {
            emit(' ');
        } else {
            emit(c);
        }
    }
    if keep_date_separators {
        words::around_dates(&out, options)
    } else {
        out
    }
}

#[derive(Default)]
pub(super) struct Inspection {
    pub previews: Vec<serde_json::Value>,
    pub empty: usize,
    pub enabled: usize,
}

/// Inspect the terminal text without silently running segmentation. Move
/// each document string directly to the result after applying the same
/// cleaning/normalization code and recording the same rule audit.
pub(super) fn project_text(
    query: &Options,
    documents: &mut [Document],
    rules: &[Rule],
    tables: &mut crate::Tables,
    control: &crate::RunControl,
) -> Result<Inspection> {
    use crate::DocumentOutput as Output;
    let mut stats = Inspection::default();
    let Some(output) = query.document_output.filter(|v| *v != Output::Focus) else {
        return Ok(stats);
    };
    let normalizer = (output == Output::Normalized)
        .then(|| Program::compile(Stage::Raw, query, rules, false))
        .transpose()?;
    stats.enabled = normalizer.as_ref().map_or(0, |p| p.compiled.enabled_rules);
    let entries = tables.extra.entry("text_documents").or_default();
    for (i, row) in documents.iter_mut().enumerate() {
        if i.is_multiple_of(128) {
            control.check()?;
        }
        let mut text = row.raw_text.take().context("逐篇文本需要正文")?.to_string();
        let excerpt = |s: &str| s.chars().take(350).collect::<String>();
        let mut preview = (query.preview_stages && i < 5).then(|| {
            serde_json::json!({
            "doc_id":row.doc_id,"title":row.title,"raw_text":excerpt(&text)})
        });
        if output != Output::Corpus {
            text = clean(text, query);
            if let Some(p) = &mut preview {
                p["clean_text"] = excerpt(&text).into();
            }
        }
        if let Some(program) = &normalizer {
            let mut doc = Prepared {
                id: row.doc_id.as_str().into(),
                ..Default::default()
            };
            text = program.normalize(text, &mut doc)?;
            tables.audit_table.append(&mut doc.audit);
            if let Some(p) = &mut preview {
                p["normalized_text"] = excerpt(&text).into();
            }
        }
        stats.previews.extend(preview);
        stats.empty += usize::from(text.trim().is_empty());
        let mut entry = serde_json::json!({"doc_id": row.doc_id, "title":row.title,"year":row.year,
            "institution":row.institution,"source":row.source,"metadata":row.metadata,"text_stage":output});
        entry["text"] = text.into();
        entries.push(entry);
    }
    Ok(stats)
}

impl<'a> Program<'a> {
    pub fn compile(
        stage: Stage,
        options: &'a Options,
        rules: &'a [Rule],
        has_cjk: bool,
    ) -> Result<Self> {
        Ok(Self {
            options,
            stage,
            rules,
            compiled: Arc::new(Compiled::build(stage, options, rules, has_cjk, false)?),
        })
    }
    pub fn before_filter(self, docs: Vec<Prepared>) -> BeforeFilter {
        BeforeFilter {
            docs,
            single: self.compiled.single.clone(),
            enabled: self.compiled.enabled_rules,
        }
    }

    fn normalize(&self, mut text: String, doc: &mut Prepared) -> Result<String> {
        let o = self.options;
        if o.convert_traditional_to_simplified && !text.is_ascii() {
            let converted = SIMPLIFIED.with(|c| c.convert(&text));
            if o.audit && text != converted {
                let mut before = text.chars();
                let mut after = converted.chars();
                let mut changes = 0;
                loop {
                    let (a, b) = (before.next(), after.next());
                    if a.is_none() && b.is_none() {
                        break;
                    }
                    changes += usize::from(a != b);
                }
                doc.builtin(
                    "traditional_to_simplified",
                    "traditional_text",
                    "simplified_text",
                    changes,
                );
            }
            text = converted;
        }
        let mut changed_any = false;
        let mut normalizers = [
            (
                o.normalize_numbers,
                &*NUMBERS,
                "number_normalization",
                "number",
                "NUM_TOKEN",
                " NUM_TOKEN ",
            ),
            (
                o.normalize_time_expr,
                &*DATE,
                "time_normalization",
                "time_expression",
                "TIME_TOKEN",
                " TIME_TOKEN ",
            ),
        ];
        if o.normalization_order == NormalizationOrder::DatesFirst {
            normalizers.reverse();
        }
        for (enabled, re, kind, from, to, padded) in normalizers {
            if enabled {
                if kind == "time_normalization" && o.phrase_matching != PhraseMatching::Legacy {
                    let (changed, n) = words::normalize_time(text);
                    text = changed;
                    if n > 0 {
                        changed_any = true;
                        if o.audit {
                            doc.builtin(kind, from, to, n);
                        }
                    }
                    continue;
                }
                let mut n = 0usize;
                let mut last = 0usize;
                let mut out = String::new();
                for m in re.find_iter(&text) {
                    if n == 0 {
                        out.reserve(text.len() + 16);
                    }
                    out.push_str(&text[last..m.start()]);
                    out.push_str(padded);
                    last = m.end();
                    n += 1;
                }
                if n > 0 {
                    out.push_str(&text[last..]);
                    text = out;
                    changed_any = true;
                    if o.audit {
                        doc.builtin(kind, from, to, n);
                    }
                }
            }
        }
        let input_len = text.len();
        for (re, offset) in &self.compiled.substitutions {
            let rule = &self.rules[*offset];
            let Some((output, n)) = re.substitute(&text, input_len).with_context(|| {
                format!("文档「{}」的正则规则「{}」执行失败", doc.id, rule.source)
            })?
            else {
                continue;
            };
            let to = rule.target.as_deref().unwrap_or("");
            text = output;
            changed_any = true;
            if o.audit {
                doc.audit.push(Audit {
                    doc_id: doc.id.clone(),
                    position: None,
                    source_term: rule.source.clone(),
                    target_term: Some(to.to_owned()),
                    rule_type: "regex_rule".into(),
                    rule_key: rule.source.clone(),
                    rule_entry_id: rule.id.clone(),
                    occurrences: n,
                    action: "replace".into(),
                });
            }
            if o.first_match {
                break;
            }
        }
        let needs_collapse = changed_any
            || text.starts_with(char::is_whitespace)
            || text.ends_with(char::is_whitespace)
            || text
                .as_bytes()
                .windows(2)
                .any(|w| w[0] == b' ' && w[1] == b' ')
            || (!text.is_ascii() && text.chars().any(|c| c.is_whitespace() && c != ' '))
            || text
                .as_bytes()
                .iter()
                .any(|&b| matches!(b, b'\t' | b'\n' | b'\r' | b'\x0c'));
        Ok(if needs_collapse {
            collapse(&text)
        } else {
            text
        })
    }

    fn protect<'s>(&'s self, text: &'s str, doc: &mut Prepared) -> Result<Vec<Piece<'s>>> {
        let mut pieces = vec![Piece::Text(text, 0)];
        for i in self.compiled.index.candidates(text) {
            let phrase = &self.compiled.phrases[i];
            let source = &self.rules[phrase.row].source;
            let re = phrase
                .pattern
                .get_or_init(|| Regex::new(&format!("(?i){}", regex::escape(source))))
                .as_ref()
                .map_err(|e| anyhow::anyhow!("短语 {} 编译失败，{e}", source))?;
            let mut next = Vec::with_capacity(pieces.len() + 2);
            let mut hit = false;
            for piece in pieces {
                let Piece::Text(s, offset) = piece else {
                    next.push(piece);
                    continue;
                };
                let mut pos = 0;
                for (span, accepted) in words::literal_hits(
                    re,
                    text,
                    s,
                    offset,
                    self.options.phrase_matching == PhraseMatching::Word,
                ) {
                    if !accepted {
                        continue;
                    }
                    if span.start() > pos {
                        next.push(Piece::Text(&s[pos..span.start()], offset + pos));
                    }
                    next.push(Piece::Protected(span.as_str(), phrase));
                    pos = span.end();
                    hit = true;
                }
                if pos < s.len() {
                    next.push(Piece::Text(&s[pos..], offset + pos));
                }
            }
            if hit {
                doc.phrases.push(phrase.target.clone());
            }
            pieces = next;
        }
        Ok(pieces)
    }

    fn add_chinese(&self, text: &str, parts: &mut Vec<String>, doc: &mut Prepared) -> Result<()> {
        let o = self.options;
        let split = |s: &str, parts: &mut Vec<String>| -> Result<()> {
            if s.is_empty() {
                return Ok(());
            }
            if o.tokenizer_backend == TokenizerBackend::Character {
                parts.extend(s.chars().map(|c| c.to_string()));
            } else {
                let jieba = self.compiled.jieba.as_ref().context("中文分词器尚未就绪")?;
                let hmm = o.tokenizer_backend == TokenizerBackend::Default;
                parts.extend(jieba.cut(s, hmm).into_iter().map(|t| t.word.to_owned()));
            }
            Ok(())
        };
        let mut last = 0;
        if o.protect_negations {
            for hit in words::NEGATION.find_iter(text) {
                split(&text[last..hit.start()], parts)?;
                let span = hit.as_str();
                if o.audit {
                    doc.word_rule(parts.len(), span, span, "review_negation", "protect");
                }
                parts.push(span.to_owned());
                last = hit.end();
            }
        }
        split(&text[last..], parts)
    }

    fn tokenize(
        &self,
        text: &str,
        doc: &mut Prepared,
        record: &mut impl versions::Capture,
    ) -> Result<Vec<String>> {
        let o = self.options;
        let mut parts = Vec::new();
        let legacy = o.phrase_matching == PhraseMatching::Legacy;
        let tokenizer = if legacy || text.is_ascii() {
            &*TOKEN
        } else {
            &*UNICODE_TOKEN
        };
        for piece in self.protect(text, doc)? {
            let plain = match piece {
                Piece::Protected(observed, phrase) => {
                    if o.audit {
                        doc.hit(
                            parts.len(),
                            observed,
                            Some(&phrase.target),
                            &self.rules[phrase.row],
                            "protect",
                        );
                    }
                    parts.push(phrase.target.clone());
                    continue;
                }
                Piece::Text(s, _) => s,
            };
            let mut last = 0;
            for span in tokenizer.find_iter(plain) {
                doc.early.unrecognized += missed(&plain[last..span.start()]);
                last = span.end();
                let part = span.as_str();
                if has_han(part) {
                    if o.language_mode == LanguageMode::En {
                        doc.early.language += 1;
                    } else {
                        self.add_chinese(part, &mut parts, doc)?;
                    }
                    continue;
                }
                if (o.language_mode == LanguageMode::Zh
                    && !part.as_bytes().iter().all(u8::is_ascii_digit))
                    || (o.language_mode == LanguageMode::En
                        && !part.is_ascii()
                        && !ENGLISH.is_match(part))
                {
                    doc.early.language += 1;
                    continue;
                }
                if !o.normalize_camel_case && !o.split_hyphenated_terms && !o.split_slash_terms {
                    let fast_ascii = !o.english_lemma
                        && !o.audit
                        && part
                            .as_bytes()
                            .iter()
                            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
                    if fast_ascii {
                        parts.push(part.to_owned());
                        continue;
                    }
                    {
                        let surface = part;
                        let token = if o.preserve_english_case
                            || part.bytes().all(|b| !b.is_ascii_uppercase()) && part.is_ascii()
                        {
                            surface.to_owned()
                        } else {
                            surface.to_lowercase()
                        };
                        if o.english_lemma
                            && let Some(base) =
                                words::lemma(&token, &self.compiled.lemma_exceptions)
                        {
                            if o.audit {
                                doc.word_rule(
                                    parts.len(),
                                    &token,
                                    &base,
                                    "english_lemma",
                                    "replace",
                                );
                            }
                            parts.push(base);
                        } else {
                            parts.push(token);
                        }
                    }
                    continue;
                }
                let mut word = if o.normalize_camel_case {
                    CAMEL.replace_all(part, "$1 $2").into_owned()
                } else {
                    part.to_string()
                };
                if o.split_hyphenated_terms {
                    word = word.replace('-', " ")
                }
                if o.split_slash_terms {
                    word = word.replace('/', " ")
                }
                for surface in word.split_whitespace() {
                    let token = if o.preserve_english_case {
                        surface.to_owned()
                    } else {
                        surface.to_lowercase()
                    };
                    if o.english_lemma
                        && let Some(base) = words::lemma(&token, &self.compiled.lemma_exceptions)
                    {
                        if o.audit {
                            doc.word_rule(parts.len(), &token, &base, "english_lemma", "replace");
                        }
                        parts.push(base);
                    } else {
                        parts.push(token);
                    }
                }
            }
            doc.early.unrecognized += missed(&plain[last..]);
        }
        let n = parts.len();
        record.segmented(&parts);
        parts.retain(|t| t.chars().count() >= o.min_token_length_before_filter);
        doc.early.before_filter_length = n - parts.len();
        if o.enable_ngrams {
            // Keep existing n-grams in the statistical tables. A phrase
            // extractor can reconstruct spans from the ordered prefix.
            if o.keep_original_order {
                doc.keyword_end = Some(parts.len());
            }
            let mut extra = Vec::new();
            let mut seen = parts.iter().cloned().collect::<HashSet<_>>();
            for n in o.ngram_min..=o.ngram_max {
                for window in parts.windows(n) {
                    let gram = window.join("_");
                    if seen.insert(gram.clone()) {
                        extra.push(gram)
                    }
                }
            }
            parts.extend(extra);
        }
        // Form n-grams before sorting, since adjacency is defined by the text.
        if !o.keep_original_order {
            parts.sort_unstable();
        }
        Ok(parts)
    }

    fn apply(&self, tokens: Vec<String>, doc: &mut Prepared) {
        let o = self.options;
        let excl_map = o
            .apply_exclusion_terms
            .then(|| self.compiled.entries.get(&Kind::ExclusionTerms))
            .flatten();
        let std_map = o
            .apply_standard_terms
            .then(|| self.compiled.entries.get(&Kind::StandardTerms))
            .flatten();
        let syn_map = o
            .apply_synonym_map
            .then(|| self.compiled.entries.get(&Kind::SynonymMap))
            .flatten();
        let near_map = o
            .apply_near_synonym_map
            .then(|| self.compiled.entries.get(&Kind::NearSynonymMap))
            .flatten();
        let stop_map = o
            .apply_stopwords
            .then(|| self.compiled.entries.get(&Kind::Stopwords))
            .flatten();
        let aliases = &self.compiled.phrase_aliases;
        let original_end = doc.keyword_end.unwrap_or_default();
        let mut kept = 0;
        doc.tokens.reserve(tokens.len());
        for (pos, token) in tokens.into_iter().enumerate() {
            let mut mapped = words::alias(aliases, &token).filter(|s| *s != &token);
            let key = lower(mapped.unwrap_or(&token));
            if let Some(rule) = excl_map
                .and_then(|map| map.get(key.as_ref()))
                .map(|&index| &self.rules[index])
            {
                if o.audit {
                    doc.hit(pos, &token, None, rule, "drop")
                }
                doc.early.exclusion += 1;
                continue;
            }
            let mut matched = false;
            for map in [std_map, syn_map, near_map] {
                if let Some(rule) = map
                    .and_then(|m| m.get(key.as_ref()))
                    .map(|&index| &self.rules[index])
                {
                    matched = true;
                    if let Some(target) = rule.target.as_ref().filter(|s| !s.is_empty()) {
                        mapped = Some(words::alias(aliases, target).unwrap_or(target));
                    }
                    if o.audit {
                        doc.hit(pos, &token, Some(mapped.unwrap_or(&token)), rule, "replace")
                    }
                    break;
                }
            }
            let out = mapped.unwrap_or(&token);
            if (!matched || o.checks_after_rewrite())
                && let Some(rule) = stop_map
                    .and_then(|map| map.get(lower(out).as_ref()))
                    .map(|&index| &self.rules[index])
            {
                if o.audit {
                    doc.hit(pos, &token, Some(out), rule, "drop")
                }
                doc.early.stopwords += 1;
                continue;
            }
            // Track the position, not the spelling. A dictionary can map
            // a real token and a generated n-gram to the same string.
            kept += usize::from(pos < original_end);
            doc.tokens.push(if let Some(t) = mapped {
                t.clone()
            } else {
                token
            });
        }
        doc.keyword_end = doc.keyword_end.map(|_| kept);
    }

    pub fn prepare(&self, input: (usize, Document), prefix: Option<&Prefix>) -> Result<Prepared> {
        self.prepare_captured(input, &mut (), prefix)
    }
    fn prepare_captured(
        &self,
        (index, row): (usize, Document),
        capture: &mut impl versions::Capture,
        prefix: Option<&Prefix>,
    ) -> Result<Prepared> {
        let mut doc = Prepared {
            synthetic_title: row.synthetic_title(),
            id: row.doc_id.into(),
            year: row.year,
            source: row.source.unwrap_or_default().into(),
            institution: row.institution.map(Into::into),
            title: row.title.unwrap_or_default().into(),
            keyword_field: row.metadata["keyword_field"].as_str().map(Arc::from),
            tokens: Vec::new(),
            keyword_end: None,
            keyword_gaps: Vec::new(),
            phrases: Vec::new(),
            audit: Vec::new(),
            preview: None,
            early: EarlyDrops::default(),
        };
        match self.stage {
            Stage::Raw => {
                let record = self.options.preview_stages && index < 5;
                let raw = row.raw_text.unwrap_or_default();
                doc.early.input_empty = raw.trim().is_empty();
                let original = record.then(|| raw.chars().take(350).collect::<String>());
                let slot = prefix.and_then(|p| p.rows.get(index).map(|row| (p, row)));
                let (clean, normalized) = if let Some((p, row)) = slot
                    && let Some(saved) = row.get()
                    && saved.id == doc.id
                    && Arc::ptr_eq(&saved.raw, &raw)
                {
                    p.used.store(true, std::sync::atomic::Ordering::Relaxed);
                    doc.audit.clone_from(&saved.audit);
                    doc.early = saved.early;
                    (saved.clean.clone(), Cow::Borrowed(saved.text.as_str()))
                } else {
                    let text = clean(raw.to_string(), self.options);
                    capture.clean(&text);
                    doc.early.clean_empty = text.trim().is_empty();
                    let preview = record.then(|| text.chars().take(350).collect::<String>());
                    let text = self.normalize(text, &mut doc)?;
                    doc.early.normalized_empty = text.is_empty();
                    if let Some((p, row)) = slot {
                        let bytes = text.len()
                            + preview.as_ref().map_or(0, String::len)
                            + doc.id.len()
                            + doc
                                .audit
                                .iter()
                                .map(|a| {
                                    size_of::<Audit>()
                                        + 128
                                        + a.source_term.len()
                                        + a.target_term.as_ref().map_or(0, String::len)
                                        + a.rule_type.len()
                                        + a.rule_entry_id.len()
                                        + a.rule_key.len()
                                        + a.action.len()
                                })
                                .sum::<usize>();
                        if bytes <= p.limit {
                            let _ = row.set(Normalized {
                                raw,
                                id: doc.id.clone(),
                                text: text.clone(),
                                clean: preview.clone(),
                                early: doc.early,
                                audit: doc.audit.clone(),
                            });
                        }
                    }
                    (preview, Cow::Owned(text))
                };
                capture.normalized(&normalized);
                let tokens = self.tokenize(&normalized, &mut doc, capture)?;
                capture.tokens(&tokens);
                let mut preview=record.then(||Box::new(serde_json::json!({
                    "doc_id":doc.id,"title":doc.title,"raw_text":original,"clean_text":clean,"normalized_text":normalized.chars().take(350).collect::<String>(),
                    "tokens":tokens.iter().take(50).collect::<Vec<_>>(),"phrase_hits":doc.phrases.iter().take(30).collect::<Vec<_>>()})));
                self.apply(tokens, &mut doc);
                if let Some(p) = &mut preview {
                    p["applied_tokens"] =
                        serde_json::json!(doc.tokens.iter().take(50).collect::<Vec<_>>());
                    p["word_rules"] = serde_json::json!(
                        doc.audit
                            .iter()
                            .filter(|r| r.position.is_some())
                            .take(10)
                            .collect::<Vec<_>>()
                    );
                }
                doc.preview = preview;
            }
            Stage::Tokens => {
                doc.early.input_empty = true;
                doc.early.clean_empty = true;
                doc.early.normalized_empty = true;
                self.apply(row.tokens.unwrap_or_default(), &mut doc)
            }
            Stage::Filtered => doc.tokens = row.filtered_tokens.unwrap_or_default(),
        }
        Ok(doc)
    }
}

impl Prepared {
    /// The contiguous input to phrase rankers. Caller-provided tokens and
    /// dictionary compounds remain intact, including literal underscores.
    pub(crate) fn keyword_tokens(&self) -> &[String] {
        &self.tokens[..self.keyword_end.unwrap_or(self.tokens.len())]
    }

    fn builtin(&mut self, kind: &'static str, from: &str, to: &str, n: usize) {
        self.audit.push(Audit {
            doc_id: self.id.clone(),
            position: None,
            source_term: from.to_owned(),
            target_term: Some(to.to_owned()),
            rule_type: kind.into(),
            rule_key: from.into(),
            rule_entry_id: String::new(),
            occurrences: n,
            action: "replace".into(),
        });
    }
    fn word_rule(
        &mut self,
        pos: usize,
        from: &str,
        to: &str,
        kind: &'static str,
        action: &'static str,
    ) {
        self.audit.push(Audit {
            doc_id: self.id.clone(),
            position: Some(pos),
            source_term: from.to_owned(),
            target_term: Some(to.to_owned()),
            rule_type: kind.into(),
            rule_key: if kind == "review_negation" {
                words::negation_key(from)
            } else {
                from.to_lowercase()
            },
            rule_entry_id: String::new(),
            occurrences: 1,
            action: action.into(),
        });
    }
    fn hit(
        &mut self,
        pos: usize,
        from: &str,
        to: Option<&String>,
        rule: &Rule,
        action: &'static str,
    ) {
        self.audit.push(Audit {
            doc_id: self.id.clone(),
            position: Some(pos),
            source_term: from.to_string(),
            target_term: to.cloned(),
            rule_type: rule.kind.name().into(),
            rule_key: rule.source.to_lowercase(),
            rule_entry_id: rule.id.clone(),
            occurrences: 1,
            action: action.into(),
        });
    }
}
#[test]
fn borrowed_keys_match_unicode_lowercase() {
    for word in [
        "数据研究",
        "ABC",
        "ǅ",
        "123 äΩ",
        "İ",
        "AI+教育",
        "a-b",
        "!",
        "",
    ] {
        assert_eq!(lower(word), word.to_lowercase());
    }
    assert!(matches!(lower("文本_123"), Cow::Borrowed(_)));
}

#[test]
fn fused_clean_matches_reference_pipeline() {
    let punct_re = Regex::new(r"[，、；：。！？!?,.;:]").unwrap();
    let width_re = Regex::new(r"[　！-～]").unwrap();
    let reference = |mut s: String, o: &Options| {
        if o.strip_control_chars {
            s.retain(|c| {
                (c.is_whitespace() || !c.is_control())
                    && !matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}')
            });
        }
        for (enabled, re, rep) in [
            (o.strip_html, &*HTML, " "),
            (o.strip_urls, &*URLS, " "),
            (o.strip_email, &*MAIL, " "),
            (o.strip_phone, &*PHONE, " "),
            (o.remove_emoji, &*EMOJI, ""),
        ] {
            if enabled && let Cow::Owned(cleaned) = re.replace_all(&s, rep) {
                s = cleaned;
            }
        }
        if o.full_half_width_normalize && width_re.is_match(&s) {
            s = s
                .chars()
                .map(|c| match c {
                    '　' => ' ',
                    '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
                    _ => c,
                })
                .collect();
        }
        if o.lowercase_english {
            s = s.to_lowercase();
        }
        if o.normalize_punctuation {
            s = punct_re.replace_all(&s, " ").into_owned();
        }
        if o.normalize_whitespace {
            s = collapse(&s);
        }
        if o.remove_special_chars {
            s = collapse(&SPECIAL.replace_all(&s, " "));
        }
        s
    };
    let samples = [
        "",
        "   \t\n  ",
        "<p>Ｈｅｌｌｏ　Ｗｏｒｌｄ！</p>",
        "Visit https://example.com/a?x=1 or www.test.org, mail a@b.com or call 13800138000!",
        "中文，英文、分号；冒号：句号。感叹！问号？a-b_c@#￥%🚀🔥",
        "Zero\u{200b}width\u{feff}and\u{0007}ctrl  spaces\t\tİΩǅ",
        "Keep-hyphens and _underscores_ with numbers 2026.",
    ];
    let all_on = Options {
        strip_control_chars: true,
        strip_html: true,
        strip_urls: true,
        strip_email: true,
        strip_phone: true,
        remove_emoji: true,
        full_half_width_normalize: true,
        lowercase_english: true,
        normalize_punctuation: true,
        normalize_whitespace: true,
        remove_special_chars: true,
        ..Default::default()
    };
    let no_special = Options {
        remove_special_chars: false,
        ..all_on.clone()
    };
    let no_ws = Options {
        normalize_whitespace: false,
        remove_special_chars: false,
        ..all_on.clone()
    };
    for opts in [all_on, no_special, no_ws] {
        for &s in &samples {
            assert_eq!(
                clean(s.to_owned(), &opts),
                reference(s.to_owned(), &opts),
                "mismatch for {s:?}"
            );
        }
    }
}
