//! Per-document graph rankers. The two word graphs are sparse. The two topic
//! graphs are complete only over a short list. See docs/keywords-graph.md.
use super::{ZH_BOUNDARIES, is_content, join_terms, normalize};
use crate::{AnalysisTuning, KeywordMethod, RunControl};
use anyhow::Result;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::cmp::Reverse;

#[cfg(test)]
mod tests;
mod topics;

const TOLERANCE: f64 = 1e-6;
const TEXT_WINDOW: usize = 2;
const POSITION_WINDOW: usize = 10;
const SALIENT_DIVISOR: usize = 3;
const MAX_TOKEN_BYTES: usize = 256;
const MAX_WORDS: usize = 4096;
const MAX_PAIRS: usize = 65_536;
const MAX_PHRASES: usize = 8192;
const MAX_TOPICAL: usize = 128;
const MAX_POSITIONS: usize = 16;
const OVERLAP: f64 = 0.25;
const BOOST: f64 = 1.1;

fn word_window(method: KeywordMethod, cfg: &AnalysisTuning) -> usize {
    match method {
        KeywordMethod::TextRank | KeywordMethod::PositionRank if cfg.rank_window > 0 => {
            cfg.rank_window
        }
        KeywordMethod::TextRank => TEXT_WINDOW,
        KeywordMethod::PositionRank => POSITION_WINDOW,
        _ => 1, // Topic methods use candidate positions rather than word edges.
    }
}

pub(super) fn parameters(method: KeywordMethod, cfg: &AnalysisTuning) -> Value {
    use KeywordMethod::*;
    let mut settings = json!({
        "damping": cfg.rank_damping, "l1_tolerance": TOLERANCE, "max_iterations": cfg.rank_iterations,
        "requested_window": cfg.rank_window,
        "max_input_token_bytes": MAX_TOKEN_BYTES, "max_words": MAX_WORDS,
        "max_phrase_words": 3, "max_multiword_candidates": MAX_PHRASES,
        "candidate_filter": "content_runs_or_repeated_ngrams",
        "boundaries": "source_gap_or_keyword_role_or_zh_boundary_or_adjacent_duplicate",
        "zh_boundaries": ZH_BOUNDARIES, "min_repeated_occurrences": cfg.term_support,
        "nested_candidates": "remove_when_fully_covered_by_one_longer_candidate",
        "position_unit": "filtered_token_1_based",
    });
    match method {
        TextRank | PositionRank => {
            settings["max_undirected_edges"] = json!(MAX_PAIRS);
            settings["phrase_score"] = json!("sum_word_scores");
            settings["window"] = json!(word_window(method, cfg));
            if matches!(method, TextRank) {
                settings["edge_weight"] = json!("binary");
                settings["salient_fraction"] = json!(1. / SALIENT_DIVISOR as f64);
                settings["phrase_filter"] =
                    json!("at_least_one_salient_other_words_salient_or_repeated");
            } else {
                settings["edge_weight"] = json!("cooccurrence_count");
                settings["prior"] = json!("sum_reciprocal_positions");
            }
        }
        TopicRank | MultipartiteRank => {
            settings["window"] = json!(cfg.rank_window);
            settings["window_scope"] =
                json!("candidate_start_distance_below_window_or_0_unbounded");
            settings["max_candidates"] = json!(MAX_TOPICAL);
            settings["max_positions_per_candidate"] = json!(MAX_POSITIONS);
            settings["position_sample"] = json!("evenly_spaced_occurrences");
            settings["edge_weight"] = json!("inverse_distance_sum");
            settings["linkage"] = json!("average_jaccard");
            settings["minimum_similarity"] = json!(OVERLAP);
            settings["representative"] = json!("first_occurrence");
            if matches!(method, MultipartiteRank) {
                settings["alpha"] = json!(BOOST);
            }
        }
        _ => return Value::Null,
    }
    settings
}

// Insertion order also fixes accumulation order for floating point arithmetic.
type Ordered<K, V> = IndexMap<K, V, foldhash::fast::RandomState>;
type Edges = Vec<Vec<(usize, f64)>>;
type Phrase = [usize; 3];
const GAP: usize = usize::MAX;

fn terms(key: &Phrase) -> &[usize] {
    match key {
        [_, GAP, _] => &key[..1],
        [_, _, GAP] => &key[..2],
        _ => key,
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    key: Phrase,
    first: usize,
    count: usize,
}

#[derive(Default)]
struct Word {
    first: usize,
    count: usize,
    prior: f64,
}

#[derive(Default)]
struct Occurrences {
    first: usize,
    count: usize,
    whole_run: bool,
}

#[derive(Default)]
struct Document {
    words: Ordered<String, Word>,
    phrases: Ordered<Phrase, Occurrences>,
    pairs: Ordered<(usize, usize), usize>,
}

impl Document {
    // Both graph construction and the later occurrence sampler must agree
    // when the same word can be a head or a reporting verb in this document.
    fn token_at<'a>(tokens: &'a [String], gaps: &[bool], index: usize) -> Option<&'a str> {
        tokens
            .get(index)
            .filter(|token| {
                token.len() <= MAX_TOKEN_BYTES && !super::is_reporting_boundary(tokens, gaps, index)
            })
            .map(String::as_str)
    }

    fn intern(&mut self, raw: &str, pos: usize) -> usize {
        // The upstream tokenizer usually emits normalized tokens already.
        // A frequent word then needs no temporary allocation on later hits.
        let id = if let Some(id) = self.words.get_index_of(raw) {
            id
        } else {
            let token = normalize(raw);
            if let Some(id) = self.words.get_index_of(token.as_str()) {
                id
            } else if self.words.len() < MAX_WORDS && is_content(&token) {
                self.words
                    .insert_full(
                        token,
                        Word {
                            first: pos,
                            ..Word::default()
                        },
                    )
                    .0
            } else {
                return GAP;
            }
        };
        let word = &mut self.words[id];
        word.count += 1;
        word.prior += 1. / pos as f64;
        id
    }

    // Prefixes and suffixes of the same phrase are allowed. "word word" and
    // "word other word" would count an identical node twice when scoring.
    fn record(&mut self, key: Phrase, first: usize) {
        let [a, b, c] = key;
        if a == GAP || b == GAP || a == b || a == c || b == c {
            return;
        }
        if let Some(found) = self.phrases.get_mut(&key) {
            found.count += 1;
        } else if self.phrases.len() < MAX_PHRASES {
            self.phrases.insert(
                key,
                Occurrences {
                    first,
                    count: 1,
                    whole_run: false,
                },
            );
        }
    }

    fn scan(
        tokens: &[String],
        gaps: &[bool],
        method: KeywordMethod,
        cfg: &AnalysisTuning,
        control: &RunControl,
    ) -> Result<Self> {
        let mut doc = Self::default();
        let window = word_window(method, cfg);
        // Keep enough history for three-word phrases even for a two-token
        // graph window. The validator caps a user-specified window at 64.
        let mut history = [GAP; 63];
        let prev = &mut history[..(window - 1).max(3)];
        let mut run = 0usize;
        for pos in 1..=tokens.len() + 1 {
            if pos.is_multiple_of(512) {
                control.check()?;
            }
            let id = Self::token_at(tokens, gaps, pos - 1).map_or(GAP, |s| doc.intern(s, pos));
            // In "solar energy energy storage", close the first phrase and
            // start the next one without shifting the word graph's positions.
            if id == GAP || id == prev[0] || gaps.get(pos - 1).copied().unwrap_or(false) {
                let key = match run {
                    2 => [prev[1], prev[0], GAP],
                    3 => [prev[2], prev[1], prev[0]],
                    _ => [GAP; 3],
                };
                if let Some(found) = doc.phrases.get_mut(&key) {
                    found.whole_run = true;
                }
                run = 0;
            }
            if id != GAP {
                run += 1;
                for &other in &prev[..window - 1] {
                    if other == GAP || id == other {
                        continue;
                    }
                    let pair = (id.min(other), id.max(other));
                    if let Some(count) = doc.pairs.get_mut(&pair) {
                        *count += 1;
                    } else if doc.pairs.len() < MAX_PAIRS {
                        doc.pairs.insert(pair, 1);
                    }
                }
                if run >= 2 {
                    doc.record([prev[0], id, GAP], pos - 1);
                    if run >= 3 {
                        doc.record([prev[1], prev[0], id], pos - 2);
                    }
                }
            }
            prev.rotate_right(1);
            prev[0] = id;
        }
        control.check()?;
        Ok(doc)
    }

    fn candidates(
        &self,
        cfg: &AnalysisTuning,
        keep_phrase: impl Fn(&[usize]) -> bool,
    ) -> Vec<Candidate> {
        let single = self.words.values().enumerate().map(|(i, w)| Candidate {
            key: [i, GAP, GAP],
            first: w.first,
            count: w.count,
        });
        let multi = self
            .phrases
            .iter()
            .filter(|(key, hit)| {
                (hit.whole_run || hit.count >= cfg.term_support as usize) && keep_phrase(terms(key))
            })
            .map(|(&key, hit)| Candidate {
                key,
                first: hit.first,
                count: hit.count,
            });
        let mut list: Vec<_> = single.chain(multi).collect();
        // Only accepted phrases can suppress a shorter form. Equal counts
        // imply full coverage because a phrase has no repeated word ids.
        let mut covered = foldhash::HashSet::default();
        for phrase in &list[self.words.len()..] {
            let ids = terms(&phrase.key);
            for &id in ids {
                if self.words[id].count == phrase.count {
                    covered.insert([id, GAP, GAP]);
                }
            }
            if ids.len() == 3 {
                for pair in ids.windows(2) {
                    let key = [pair[0], pair[1], GAP];
                    if self
                        .phrases
                        .get(&key)
                        .is_some_and(|hit| hit.count == phrase.count)
                    {
                        covered.insert(key);
                    }
                }
            }
        }
        // Apply the length gate before the bounded topic shortlist and before
        // choosing each cluster's representative. Short forms remain graph
        // context, but cannot displace a longer eligible phrase.
        list.retain(|c| {
            !covered.contains(&c.key)
                && (cfg.keyword_min_chars <= 1 || cfg.keep_keyword(&self.render(&c.key)))
        });
        list
    }

    fn render(&self, key: &Phrase) -> String {
        let parts = terms(key);
        if parts.len() == 1 {
            return self.words.get_index(parts[0]).unwrap().0.clone();
        }
        join_terms(
            &parts
                .iter()
                .map(|&id| self.words.get_index(id).unwrap().0.clone())
                .collect::<Vec<_>>(),
        )
    }

    fn word_scores(
        &self,
        text_rank: bool,
        cfg: &AnalysisTuning,
        control: &RunControl,
    ) -> Result<Vec<(Candidate, f64)>> {
        let mut edges = vec![Vec::new(); self.words.len()];
        for (&(a, b), &count) in &self.pairs {
            let weight = if text_rank { 1. } else { count as f64 };
            edges[a].push((b, weight));
            edges[b].push((a, weight));
        }
        let prior = self
            .words
            .values()
            .map(|w| if text_rank { 1. } else { w.prior })
            .collect();
        let scores = page_rank(edges, prior, cfg, control)?;
        // TextRank needs a salient anchor. Allow repeated neighbors, even
        // when their few distinct edges put them below the score threshold.
        let cutoff = if text_rank {
            let mut ordered = scores.clone();
            let n = ordered
                .len()
                .div_ceil(SALIENT_DIVISOR)
                .max(2)
                .min(ordered.len());
            *ordered
                .select_nth_unstable_by(n - 1, |a, b| b.total_cmp(a))
                .1
        } else {
            0.
        };
        Ok(self
            .candidates(cfg, |parts| {
                !text_rank
                    || (parts.iter().any(|&id| scores[id] >= cutoff)
                        && parts.iter().all(|&id| {
                            scores[id] >= cutoff
                                || self.words[id].count >= cfg.term_support as usize
                        }))
            })
            .into_iter()
            .map(|cand| (cand, terms(&cand.key).iter().map(|&id| scores[id]).sum()))
            .collect())
    }
}

// Rows contain outgoing arcs. Normalize them once. Dangling vertices send
// their mass back through the same prior as the random restart.
fn page_rank(
    mut edges: Edges,
    mut prior: Vec<f64>,
    cfg: &AnalysisTuning,
    control: &RunControl,
) -> Result<Vec<f64>> {
    debug_assert_eq!(edges.len(), prior.len());
    let total: f64 = prior.iter().sum();
    for p in &mut prior {
        *p /= total;
    }
    for row in &mut edges {
        let total: f64 = row.iter().map(|(_, w)| w).sum();
        for (_, w) in row {
            *w *= cfg.rank_damping / total;
        }
    }
    let mut scores = vec![1. / prior.len() as f64; prior.len()];
    let mut next = vec![0.; prior.len()];
    for _ in 0..cfg.rank_iterations {
        control.check()?;
        let mut restart = 1. - cfg.rank_damping;
        next.fill(0.);
        for (row, &mass) in edges.iter().zip(&scores) {
            if row.is_empty() {
                restart += cfg.rank_damping * mass;
            }
            for &(target, prob) in row {
                next[target] += prob * mass;
            }
        }
        let mut diff = 0.;
        for ((new, &p), &old) in next.iter_mut().zip(&prior).zip(&scores) {
            *new += restart * p;
            diff += (*new - old).abs();
        }
        std::mem::swap(&mut scores, &mut next);
        if diff <= TOLERANCE {
            break;
        }
    }
    Ok(scores)
}

pub(super) fn rank(
    tokens: &[String],
    gaps: &[bool],
    method: KeywordMethod,
    limit: usize,
    cfg: &AnalysisTuning,
    control: &RunControl,
) -> Result<Vec<(String, f64)>> {
    control.check()?;
    if tokens.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let doc = Document::scan(tokens, gaps, method, cfg, control)?;
    if doc.words.is_empty() {
        return Ok(Vec::new());
    }
    use KeywordMethod::*;
    let mut results = match method {
        TextRank | PositionRank => doc.word_scores(matches!(method, TextRank), cfg, control)?,
        TopicRank | MultipartiteRank => topics::rank(
            &doc,
            tokens,
            gaps,
            matches!(method, MultipartiteRank),
            cfg,
            control,
        )?,
        _ => anyhow::bail!("需要指定图关键词算法"),
    };
    control.check()?;
    results.sort_unstable_by(|(a, x), (b, y)| {
        y.total_cmp(x)
            .then_with(|| a.first.cmp(&b.first))
            .then_with(|| terms(&b.key).len().cmp(&terms(&a.key).len()))
            .then_with(|| a.key.cmp(&b.key))
    });
    // A protected phrase and several adjacent tokens can render identically.
    let mut unique = Ordered::default();
    for (cand, score) in results {
        unique.entry(doc.render(&cand.key)).or_insert(score);
        if unique.len() == limit {
            break;
        }
    }
    control.check()?;
    Ok(unique.into_iter().collect())
}
