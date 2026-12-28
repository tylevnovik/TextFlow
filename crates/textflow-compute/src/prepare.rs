mod filter;
mod program;
mod substitutions;
use crate::{
    Audit, ConflictResolution, Document, Kind, LanguageMode, NormalizationOrder, Options, Rule,
    Stage, TokenizerBackend,
};
use anyhow::{Context, Result, ensure};
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use jieba_rs::Jieba;
pub use program::ProgramCache;
use regex::{NoExpand, Regex};
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock, OnceLock},
};
pub(crate) use substitutions::pattern;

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
pattern!(SPECIAL, r"[^\w\s一-鿿-]");
pattern!(
    DATE,
    r"\b(?:\d{4}[-/年.]\d{1,2}[-/月.]\d{1,2}日?|\d{1,2}[:：]\d{2}(?::\d{2})?)\b"
);
pattern!(NUMBERS, r"\d+(?:\.\d+)?");
pattern!(DIGITS, r"^\d+$");
pattern!(CJK, r"[一-鿿]");
pattern!(TOKEN, r"[一-鿿]+|[A-Za-z0-9_]+(?:[-/][A-Za-z0-9_]+)*");
pattern!(CAMEL, r"([a-z])([A-Z])");

// The embedded OpenCC converter owns mutable scratch space. Initialize
// lazily per thread and reuse it across documents without a global lock.
thread_local! {
    static SIMPLIFIED: zhhz::Converter = zhhz::Converter::new(zhhz::Config::T2s);
}

#[derive(Clone)]
pub(crate) struct Prepared {
    pub id: Arc<str>,
    pub year: Option<i64>,
    pub source: Arc<str>,
    pub institution: Option<Arc<str>>,
    pub title: Arc<str>,
    pub keyword_field: Option<Arc<str>>,
    pub tokens: Vec<String>,
    /// In an ordered raw stream the tokenizer appends generated n-grams
    /// after the original tokens. Keep the split through mapping/filtering.
    pub(crate) keyword_end: Option<usize>,
    /// Derived after filtering, shared across keyword passes, never cached.
    pub keyword_gaps: Vec<bool>,
    pub phrases: Vec<String>,
    pub audit: Vec<Audit>,
    pub preview: Option<Box<serde_json::Value>>,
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
    Text(&'a str),
    Protected(&'a str),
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
    single: Arc<HashSet<String>>,
    jieba: Option<Jieba>,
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
        !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c.is_ascii_whitespace())
    } else if ('\u{4e00}'..='\u{9fff}').contains(&c) || c.is_whitespace() || c.is_alphanumeric() {
        false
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
    if options.strip_phone
        && s.as_bytes().iter().any(u8::is_ascii_digit)
        && let Cow::Owned(cleaned) = PHONE.replace_all(&s, " ")
    {
        s = cleaned;
    }
    if options.remove_emoji
        && s.as_bytes().iter().any(|&b| b >= 0xF0)
        && let Cow::Owned(cleaned) = EMOJI.replace_all(&s, "")
    {
        s = cleaned;
    }

    let strip_ctrl = options.strip_control_chars;
    let width_norm = options.full_half_width_normalize;
    let lower_en = options.lowercase_english;
    let norm_punct = options.normalize_punctuation;
    let norm_ws = options.normalize_whitespace || options.remove_special_chars;
    let rm_special = options.remove_special_chars;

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
            } else if !c.is_lowercase() {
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
    out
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
        let mut normalizers = [
            (
                o.normalize_numbers,
                &*NUMBERS,
                "number_normalization",
                "number",
                "NUM_TOKEN",
            ),
            (
                o.normalize_time_expr,
                &*DATE,
                "time_normalization",
                "time_expression",
                "TIME_TOKEN",
            ),
        ];
        if o.normalization_order == NormalizationOrder::DatesFirst {
            normalizers.reverse();
        }
        for (enabled, re, kind, from, to) in normalizers {
            if enabled {
                let n = re.find_iter(&text).count();
                if n > 0 {
                    if o.audit {
                        doc.builtin(kind, from, to, n)
                    }
                    text = re
                        .replace_all(&text, NoExpand(&format!(" {to} ")))
                        .into_owned();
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
        Ok(collapse(&text))
    }

    fn protect<'s>(&'s self, text: &'s str, doc: &mut Prepared) -> Result<Vec<Piece<'s>>> {
        let mut pieces = vec![Piece::Text(text)];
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
                let Piece::Text(s) = piece else {
                    next.push(piece);
                    continue;
                };
                let mut pos = 0;
                for span in re.find_iter(s) {
                    if span.start() > pos {
                        next.push(Piece::Text(&s[pos..span.start()]));
                    }
                    next.push(Piece::Protected(&phrase.target));
                    pos = span.end();
                    hit = true;
                }
                if pos < s.len() {
                    next.push(Piece::Text(&s[pos..]));
                }
            }
            if hit {
                doc.phrases.push(phrase.target.clone());
            }
            pieces = next;
        }
        Ok(pieces)
    }

    fn tokenize(&self, text: &str, doc: &mut Prepared) -> Result<Vec<String>> {
        let o = self.options;
        let mut parts = Vec::new();
        for piece in self.protect(text, doc)? {
            let plain = match piece {
                Piece::Protected(term) => {
                    parts.push(term.to_owned());
                    continue;
                }
                Piece::Text(s) => s,
            };
            for part in TOKEN.find_iter(plain).map(|m| m.as_str()) {
                // TOKEN yields either a Han run or one Latin/alphanumeric term.
                // Protecting a domain phrase always takes precedence over the
                // language filter, including a mixed-script user identifier.
                if !part.is_ascii() {
                    if o.language_mode != LanguageMode::En {
                        if o.tokenizer_backend == TokenizerBackend::Character {
                            parts.extend(part.chars().map(|c| c.to_string()));
                        } else {
                            let jieba =
                                self.compiled.jieba.as_ref().context("中文分词器尚未就绪")?;
                            let hmm = o.tokenizer_backend == TokenizerBackend::Default;
                            parts.extend(
                                jieba.cut(part, hmm).into_iter().map(|t| t.word.to_owned()),
                            );
                        }
                    }
                    continue;
                }
                if o.language_mode == LanguageMode::Zh
                    && !part.as_bytes().iter().all(u8::is_ascii_digit)
                {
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
                if o.preserve_english_case {
                    parts.extend(word.split_whitespace().map(str::to_owned));
                } else {
                    parts.extend(word.split_whitespace().map(str::to_lowercase));
                }
            }
        }
        parts.retain(|t| t.chars().count() >= o.min_token_length_before_filter);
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
        let find = |kind, key: &str| {
            self.compiled
                .entries
                .get(&kind)
                .and_then(|map| map.get(key))
                .map(|&index| &self.rules[index])
        };
        let original_end = doc.keyword_end.unwrap_or_default();
        let mut kept = 0;
        for (pos, token) in tokens.into_iter().enumerate() {
            let key = lower(&token);
            if o.apply_exclusion_terms
                && let Some(rule) = find(Kind::ExclusionTerms, &key)
            {
                if o.audit {
                    doc.hit(pos, &token, None, rule, "drop")
                }
                continue;
            }
            let mut matched = false;
            let mut mapped = None;
            for (enabled, kind) in [
                (o.apply_standard_terms, Kind::StandardTerms),
                (o.apply_synonym_map, Kind::SynonymMap),
                (o.apply_near_synonym_map, Kind::NearSynonymMap),
            ] {
                if enabled && let Some(rule) = find(kind, &key) {
                    matched = true;
                    mapped = rule.target.as_ref().filter(|s| !s.is_empty());
                    if o.audit {
                        doc.hit(pos, &token, Some(mapped.unwrap_or(&token)), rule, "replace")
                    }
                    break;
                }
            }
            let out = mapped.unwrap_or(&token);
            if o.apply_stopwords
                && (!matched || o.conflict_resolution != ConflictResolution::FirstMatch)
                && let Some(rule) = find(Kind::Stopwords, &lower(out))
            {
                if o.audit {
                    doc.hit(pos, &token, Some(out), rule, "drop")
                }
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

    pub fn prepare(&self, (index, row): (usize, Document)) -> Result<Prepared> {
        let mut doc = Prepared {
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
        };
        match self.stage {
            Stage::Raw => {
                let text = clean(row.raw_text.unwrap_or_default(), self.options);
                let record = self.options.preview_stages && index < 5;
                let clean = record.then(|| text.chars().take(350).collect::<String>());
                let normalized = self.normalize(text, &mut doc)?;
                let tokens = self.tokenize(&normalized, &mut doc)?;
                let mut preview=record.then(||Box::new(serde_json::json!({
                    "doc_id":doc.id,"title":doc.title,"clean_text":clean,"normalized_text":normalized.chars().take(350).collect::<String>(),
                    "tokens":tokens.iter().take(50).collect::<Vec<_>>(),"phrase_hits":doc.phrases.iter().take(30).collect::<Vec<_>>()})));
                self.apply(tokens, &mut doc);
                if let Some(p) = &mut preview {
                    p["applied_tokens"] =
                        serde_json::json!(doc.tokens.iter().take(50).collect::<Vec<_>>());
                }
                doc.preview = preview;
            }
            Stage::Tokens => self.apply(row.tokens.unwrap_or_default(), &mut doc),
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
