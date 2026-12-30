//! Native single-document YAKE (Campos et al., ECIR 2018).
//! There is no corpus fit. Score each input independently, then publish in
//! input order so parallelism cannot perturb ties or project score rounding.
use super::{
    candidate, decimal,
    keywords::{KeywordFields, Publication},
};
use crate::{
    AnalysisTuning, KeywordMethod, Options, RunControl, StageRun, Tables, prepare::Prepared,
};
use anyhow::Result;
use foldhash::{HashMap, HashSet, fast::RandomState};
use indexmap::IndexMap;
use rayon::prelude::*;
use regex::Regex;
use std::sync::{Arc, LazyLock};
use std::time::Instant;
use textflow_kernels::runtime;

type FIndexMap<K, V> = IndexMap<K, V, RandomState>;

// Independent, compact function-word lists. The application-level stopword
// dictionary already ran on the body. YAKE still needs title and connector
// words as context, even when they cannot start or end a phrase.
static EN: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
about above according across after afterwards again against all almost alone along already also although always among amongst and another any anyone anything anyway anywhere are around
away back became because become becomes becoming been before beforehand behind being below beside besides between beyond both but
can cannot could did does doing done down during each either else enough even ever every everyone everything everywhere except few first five following for former found four from further
get give had has have having her here herself him himself his how however its itself just keep last later least less let like made make many may might more most mostly much must
name never new next nine nobody none nor not nothing novel now often old once one only other others otherwise our ours ourselves out over own
part per perhaps put rather same second see several seven should since six some somebody someone something sometimes somewhere still such take ten than that the their theirs them themselves then there therefore these they this those though three through throughout thus too two
under until upon use used using value very was well were what whatever when where whether which while who whom whose why will with within without would yet you your yours yourself yourselves
".split_whitespace().collect()
});

// Zero-regex fast scanner matching `PARTS` identically for ASCII, CJK unified
// ideographs (U+4E00..=U+9FFF), and common CJK punctuation.
fn scan_fast(text: &str, visit: &mut impl FnMut(usize, usize, usize) -> Result<()>) -> Result<()> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut count = 0usize;
    let is_han = |c: char| ('\u{4E00}'..='\u{9FFF}').contains(&c);
    let is_word = |b: u8| b.is_ascii_alphanumeric();
    let is_join = |b: u8| matches!(b, b'-' | b'\'');
    while i < len {
        let b = bytes[i];
        if b.is_ascii() {
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            let start = i;
            if is_word(b) {
                i += 1;
                while i < len && bytes[i].is_ascii() && is_word(bytes[i]) {
                    i += 1;
                }
                loop {
                    if i + 1 < len && is_join(bytes[i]) && is_word(bytes[i + 1]) {
                        i += 2;
                        while i < len && bytes[i].is_ascii() && is_word(bytes[i]) {
                            i += 1;
                        }
                    } else if i < len && bytes[i] == 0xe2 {
                        let rest = &text[i..];
                        if let Some(after) = rest.strip_prefix('’')
                            && after.as_bytes().first().is_some_and(|&nb| is_word(nb))
                        {
                            i += '’'.len_utf8() + 1;
                            while i < len && bytes[i].is_ascii() && is_word(bytes[i]) {
                                i += 1;
                            }
                            continue;
                        }
                        break;
                    } else {
                        break;
                    }
                }
                visit(count, start, i)?;
                count += 1;
            } else {
                i += 1;
                visit(count, start, i)?;
                count += 1;
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() {
                i += ch.len_utf8();
                continue;
            }
            let start = i;
            if is_han(ch) {
                i += ch.len_utf8();
                while i < len && !bytes[i].is_ascii() {
                    let nc = text[i..].chars().next().unwrap();
                    if is_han(nc) {
                        i += nc.len_utf8();
                    } else {
                        break;
                    }
                }
                visit(count, start, i)?;
                count += 1;
            } else {
                i += ch.len_utf8();
                visit(count, start, i)?;
                count += 1;
            }
        }
    }
    Ok(())
}

static ZH: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
一方面 另一方面 其中之一 也就是 具体来说 也就是说 换句话说 以及其他 可以说 实际上 不仅仅 首先是 为什么 怎么样 如果说 事实上 一般来说 所以说 然而却 之所以 所有的 为了使 由于其 越来越".split_whitespace().collect()
});

static PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\p{Han}+|[\p{L}\p{M}\p{N}--\p{Han}]+(?:[-’'][\p{L}\p{M}\p{N}--\p{Han}]+)*|[^\s]")
        .unwrap()
});

// Keep the dot in a run of short dotted forms or before an isolated
// lowercase continuation. Ordinary sentence boundaries end a phrase.
fn attached_period(tail: &str) -> bool {
    let Some(after) = tail.strip_prefix('.') else {
        return false;
    };
    let mut parts = after.split_whitespace();
    let Some(next) = parts.next() else {
        return false;
    };
    next.starts_with(char::is_lowercase)
        && if parts.next().is_some() {
            next.ends_with('.')
        } else {
            next.chars().all(char::is_alphabetic)
        }
}

/// Reconstruct one YAKE metadata field for a concordance. Keep punctuation
/// tokens as barriers, except for periods consumed as part of a word.
pub fn yake_field_tokens(text: &str) -> Vec<String> {
    let mut consumed = 0;
    PARTS
        .find_iter(text)
        .filter_map(|part| {
            if part.start() < consumed {
                return None;
            }
            let token = part.as_str();
            if token.chars().any(char::is_alphabetic) && attached_period(&text[part.end()..]) {
                consumed = part.end() + 1;
            }
            Some(token.replace(['\'', '’'], " "))
        })
        .collect()
}

type Phrase = [usize; 3];
const GAP: usize = usize::MAX;

#[derive(Default)]
struct Context {
    unique: usize,
    count: usize,
}
impl Context {
    fn diversity(&self) -> f64 {
        self.unique as f64 / self.count.max(1) as f64
    }
}

#[derive(Default)]
struct Word {
    excluded: bool,
    count: usize,
    uppercase: usize,
    initial: usize,
    sentences: Vec<usize>,
    left: Context,
    right: Context,
    cost: f64,
}
impl Word {
    fn update(&mut self, raw: &str, sentence: usize, head: bool) {
        self.count += 1;
        if self.sentences.last().copied() != Some(sentence) {
            self.sentences.push(sentence);
        }
        if raw.chars().next().is_some_and(char::is_uppercase) {
            if !raw.chars().any(char::is_lowercase) {
                self.uppercase += 1;
            } else if !head {
                self.initial += 1;
            }
        }
    }
    fn measure(&mut self, peak: f64, scale: f64, total: usize) {
        let tf = self.count as f64;
        let casing = self.initial.max(self.uppercase) as f64 / (1. + tf.ln());
        let k = self.sentences.len();
        let middle = (self.sentences[(k - 1) / 2] as f64 + self.sentences[k / 2] as f64) * 0.5;
        let position = (3. + middle).ln().ln();
        let coverage = k as f64 / total as f64;
        let frequency = tf / scale;
        let context = 1. + (self.left.diversity() + self.right.diversity()) * tf / peak;
        self.cost = position * context / (casing + (frequency + coverage) / context);
    }
}

#[derive(Default)]
struct Occurrences {
    count: usize,
    sources: KeywordFields,
}

#[derive(Default)]
struct DocumentModel {
    // Keep the displayed spellings distinct even when singular and plural
    // share the same term statistics.
    forms: FIndexMap<Arc<str>, usize>,
    words: FIndexMap<Arc<str>, Word>,
    links: HashMap<(usize, usize), usize>,
    candidates: FIndexMap<Phrase, Occurrences>,
    sentences: usize,
    lower_buf: String,
}
impl DocumentModel {
    fn intern(&mut self, token: &str, stops: &HashSet<&str>) -> (usize, usize) {
        let lower: &str = if token.bytes().any(|b| b.is_ascii_uppercase())
            || !token.is_ascii()
                && token
                    .chars()
                    .any(|c| !('\u{4E00}'..='\u{9FFF}').contains(&c) && c.is_uppercase())
        {
            self.lower_buf.clear();
            for c in token.chars() {
                for lc in c.to_lowercase() {
                    self.lower_buf.push(lc);
                }
            }
            self.lower_buf.as_str()
        } else {
            token
        };
        if let Some((form, _, &term)) = self.forms.get_full(lower) {
            return (form, term);
        }
        let name = if let Some(existing) = self.words.get_index_of(lower) {
            self.words.get_index(existing).unwrap().0.clone()
        } else {
            Arc::<str>::from(lower)
        };
        let stem_str = lower
            .strip_suffix('s')
            .filter(|base| base.chars().take(3).count() == 3);
        let term = if let Some(s) = stem_str {
            if let Some(id) = self.words.get_index_of(s) {
                id
            } else {
                let key = Arc::<str>::from(s);
                let excluded = key.chars().count() <= 2
                    || stops.contains(key.as_ref())
                    || stops.contains(name.as_ref());
                self.words
                    .insert_full(
                        key,
                        Word {
                            excluded,
                            ..Default::default()
                        },
                    )
                    .0
            }
        } else if let Some(id) = self.words.get_index_of(name.as_ref()) {
            id
        } else {
            let excluded = name.chars().count() <= 2 || stops.contains(name.as_ref());
            self.words
                .insert_full(
                    name.clone(),
                    Word {
                        excluded,
                        ..Default::default()
                    },
                )
                .0
        };
        let (form, _) = self.forms.insert_full(name, term);
        (form, term)
    }

    // Only word statistics and complete candidates accumulate across fields.
    // The sentence head, n-gram prefix and context links always start afresh.
    fn add_field(
        &mut self,
        text: &str,
        source: KeywordFields,
        max_words: usize,
        control: &RunControl,
    ) -> Result<()> {
        let model = self;
        let (mut latin, mut han) = (0, 0);
        let mut fast_ok = true;
        for c in text.chars() {
            if c.is_ascii() {
                if c.is_ascii_alphabetic() {
                    latin += 1;
                }
            } else if ('一'..='鿿').contains(&c) {
                han += 1;
            } else if !matches!(
                c,
                '，' | '。'
                    | '；'
                    | '、'
                    | '：'
                    | '！'
                    | '？'
                    | '（'
                    | '）'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '【'
                    | '】'
                    | '《'
                    | '》'
                    | '—'
                    | '…'
                    | '–'
                    | '°'
                    | '±'
                    | '×'
                    | '\u{3000}'
                    | '·'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
            ) {
                fast_ok = false;
            }
        }
        let stops = if han >= latin { &*ZH } else { &*EN };
        let mut head = true;
        let (mut a, mut b) = (GAP, GAP);
        let mut consumed = 0;
        let mut visit = |i: usize, start: usize, end: usize| -> Result<()> {
            if i.is_multiple_of(512) {
                control.check()?
            }
            if start < consumed {
                return Ok(());
            }
            let token = &text[start..end];
            if !token.chars().any(char::is_alphabetic) {
                if matches!(token, "." | "!" | "?" | "。" | "！" | "？") {
                    head = true;
                }
                (a, b) = (GAP, GAP);
                return Ok(());
            }
            if head {
                model.sentences += 1;
            }
            let token = if attached_period(&text[end..]) {
                consumed = end + 1;
                &text[start..consumed]
            } else {
                token
            };
            let (c, term) = model.intern(token, stops);
            model.words[term].update(token, model.sentences - 1, head);
            head = false;
            if b != GAP {
                let prev = model.forms[b];
                let count = model.links.entry((prev, term)).or_default();
                model.words[prev].right.count += 1;
                model.words[term].left.count += 1;
                if *count == 0 {
                    model.words[prev].right.unique += 1;
                    model.words[term].left.unique += 1;
                }
                *count += 1;
            }
            if !model.words[term].excluded {
                for (st, key) in [(c, [c, GAP, GAP]), (b, [b, c, GAP]), (a, [a, b, c])]
                    .into_iter()
                    .take(max_words)
                {
                    if st != GAP && !model.words[model.forms[st]].excluded {
                        let hits = model.candidates.entry(key).or_default();
                        hits.count += 1;
                        hits.sources.include(source);
                    }
                }
            }
            (a, b) = (b, c);
            Ok(())
        };
        if fast_ok {
            scan_fast(text, &mut visit)?;
        } else {
            for (i, m) in PARTS.find_iter(text).enumerate() {
                visit(i, m.start(), m.end())?;
            }
        }
        Ok(())
    }

    fn measure(&mut self) {
        let peak = self.words.values().map(|w| w.count).max().unwrap_or(1) as f64;
        let mut n = 0.;
        let mut mean = 0.;
        let mut squared = 0.;
        for word in self.words.values().filter(|w| !w.excluded) {
            n += 1.;
            let delta = word.count as f64 - mean;
            mean += delta / n;
            squared += delta * (word.count as f64 - mean);
        }
        if n == 0. {
            return;
        }
        let scale = mean + (squared / n).sqrt();
        for word in self.words.values_mut().filter(|w| !w.excluded) {
            word.measure(peak, scale, self.sentences);
        }
    }

    fn cost(&self, key: Phrase, count: usize) -> f64 {
        let [a, b, c] = key.map(|id| if id == GAP { GAP } else { self.forms[id] });
        let mut sum = self.words[a].cost;
        let mut product = sum;
        if b != GAP {
            if self.words[b].excluded {
                let following = self.links[&(a, b)] as f64 / self.words[a].count as f64;
                let preceding = self.links[&(b, c)] as f64 / self.words[c].count as f64;
                let penalty = 1. - following * preceding;
                product *= 1. + penalty;
                sum -= penalty;
            } else {
                sum += self.words[b].cost;
                product *= self.words[b].cost;
            }
        }
        if c != GAP {
            sum += self.words[c].cost;
            product *= self.words[c].cost;
        }
        product / ((1. + sum) * count as f64)
    }

    fn ranked(
        mut self,
        limit: usize,
        cfg: &AnalysisTuning,
        control: &RunControl,
    ) -> Result<Ranked> {
        if self.candidates.is_empty() {
            return Ok(Vec::new());
        }
        self.measure();
        control.check()?;
        let mut scores = Vec::with_capacity(self.candidates.len());
        for (index, (&key, hits)) in self.candidates.iter().enumerate() {
            if index.is_multiple_of(4096) {
                control.check()?
            }
            scores.push((self.cost(key, hits.count), index));
        }
        let mut accepted = HashMap::<Signature, usize>::default();
        let mut ranked = Vec::new();
        let mut candidates = scores.as_mut_slice();
        let mut seen = HashSet::default();
        let mut batch = limit.saturating_mul(3).max(32);
        while !candidates.is_empty() {
            control.check()?;
            let cmp = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
            // Most words can fall below a custom length threshold. Expand
            // the sorted prefix instead of repeatedly partitioning by k.
            let count = batch.min(candidates.len());
            batch = batch.saturating_mul(2);
            if count < candidates.len() {
                candidates.select_nth_unstable_by(count, cmp);
            }
            let (best, rest) = candidates.split_at_mut(count);
            best.sort_unstable_by(cmp);
            for (offset, &(cost, index)) in best.iter().enumerate() {
                if offset.is_multiple_of(4096) {
                    control.check()?;
                }
                let (&key, hits) = self.candidates.get_index(index).unwrap();
                let mut phrase = String::new();
                for id in key.into_iter().take_while(|&id| id != GAP) {
                    if !phrase.is_empty() {
                        phrase.push(' ');
                    }
                    phrase.push_str(self.forms.get_index(id).unwrap().0);
                }
                let normalized = candidate(&phrase);
                if cfg.keyword_min_chars > 1
                    && normalized
                        .as_ref()
                        .is_none_or(|word| !cfg.keep_keyword(word))
                {
                    continue;
                }
                // Track only eligible signatures. A short phrase cannot
                // suppress a longer candidate sharing its vocabulary.
                let (signature, len) = self.signature(key);
                let mask = accepted.entry(signature).or_default();
                if *mask & (0b111 << (len - 1)) != 0 {
                    continue;
                }
                *mask |= 1 << len;
                if let Some(normalized) = normalized
                    && seen.insert(normalized.clone())
                {
                    ranked.push((
                        normalized,
                        decimal(1. / (1. + cost), 1_000_000.),
                        hits.sources,
                    ));
                    if ranked.len() >= limit {
                        return Ok(ranked);
                    }
                }
            }
            candidates = rest;
        }
        Ok(ranked)
    }
    fn signature(&self, [a, b, c]: Phrase) -> (Signature, usize) {
        let length = 1 + usize::from(b != GAP) + usize::from(c != GAP);
        let last = [a, b, c][length - 1];
        let mut prefix = self.forms.get_index(a).unwrap().0.chars();
        let suffix = self
            .forms
            .get_index(last)
            .unwrap()
            .0
            .chars()
            .next_back()
            .unwrap();
        // Phrase boundary words always have at least three characters.
        let edges = [prefix.next().unwrap(), prefix.next().unwrap(), suffix];
        let mut vocabulary = [
            a,
            if a == b { GAP } else { b },
            if a == c || b == c { GAP } else { c },
        ];
        vocabulary.sort_unstable();
        (Signature { vocabulary, edges }, length)
    }
}

#[derive(Eq, Hash, PartialEq)]
struct Signature {
    vocabulary: Phrase,
    edges: [char; 3],
}

type Ranked = Vec<(Arc<str>, f64, KeywordFields)>;
struct Selection {
    rows: Ranked,
    fallback: bool,
}
fn title<'a>(doc: &'a Prepared, cfg: &AnalysisTuning) -> Option<&'a str> {
    (cfg.yake_include_title && !doc.synthetic_title && !doc.title.trim().is_empty())
        .then_some(doc.title.as_ref())
}

fn keywords<'a>(doc: &'a Prepared, cfg: &AnalysisTuning) -> Option<&'a str> {
    doc.keyword_field
        .as_deref()
        .filter(|v| cfg.yake_include_keywords && !v.trim().is_empty())
}

fn rank_document(doc: &Prepared, options: &Options, control: &RunControl) -> Result<Selection> {
    control.check()?;
    let cfg = &options.tuning;
    let limit = options.top_k_per_doc;
    let mut model = DocumentModel::default();
    if let Some(text) = title(doc, cfg) {
        model.add_field(text, KeywordFields::TITLE, cfg.yake_max_words, control)?;
    }
    // Stop at every source gap, including a filtered-out term, punctuation
    // and explicit breaks in multi-column bodies. Sorted input has no safe
    // token adjacency. Appended n-gram features are not source positions.
    let tokens = doc.keyword_tokens();
    let mut start = 0;
    for end in 1..=tokens.len() {
        if end == tokens.len()
            || !options.keep_original_order
            || doc.keyword_gaps.get(end) == Some(&true)
        {
            let run = &tokens[start..end];
            if let [token] = run {
                model.add_field(token, KeywordFields::BODY, cfg.yake_max_words, control)?;
            } else {
                model.add_field(
                    &run.join(" "),
                    KeywordFields::BODY,
                    cfg.yake_max_words,
                    control,
                )?;
            }
            start = end;
        }
    }
    if let Some(text) = keywords(doc, cfg) {
        model.add_field(text, KeywordFields::KEYWORDS, cfg.yake_max_words, control)?;
    }
    let rows = model.ranked(limit, cfg, control)?;
    if !rows.is_empty() {
        return Ok(Selection {
            rows,
            fallback: false,
        });
    }
    // The legacy backend ranks by token count when no eligible phrases
    // remain (notably Chinese two-character tokens and short acronyms).
    let mut counts = FIndexMap::<&str, usize>::default();
    for token in tokens {
        *counts.entry(token).or_default() += 1;
    }
    counts.sort_by(|_, a, _, b| b.cmp(a));
    let mut seen = HashSet::default();
    // Preserve the original frequency fallback's raw prefix when no new
    // candidate limits were requested, including punctuation-only entries.
    let scan = if cfg.keyword_min_chars == 1 && cfg.yake_max_words == 3 {
        limit
    } else {
        counts.len()
    };
    let rows = counts
        .into_iter()
        .take(scan)
        .filter_map(|(term, count)| {
            let keyword = candidate(term)?;
            if !cfg.keep_keyword(&keyword)
                || (cfg.yake_max_words < 3
                    && keyword.split_whitespace().count() > cfg.yake_max_words)
            {
                return None;
            }
            seen.insert(keyword.clone())
                .then_some((keyword, count as f64, KeywordFields::BODY))
        })
        .take(limit)
        .collect::<Ranked>();
    Ok(Selection {
        fallback: !rows.is_empty(),
        rows,
    })
}

pub(super) fn extract(
    docs: &[Prepared],
    options: &Options,
    tables: &mut Tables,
    control: &RunControl,
) -> Result<StageRun> {
    let clock = Instant::now();
    let workers = runtime::threads();
    let mut publication = Publication::default();
    let mut fallback = 0;
    let mut empty = 0;
    let cfg = &options.tuning;
    let rank = |doc: &Prepared| rank_document(doc, options, control);
    // Limit scratch results to a small number of documents per worker.
    for chunk in docs.chunks((workers * 16).clamp(16, 256)) {
        let rows: Vec<Selection> = if chunk.len() >= 4 && workers > 1 {
            runtime::install(|| chunk.par_iter().map(rank).collect::<Result<Vec<_>>>())?
        } else {
            chunk.iter().map(rank).collect::<Result<Vec<_>>>()?
        };
        for (doc, ranked) in chunk.iter().zip(rows) {
            fallback += usize::from(ranked.fallback);
            empty += usize::from(ranked.rows.is_empty());
            for (i, (term, score, fields)) in ranked.rows.iter().enumerate() {
                publication.push(doc, options, tables, (term, *fields), *score, i + 1);
            }
        }
    }
    control.check()?;
    publication.finish(options, tables, true);
    let name = if options.keyword_method == KeywordMethod::Auto {
        "自动 · YAKE"
    } else {
        "YAKE"
    };
    let mut sources = vec![];
    if cfg.yake_include_title {
        sources.push("title");
    }
    sources.push("filtered_tokens");
    if cfg.yake_include_keywords {
        sources.push("keyword_field");
    }
    let mut run = StageRun::elapsed(clock, name, docs.len(), tables.keyword_result.len());
    if options.preview_stages {
        let snippet = |s: &str| s.chars().take(350).collect::<String>();
        run.samples = docs
            .iter()
            .take(5)
            .map(|doc| {
                serde_json::json!({
                    "doc_id":doc.id, "title":title(doc, cfg).map(snippet),
                    "filtered_tokens":doc.keyword_tokens().iter().take(50).collect::<Vec<_>>(),
                    "keyword_field":keywords(doc, cfg).map(snippet),
                    "gap_before":doc.keyword_gaps.iter().take(50).collect::<Vec<_>>(),
                    "synthetic_title":doc.synthetic_title
                })
            })
            .collect();
    }
    let checked = docs
        .iter()
        .filter(|doc| !doc.keyword_gaps.is_empty())
        .count();
    let excluded = docs
        .iter()
        .map(|doc| doc.tokens.len() - doc.keyword_tokens().len())
        .sum::<usize>();
    run.details = serde_json::json!({
        "requested_keyword_method":options.keyword_method,
        "top_k_per_doc":options.top_k_per_doc, "top_k_project":options.top_k_project,
        "project_scoring":cfg.project_scoring.audit_name(),
        "project_min_docs":cfg.project_min_docs, "keyword_min_chars":cfg.keyword_min_chars,
        "keyword_method":"yake","max_ngram":cfg.yake_max_words,"context_window":1,
        "yake_include_title":cfg.yake_include_title, "yake_include_keywords":cfg.yake_include_keywords, "yake_max_words":cfg.yake_max_words,
        "deduplicate":"boundary_chars_and_vocabulary","fallback_documents":fallback,"empty_documents":empty,
        "source_fields":sources,
        "field_boundaries":"separate",
        "synthetic_titles_excluded":docs.iter().filter(|doc| doc.synthetic_title).count(),
        "source_document_counts":{
            "title":docs.iter().filter(|doc| title(doc, cfg).is_some()).count(),
            "filtered_tokens":docs.iter().filter(|doc| !doc.keyword_tokens().is_empty()).count(),
            "keyword_field":docs.iter().filter(|doc| keywords(doc, cfg).is_some()).count()
        },
        "boundaries":{"method":if options.keep_original_order { "source_gaps_when_ordered" } else { "single_tokens" },
            "source_checked_documents":checked, "token_only_documents":docs.len()-checked,
            "excluded_appended_ngrams":excluded,
            "gap_count":docs.iter().map(|doc| doc.keyword_gaps.iter().filter(|&&g| g).count()).sum::<usize>()},
        "score":"1 / (1 + YAKE cost)","fallback_score":"token_frequency"
    });
    Ok(run)
}

#[cfg(test)]
mod tests {
    use crate::{analyze, exchange};
    use anyhow::Result;
    use serde_json::json;

    #[test]
    fn selected_sources_and_ngram_limit_reach_both_candidates_and_report() -> Result<()> {
        for (title, keywords, max) in [(false, false, 1), (true, false, 2), (false, true, 3)] {
            let input = json!({
                "stage":"filtered",
                "documents":[{"doc_id":"x","title":"Sentinel","metadata":{"keyword_field":"Secretword"},
                    "filtered_tokens":["battery","solar","reactor"]}],
                "options":{"keywords":true,"keyword_method":"yake","top_k_per_doc":30,
                    "tuning":{"yake_include_title":title,"yake_include_keywords":keywords,"yake_max_words":max}}
            });
            let report = analyze(serde_json::from_value(input)?)?;
            let rows = &report.tables.keyword_result;
            assert_eq!(
                rows.iter().any(|row| row.keyword.contains("sentinel")),
                title
            );
            assert_eq!(
                rows.iter().any(|row| row.keyword.contains("secretword")),
                keywords
            );
            assert_eq!(
                rows.iter()
                    .map(|row| row.keyword.split_whitespace().count())
                    .max(),
                Some(max)
            );
            let details = &report.operations["keyword_extraction"].details;
            assert_eq!(details["max_ngram"], max);
            let fields = details["source_fields"].as_array().unwrap();
            assert_eq!(fields.contains(&json!("title")), title);
            assert_eq!(fields.contains(&json!("keyword_field")), keywords);
            let notes = exchange::analysis_report(&report, "结果")?.notes.join(" ");
            assert_eq!(notes.contains("标题"), title);
            assert_eq!(notes.contains("关键词字段"), keywords);
            assert!(notes.contains(&format!("最多含 {max} 个词")));
        }
        Ok(())
    }

    #[test]
    fn short_token_fallback_fills_top_k_from_eligible_terms() -> Result<()> {
        let report = analyze(serde_json::from_value(json!({
            "stage":"filtered",
            "documents":[{"doc_id":"x","filtered_tokens":["甲","甲","乙","稀土"]}],
            "options":{"keywords":true,"keyword_method":"yake","top_k_per_doc":1,
                "tuning":{"keyword_min_chars":2}}
        }))?)?;
        assert_eq!(
            report.operations["keyword_extraction"].details["fallback_documents"],
            1
        );
        assert_eq!(&*report.tables.keyword_result[0].keyword, "稀土");
        Ok(())
    }

    #[test]
    fn fast_scanner_matches_regex_parts_exactly() {
        let samples = [
            "Vulkan 1.4 memory-bandwidth and GPU’s cache-hit ratio!",
            "新能源汽车动力电池，2026年同比增长35%！don't stop.",
            "foo--bar foo' 'bar (test) e.g. next word。中文与English混合。",
            "   \t\n  123-456 a-b-c U.S.A. 中文—破折号……“引号”",
            "温度 25°C ± 0.5–1.0×10\u{3000}·「α」「β」「μ」é ü",
        ];
        for s in samples {
            let expected: Vec<&str> = super::PARTS.find_iter(s).map(|m| m.as_str()).collect();
            let mut got = Vec::new();
            super::scan_fast(s, &mut |_, st, ed| {
                got.push(&s[st..ed]);
                Ok(())
            })
            .unwrap();
            assert_eq!(got, expected, "mismatch on: {s:?}");
        }
    }
}
