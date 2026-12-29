//! Unit support (including singleton units), distinct document support and
//! pair support are computed on exactly the same post-focus stream.
use crate::{
    Cooccurrence, Options, Projection, RunControl, StageRun, Tables,
    language::Sources,
    prepare::Prepared,
    tuning::{PairScore, PairUnit},
};
use anyhow::{Context, Result};
use indexmap::{IndexMap, IndexSet};
use serde_json::json;
use std::{ops::Range, sync::Arc, time::Instant};
use textflow_language::semantic::token_boundaries;

impl Options {
    pub(crate) fn needs_sentence_boundaries(&self) -> bool {
        std::iter::once(self)
            .chain(self.analysis_passes.iter().map(|p| &p.options))
            .any(|o| o.cooccurrence && o.tuning.requires_sentences())
    }
}

impl PairUnit {
    pub fn key(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Sentence => "sentence",
            Self::Document => "document",
        }
    }
}
impl PairScore {
    pub fn key(self) -> &'static str {
        match self {
            Self::LogCount => "log_count",
            Self::Count => "count",
            Self::Share => "share",
            Self::Pmi => "pmi",
            Self::Npmi => "npmi",
            Self::Llr => "llr",
        }
    }
}

/// Recover boundaries on the *unfocused* stream so removing a sentence's
/// first term cannot attach its survivors to the preceding sentence. Return
/// the number of isolated, unaligned tokens for the run audit.
pub fn sentence_segments(
    tokens: &[String],
    raw: Option<&str>,
    check: &(dyn Fn() -> Result<()> + Sync),
) -> Result<(Vec<Range<usize>>, usize)> {
    if tokens.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let text = raw.filter(|s| !s.trim().is_empty()).context(
        "按句共现或限制窗口跨句需要原文和原词序，请补充 raw_text 或改用文档、允许跨句的滑窗",
    )?;
    let boundaries = token_boundaries(text, tokens, check)?;
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, &cut) in boundaries.sentence_before.iter().enumerate().skip(1) {
        if cut {
            parts.push(start..i);
            start = i;
        }
    }
    parts.push(start..tokens.len());
    Ok((parts, tokens.len() - boundaries.matched_tokens))
}

#[derive(Default)]
struct Support {
    hits: usize,
    docs: usize,
    last_doc: usize,
}

#[derive(Default)]
struct Counter<'a> {
    words: IndexSet<&'a str>,
    margins: Vec<usize>,
    last: Vec<usize>,
    pairs: IndexMap<(usize, usize), Support>,
    units: usize,
    updates: usize,
    ids: Vec<usize>,
    window: Vec<(usize, usize)>,
}
impl<'a> Counter<'a> {
    fn segment(
        &mut self,
        words: impl Iterator<Item = &'a str>,
        doc: usize,
        width: Option<usize>,
        control: &RunControl,
    ) -> Result<()> {
        self.ids.clear();
        for term in words {
            let (id, added) = self.words.insert_full(term);
            if added {
                self.margins.push(0);
                self.last.push(0);
            }
            self.ids.push(id);
        }
        if self.ids.is_empty() {
            return Ok(());
        }
        let mut add = |key: (usize, usize), hits: usize| -> Result<()> {
            self.updates += 1;
            if self.updates.is_multiple_of(16384) {
                control.check()?;
            }
            let count = self.pairs.entry(key).or_default();
            count.hits += hits;
            if count.last_doc != doc + 1 {
                count.docs += 1;
                count.last_doc = doc + 1;
            }
            Ok(())
        };
        if let Some(w) = width {
            self.units += self.ids.len();
            // A token at i contributes starts max(0,i+1-w)..=i, excluding
            // starts already covered by the same token's last occurrence.
            for (i, &id) in self.ids.iter().enumerate() {
                self.margins[id] += w.min(i + 1 - self.last[id]);
                self.last[id] = i + 1;
            }
            for &id in &self.ids {
                self.last[id] = 0;
            }
            textflow_kernels::window_updates(&self.ids, w, &mut self.window, add)?;
        } else {
            self.units += 1;
            self.ids.sort_unstable();
            self.ids.dedup();
            for (i, &a) in self.ids.iter().enumerate() {
                self.margins[a] += 1;
                for &b in &self.ids[i + 1..] {
                    add((a, b), 1)?;
                }
            }
        }
        Ok(())
    }

    fn finish(self, o: &Options) -> Vec<Cooccurrence> {
        let cfg = &o.tuning;
        let words: Vec<Arc<str>> = self.words.into_iter().map(Arc::from).collect();
        let mut rows = self
            .pairs
            .into_iter()
            .filter(|(_, v)| v.hits >= o.min_cooccurrence && v.docs >= cfg.pair_min_docs)
            .map(|((a, b), support)| {
                let (x, y) = (self.margins[a], self.margins[b]);
                Cooccurrence {
                    term_a: words[a].clone(),
                    term_b: words[b].clone(),
                    cooccurrence_count: support.hits,
                    count_unit: cfg.cooccurrence_unit.key(),
                    document_support: support.docs,
                    unit_support_a: x,
                    unit_support_b: y,
                    total_units: self.units,
                    score_method: cfg.cooccurrence_score.key(),
                    score: score(cfg.cooccurrence_score, support.hits, x, y, self.units),
                }
            })
            .collect::<Vec<_>>();
        // Stable by encounter order on ties; preserve the old count ordering
        // even for very large counts that round to the same log score.
        rows.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.cooccurrence_count.cmp(&a.cooccurrence_count))
        });
        if cfg.pair_limit > 0 {
            rows.truncate(cfg.pair_limit);
        }
        if cfg.cooccurrence_score == PairScore::Share {
            let total = rows
                .iter()
                .map(|r| r.cooccurrence_count as f64)
                .sum::<f64>();
            for row in &mut rows {
                row.score /= total;
            }
        }
        rows
    }
}

fn score(method: PairScore, joint: usize, left: usize, right: usize, total: usize) -> f64 {
    let (c, x, y, n) = (joint as f64, left as f64, right as f64, total as f64);
    match method {
        PairScore::Count | PairScore::Share => c,
        PairScore::LogCount => ((c + 1.).ln() * 10_000.).round_ties_even() / 10_000.,
        PairScore::Pmi => (c * n / (x * y)).log2(),
        PairScore::Npmi if joint == total => 1.,
        PairScore::Npmi => ((c * n / (x * y)).log2() / (n / c).log2()).clamp(-1., 1.),
        PairScore::Llr => {
            let mut g = 0.;
            for (observed, expected) in [
                (c, x * y / n),
                (x - c, x * (n - y) / n),
                (y - c, (n - x) * y / n),
                (n - x - (y - c), (n - x) * (n - y) / n),
            ] {
                if observed > 0. {
                    g += observed * (observed / expected).ln();
                }
            }
            (2. * g).max(0.)
        }
    }
}

pub(crate) fn project(
    docs: &[Prepared],
    sources: &Sources,
    o: &Options,
    tables: &mut Tables,
    control: &RunControl,
) -> Result<StageRun> {
    let start = Instant::now();
    let cfg = &o.tuning;
    let focus = o
        .focus
        .as_ref()
        .filter(|f| f.consumers.contains(&Projection::CooccurrenceAnalysis))
        .map(|f| f.candidates(tables).2);
    let width = (cfg.cooccurrence_unit == PairUnit::Window).then_some(o.cooccurrence_window);
    let impossible = o.min_cooccurrence > docs.iter().map(|d| d.tokens.len()).sum::<usize>()
        || cfg.pair_min_docs > docs.len()
        || width == Some(1);
    let mut counter = Counter::default();
    let mut isolated = 0;
    for (i, d) in docs.iter().enumerate() {
        control.check()?;
        let mut process = |range: Range<usize>| {
            let words = d.tokens[range]
                .iter()
                .map(String::as_str)
                .filter(|t| focus.as_ref().is_none_or(|v| v.retains(t)));
            if impossible {
                let n = words.count();
                counter.units += if width.is_some() {
                    n
                } else {
                    usize::from(n > 0)
                };
                Ok(())
            } else {
                counter.segment(words, i, width, control)
            }
        };
        if cfg.requires_sentences() {
            let (segments, unmatched) =
                sentence_segments(&d.tokens, sources.raw_text(i), &|| control.check())?;
            isolated += unmatched;
            for range in segments {
                process(range)?;
            }
        } else {
            process(0..d.tokens.len())?;
        }
    }
    let total_units = counter.units;
    let candidates = counter.pairs.len();
    tables.cooccurrence_table = counter.finish(o);
    let mut info = StageRun::elapsed(
        start,
        match cfg.cooccurrence_unit {
            PairUnit::Window => "滑动窗口共现",
            PairUnit::Document => "同篇共现",
            PairUnit::Sentence => "同句共现",
        },
        docs.len(),
        tables.cooccurrence_table.len(),
    );
    info.details = json!({
        "cooccurrence_unit":cfg.cooccurrence_unit,"cooccurrence_window":width,
        "min_cooccurrence":o.min_cooccurrence,"cross_sentence":cfg.cross_sentence,
        "cooccurrence_score":cfg.cooccurrence_score,"pair_min_docs":cfg.pair_min_docs,
        "total_units":total_units,"isolated_tokens":isolated,"pair_limit":cfg.pair_limit,
        "candidate_pairs":candidates,"focused":focus.is_some()
    });
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze;
    use serde_json::Value;

    #[test]
    fn windows_keep_exact_margins_and_original_tie_breakers() -> Result<()> {
        let docs = [
            vec!["z", "a", "a", "b", "z", "c", "a", "z", "b", "b", "a", "a"],
            vec!["a", "b", "z", "c"],
            vec!["a"],
            vec![],
            vec!["z", "b", "c"],
        ];
        for width in 1..=15 {
            let mut counter = Counter::default();
            for (i, doc) in docs.iter().enumerate() {
                counter.segment(doc.iter().copied(), i, Some(width), &RunControl::default())?;
            }
            let options = Options {
                cooccurrence_window: width,
                min_cooccurrence: 1,
                ..Default::default()
            };
            let rows = counter.finish(&options);
            let old = textflow_kernels::shared_statistics(
                docs.iter().map(|doc| ("id", None, doc.iter().copied())),
                textflow_kernels::Request {
                    cooccurrence: Some((width, 1)),
                    ..Default::default()
                },
            )
            .3;
            assert_eq!(rows.len(), old.len());
            for (r, (a, b, n)) in rows.iter().zip(old) {
                assert_eq!((&r.term_a, &r.term_b, r.cooccurrence_count), (&a, &b, n));
                let mut expected = (0, 0, 0, 0);
                for doc in &docs {
                    let mut counted = false;
                    for i in 0..doc.len() {
                        let window = &doc[i..(i + width).min(doc.len())];
                        let has_a = window.contains(&a.as_ref());
                        let has_b = window.contains(&b.as_ref());
                        expected.0 += usize::from(has_a);
                        expected.1 += usize::from(has_b);
                        expected.2 += usize::from(has_a && has_b);
                        counted |= has_a && has_b;
                    }
                    expected.3 += usize::from(counted);
                }
                assert_eq!(
                    (r.unit_support_a, r.unit_support_b, n, r.document_support),
                    expected
                );
                assert_eq!(r.total_units, 20);
            }
        }
        Ok(())
    }

    fn request() -> Value {
        json!({"stage":"filtered","documents":[
            {"doc_id":"a","raw_text":"solar, battery storage. Battery and storage!\nwind","filtered_tokens":["solar","battery","storage","battery","storage","wind"]},
            {"doc_id":"b","raw_text":"wind。solar","filtered_tokens":["wind","solar"]}
        ],"options":{"cooccurrence":true,"cooccurrence_window":5,"min_cooccurrence":1}})
    }
    #[test]
    fn unit_selection_and_document_threshold_control_independent_support() -> Result<()> {
        for (unit, cross, expected, units) in [
            ("window", true, 4, 8),
            ("window", false, 3, 8),
            ("sentence", false, 2, 5),
            ("document", true, 1, 2),
        ] {
            let mut q = request();
            q["options"]["tuning"] = json!({"cooccurrence_unit":unit,"cross_sentence":cross,"cooccurrence_score":"npmi"});
            let report = analyze(serde_json::from_value(q.clone())?)?;
            let rows = &report.tables.cooccurrence_table;
            let pair = rows
                .iter()
                .find(|r| &*r.term_a == "battery" && &*r.term_b == "storage")
                .unwrap();
            assert_eq!(
                (
                    pair.cooccurrence_count,
                    pair.document_support,
                    pair.total_units
                ),
                (expected, 1, units)
            );
            assert_eq!(pair.count_unit, unit);
            assert_eq!(pair.score_method, "npmi");
            if !cross {
                assert!(rows.iter().all(|r| &*r.term_b != "wind"));
            }
            assert_eq!(
                report.operations["cooccurrence_analysis"].details["total_units"],
                units
            );
            q["options"]["tuning"]["pair_min_docs"] = json!(2);
            let filtered = analyze(serde_json::from_value(q)?)?;
            assert!(
                filtered
                    .tables
                    .cooccurrence_table
                    .iter()
                    .all(|r| r.document_support >= 2)
            );
        }
        Ok(())
    }
    #[test]
    fn no_original_text_cannot_silently_merge_sentences() -> Result<()> {
        let mut q = request();
        q["options"]["tuning"] = json!({"cooccurrence_unit":"sentence"});
        q["documents"][0]["raw_text"] = Value::Null;
        assert!(analyze(serde_json::from_value(q)?).is_err());
        Ok(())
    }
    #[test]
    fn association_handles_zero_cells_and_negative_scores() {
        assert_eq!(score(PairScore::Pmi, 2, 2, 2, 8), 2.);
        assert_eq!(score(PairScore::Npmi, 2, 2, 2, 8), 1.);
        assert_eq!(score(PairScore::Npmi, 2, 2, 2, 2), 1.);
        assert_eq!(score(PairScore::Llr, 2, 2, 2, 2), 0.);
        assert!((score(PairScore::Llr, 2, 2, 2, 4) - 8. * 2f64.ln()).abs() < 1e-10);
        assert!(score(PairScore::Npmi, 1, 3, 3, 5) < 0.);
        assert_eq!(score(PairScore::Pmi, 1, 2, 2, 4), 0.);
    }
}
