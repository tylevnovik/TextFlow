//! Token-based RAKE and terminology extraction. See docs/keywords-terms.md.
use super::{ZH_BOUNDARIES, compact_script, is_content, join_terms, normalize};
use crate::{AnalysisTuning, KeywordMethod, RunControl, prepare::Prepared};
use anyhow::{Result, bail, ensure};
use foldhash::HashMap;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::cmp::Ordering;

mod cvalue;
#[cfg(test)]
mod tests;

const WIDTH: usize = 4;
const INTERIOR_COMPACT_WIDTH: usize = 2;
const MAX_TOKEN_BYTES: usize = 256;
const MAX_STREAM: usize = 8_000_000;
const MAX_WORDS: usize = 500_000;
const MAX_CANDIDATES: usize = 1_000_000;
const MAX_SEEDS: usize = 100;
const GAP: u32 = 0;
// Both bound a run. Only explicit punctuation and document ends are
// reliable anchors for a long, otherwise unattested compact-script phrase.
const DELIMITER: u32 = u32::MAX;

fn boundary(id: u32) -> bool {
    matches!(id, GAP | DELIMITER)
}

pub(super) fn parameters(method: KeywordMethod, cfg: &AnalysisTuning) -> Value {
    let mut settings = json!({
        "max_phrase_words": WIDTH, "min_support": cfg.term_support,
        "max_input_token_bytes": MAX_TOKEN_BYTES, "max_stream_ids": MAX_STREAM,
        "max_words": MAX_WORDS, "max_active_candidates": MAX_CANDIDATES,
        "boundaries": "source_gap_or_keyword_role_or_zh_boundary_or_adjacent_duplicate",
        "zh_boundaries": ZH_BOUNDARIES,
        "max_unconfirmed_interior_compact_words": INTERIOR_COMPACT_WIDTH,
        "compact_phrase_anchors": "document_edge_or_punctuation",
        "tie_break": "frequency_desc_first_occurrence_shorter",
    });
    match method {
        KeywordMethod::Rake => {
            settings["long_run_split"] = json!("repeated_adjacent_pairs_or_single_words");
            settings["phrase_score"] = json!("sum_degree_including_self_over_frequency");
        }
        KeywordMethod::CValue | KeywordMethod::NcValue => {
            settings["candidate_filter"] = json!("whole_run_repeated_distinct_words_or_compound");
            settings["empty_fallback"] = json!(if cfg.term_support <= 2 {
                "bigrams"
            } else {
                "none"
            });
            settings["length_factor"] = json!("log2(max(2,token_count))");
            settings["nesting_discount"] = json!("mean_frequency_distinct_positive_superterms");
            if method == KeywordMethod::NcValue {
                settings["max_context_seeds"] = json!(MAX_SEEDS);
                settings["context_window_each_side"] = json!(1);
                settings["c_weight"] = json!(1. - cfg.nc_context_weight);
                settings["context_weight"] = json!(cfg.nc_context_weight);
            }
        }
        _ => return Value::Null,
    }
    settings
}

pub(super) fn rank(
    tokens: &[String],
    gaps: &[bool],
    method: KeywordMethod,
    limit: usize,
    cfg: &AnalysisTuning,
    control: &RunControl,
) -> Result<Vec<(String, f64)>> {
    extract([(tokens, gaps)], method, limit, cfg, 1, control)
}

pub(super) fn project(
    docs: &[Prepared],
    method: KeywordMethod,
    limit: usize,
    cfg: &AnalysisTuning,
    control: &RunControl,
) -> Result<Vec<(String, f64)>> {
    extract(
        docs.iter()
            .map(|d| (d.keyword_tokens(), d.keyword_gaps.as_slice())),
        method,
        limit,
        cfg,
        cfg.project_min_docs,
        control,
    )
}

fn extract<'a>(
    docs: impl IntoIterator<Item = (&'a [String], &'a [bool])>,
    method: KeywordMethod,
    limit: usize,
    cfg: &AnalysisTuning,
    min_docs: usize,
    control: &RunControl,
) -> Result<Vec<(String, f64)>> {
    control.check()?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let corpus = Corpus::new(docs, min_docs > 1, control)?;
    let mut scores = match method {
        KeywordMethod::Rake => rake(&corpus, cfg.term_support, control)?,
        KeywordMethod::CValue | KeywordMethod::NcValue => cvalue::score(
            &corpus,
            method == KeywordMethod::NcValue,
            cfg,
            min_docs,
            control,
        )?,
        _ => bail!("此术语提取器只支持 RAKE、C-Value 和 NC-Value。"),
    };
    let mut output = IndexMap::new();
    let mut rest = scores.as_mut_slice();
    // A preserved phrase and a segmented phrase can have the same display
    // spelling. Only format the highest scoring prefix; extend it on collisions.
    let mut next = limit;
    while !rest.is_empty() && output.len() < limit {
        control.check()?;
        let batch = next.min(rest.len());
        // Length filters can reject most candidates. Grow the prefix on
        // retries instead of repeatedly partitioning the tail by a small k.
        next = next.saturating_mul(2);
        if batch < rest.len() {
            rest.select_nth_unstable_by(batch, Score::compare);
        }
        let (head, tail) = rest.split_at_mut(batch);
        head.sort_unstable_by(Score::compare);
        for (i, item) in head.iter().enumerate() {
            if i.is_multiple_of(1024) {
                control.check()?;
            }
            let parts: Vec<&str> = item
                .phrase
                .words()
                .iter()
                .map(|&id| corpus.words[id as usize].as_str())
                .collect();
            let phrase = join_terms(&parts);
            if !cfg.keep_keyword(&phrase) {
                continue;
            }
            output.entry(phrase).or_insert(item.score);
            if output.len() == limit {
                break;
            }
        }
        rest = tail;
    }
    control.check()?;
    Ok(output.into_iter().collect())
}

struct Corpus {
    words: IndexSet<String, foldhash::fast::RandomState>,
    has_compact: Vec<bool>,
    // Both ends are padded. All scans, including context scans, use these
    // boundaries so neither phrases nor neighbors can span documents.
    ids: Vec<u32>,
    // Only needed for project-level support. Punctuation and document
    // boundaries share a token id, so counting delimiters would overcount.
    doc_ends: Vec<u32>,
}

impl Corpus {
    fn end_run(ids: &mut Vec<u32>, marker: u32) {
        // Every stream starts with a document delimiter. Preserve explicit
        // punctuation when several adjacent tokens all act as boundaries.
        let last = ids.last_mut().unwrap();
        if !boundary(*last) {
            ids.push(marker);
        } else if marker == DELIMITER {
            *last = DELIMITER;
        }
    }

    fn new<'a>(
        docs: impl IntoIterator<Item = (&'a [String], &'a [bool])>,
        track_documents: bool,
        control: &RunControl,
    ) -> Result<Self> {
        let mut words = IndexSet::<_, foldhash::fast::RandomState>::default();
        words.insert(String::new());
        let mut has_compact = vec![false];
        let mut rejected_gap = foldhash::HashSet::default();
        let mut rejected_delim = foldhash::HashSet::default();
        let mut ids = vec![DELIMITER];
        let mut doc_ends = Vec::new();
        for (doc, gaps) in docs {
            control.check()?;
            let before = ids.len();
            ensure!(
                gaps.is_empty() || gaps.len() == doc.len(),
                "术语提取的原文边界与输入词项数量不一致。"
            );
            for (i, raw) in doc.iter().enumerate() {
                if i.is_multiple_of(1024) {
                    control.check()?;
                }
                let id =
                    if raw.len() > MAX_TOKEN_BYTES || super::is_reporting_boundary(doc, gaps, i) {
                        GAP
                    } else if let Some(id) = words.get_index_of(raw) {
                        // Already-normalized repetitions don't need a new String.
                        id as u32
                    } else if rejected_gap.contains(raw.as_str()) {
                        GAP
                    } else if rejected_delim.contains(raw.as_str()) {
                        DELIMITER
                    } else {
                        let token = normalize(raw);
                        if token.len() <= MAX_TOKEN_BYTES && is_content(&token) {
                            let is_compact = token.chars().any(compact_script);
                            let (index, inserted) = words.insert_full(token.into_owned());
                            if inserted {
                                has_compact.push(is_compact);
                            }
                            ensure!(
                                index <= MAX_WORDS,
                                "术语提取超过 {MAX_WORDS} 个不同实词，请缩小语料范围。"
                            );
                            index as u32
                        } else if !token.is_empty()
                            && token.chars().all(|c| {
                                c.is_ascii_punctuation()
                                    || matches!(c, '，' | '。' | '；' | '、' | '：' | '！' | '？')
                            })
                        {
                            if rejected_delim.len() < 4096 {
                                rejected_delim.insert(raw.as_str());
                            }
                            DELIMITER
                        } else {
                            if rejected_gap.len() < MAX_WORDS {
                                rejected_gap.insert(raw.as_str());
                            }
                            GAP
                        }
                    };
                if boundary(id) {
                    Self::end_run(&mut ids, id);
                    continue;
                }
                // gaps[i] describes the space BEFORE token i. Never inject
                // the omitted words into either the vocabulary or NC weights.
                if gaps.get(i) == Some(&true) || ids.last() == Some(&id) {
                    Self::end_run(&mut ids, GAP);
                }
                ids.push(id);
                // A trailing content word still needs one document boundary.
                ensure!(
                    ids.len() < MAX_STREAM,
                    "术语提取超过 {MAX_STREAM} 个词和分隔位置，请缩小语料范围。"
                );
            }
            Self::end_run(&mut ids, DELIMITER);
            if track_documents && ids.len() > before {
                doc_ends.push((ids.len() - 1) as u32);
            }
        }
        Ok(Self {
            words,
            has_compact,
            ids,
            doc_ends,
        })
    }

    // A single Han/kana token can itself be a compound. Long sequences
    // between function words often only look contiguous after cleaning.
    fn whole_run(&self, left: u32, words: &[u32], right: u32) -> bool {
        boundary(left)
            && boundary(right)
            && words.len() <= WIDTH
            && (words.len() <= INTERIOR_COMPACT_WIDTH
                || left == DELIMITER
                || right == DELIMITER
                || !words.iter().any(|&id| self.has_compact[id as usize]))
    }

    fn runs(&self) -> impl Iterator<Item = (&[u32], bool)> {
        let mut left = 0;
        self.ids
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(move |(right, &id)| {
                if !boundary(id) {
                    return None;
                }
                let words = &self.ids[left + 1..right];
                let whole = self.whole_run(self.ids[left], words, id);
                left = right;
                Some((words, whole))
            })
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct Phrase([u32; WIDTH]);

impl Phrase {
    fn new(words: &[u32]) -> Self {
        let mut key = [GAP; WIDTH];
        key[..words.len()].copy_from_slice(words);
        Self(key)
    }

    fn words(&self) -> &[u32] {
        &self.0[..self.0.iter().position(|&id| id == GAP).unwrap_or(WIDTH)]
    }
}

struct Score {
    phrase: Phrase,
    first: u32,
    frequency: u32,
    score: f64,
}

impl Score {
    fn compare(a: &Self, b: &Self) -> Ordering {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.frequency.cmp(&a.frequency))
            .then_with(|| a.first.cmp(&b.first))
            .then_with(|| a.phrase.cmp(&b.phrase))
    }
}

fn check_candidates(count: usize) -> Result<()> {
    ensure!(
        count <= MAX_CANDIDATES,
        "术语提取超过 {MAX_CANDIDATES} 个活动候选，请缩小语料范围或增加停用词。"
    );
    Ok(())
}

fn rake(corpus: &Corpus, support: u32, control: &RunControl) -> Result<Vec<Score>> {
    // Upstream cleaning may have removed every delimiter. Require repeated
    // evidence before joining long or weakly bounded compact-script runs.
    let mut pairs: HashMap<[u32; 2], u32> = HashMap::default();
    if corpus.runs().any(|(_, whole)| !whole) {
        for (i, pair) in corpus.ids.windows(2).enumerate() {
            if i.is_multiple_of(1024) {
                control.check()?;
            }
            if !boundary(pair[0]) && !boundary(pair[1]) {
                *pairs.entry([pair[0], pair[1]]).or_default() += 1;
                check_candidates(pairs.len())?;
            }
        }
    }
    let mut candidates = HashMap::<Phrase, Score>::default();
    let mut word_scores = vec![(0u32, 0u32); corpus.words.len()];
    let mut position = 0;
    for (run, whole) in corpus.runs() {
        let mut rest = run;
        while !rest.is_empty() {
            if position % 1024 < WIDTH {
                control.check()?;
            }
            let mut size = rest.len();
            if !whole {
                size = 1;
                while size < rest.len().min(WIDTH)
                    && !rest[..size].contains(&rest[size])
                    && pairs[&[rest[size - 1], rest[size]]] >= support
                {
                    size += 1;
                }
            }
            let words = &rest[..size];
            let phrase = Phrase::new(words);
            candidates
                .entry(phrase)
                .or_insert(Score {
                    phrase,
                    first: position as u32,
                    frequency: 0,
                    score: 0.,
                })
                .frequency += 1;
            check_candidates(candidates.len())?;
            for &id in words {
                let (degree, frequency) = &mut word_scores[id as usize];
                *degree += size as u32;
                *frequency += 1;
            }
            position += size;
            rest = &rest[size..];
        }
    }
    drop(pairs);
    let mut scores = Vec::with_capacity(candidates.len());
    for (i, mut item) in candidates.into_values().enumerate() {
        if i.is_multiple_of(1024) {
            control.check()?;
        }
        for &id in item.phrase.words() {
            let (degree, frequency) = word_scores[id as usize];
            item.score += f64::from(degree) / f64::from(frequency);
        }
        scores.push(item);
    }
    Ok(scores)
}
