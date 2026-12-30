//! Unit support (including singleton units), distinct document support and
//! pair support are computed on exactly the same post-focus stream.
use crate::{
    Cooccurrence, Options, Projection, RunControl, StageRun, Tables,
    language::Sources,
    prepare::Prepared,
    tuning::{PairScore, PairUnit},
};
use anyhow::{Context, Result};
use foldhash::{HashMap, HashMapExt};
use rayon::prelude::*;
use serde_json::json;
use std::{ops::Range, sync::Arc, time::Instant};
use textflow_kernels::runtime;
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

#[derive(Clone, Copy, Default)]
struct Support {
    hits: usize,
    docs: usize,
    last_doc: usize,
    first_seq: u64,
}

#[derive(Default)]
struct Counter<'a> {
    word_ids: HashMap<&'a str, usize>,
    words: Vec<&'a str>,
    margins: Vec<usize>,
    last: Vec<usize>,
    pairs: HashMap<(usize, usize), Support>,
    units: usize,
    updates: usize,
    next_seq: u64,
    ids: Vec<usize>,
    window: Vec<(usize, usize)>,
}
impl<'a> Counter<'a> {
    fn intern(&mut self, term: &'a str) -> usize {
        if let Some(&id) = self.word_ids.get(term) {
            id
        } else {
            let id = self.words.len();
            self.words.push(term);
            self.word_ids.insert(term, id);
            self.margins.push(0);
            self.last.push(0);
            id
        }
    }

    fn segment(
        &mut self,
        words: impl Iterator<Item = &'a str>,
        doc: usize,
        width: Option<usize>,
        control: &RunControl,
    ) -> Result<()> {
        self.ids.clear();
        for term in words {
            let id = self.intern(term);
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
            let count = self.pairs.entry(key).or_insert_with(|| {
                let seq = self.next_seq;
                self.next_seq += 1;
                Support {
                    first_seq: seq,
                    ..Default::default()
                }
            });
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
                (
                    support.first_seq,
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
                    },
                )
            })
            .collect::<Vec<_>>();
        let cmp = |(sa, a): &(u64, Cooccurrence), (sb, b): &(u64, Cooccurrence)| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.cooccurrence_count.cmp(&a.cooccurrence_count))
                .then_with(|| sa.cmp(sb))
        };
        if cfg.pair_limit > 0 && rows.len() > cfg.pair_limit.saturating_mul(2) {
            rows.select_nth_unstable_by(cfg.pair_limit, cmp);
            rows.truncate(cfg.pair_limit);
        }
        rows.sort_unstable_by(cmp);
        if cfg.pair_limit > 0 {
            rows.truncate(cfg.pair_limit);
        }
        let mut out: Vec<Cooccurrence> = rows.into_iter().map(|(_, r)| r).collect();
        if cfg.cooccurrence_score == PairScore::Share {
            let total = out.iter().map(|r| r.cooccurrence_count as f64).sum::<f64>();
            for row in &mut out {
                row.score /= total;
            }
        }
        out
    }
}

fn project_parallel<'a>(
    docs: &'a [Prepared],
    doc_segments: &[Option<Vec<Range<usize>>>],
    focus_cache: &HashMap<&'a str, bool>,
    width: Option<usize>,
    total_tokens: usize,
    control: &RunControl,
) -> Result<Counter<'a>> {
    let mut word_ids = HashMap::<&'a str, usize>::new();
    let mut words = Vec::<&'a str>::new();
    let mut doc_token_ids = Vec::<Vec<usize>>::with_capacity(docs.len());
    let mut total_units = 0usize;
    let retain = |t: &str| focus_cache.get(t).copied().unwrap_or(true);
    for (d, maybe_segs) in docs.iter().zip(doc_segments) {
        control.check()?;
        let mut row = Vec::with_capacity(d.tokens.len());
        if let Some(segs) = maybe_segs {
            for range in segs {
                let mut any = false;
                for t in &d.tokens[range.clone()] {
                    let s = t.as_str();
                    if !retain(s) {
                        continue;
                    }
                    let id = if let Some(&id) = word_ids.get(s) {
                        id
                    } else {
                        let id = words.len();
                        words.push(s);
                        word_ids.insert(s, id);
                        id
                    };
                    row.push(id);
                    any = true;
                }
                if any {
                    total_units += if width.is_some() { 0 } else { 1 };
                }
            }
            if width.is_some() {
                total_units += row.len();
            }
        } else {
            for t in &d.tokens {
                let s = t.as_str();
                if !retain(s) {
                    continue;
                }
                let id = if let Some(&id) = word_ids.get(s) {
                    id
                } else {
                    let id = words.len();
                    words.push(s);
                    word_ids.insert(s, id);
                    id
                };
                row.push(id);
            }
            total_units += if width.is_some() {
                row.len()
            } else {
                usize::from(!row.is_empty())
            };
        }
        doc_token_ids.push(row);
    }

    let v = words.len();
    let tri_len = v.saturating_mul(v.saturating_sub(1)) / 2;
    let use_dense = v > 0
        && tri_len <= 262_144
        && total_tokens.saturating_mul(width.unwrap_or(1)) <= u32::MAX as usize;
    let chunk_size = docs.len().div_ceil(runtime::threads().max(1) * 2).max(16);

    #[derive(Default)]
    struct ChunkResult {
        chunk_idx: usize,
        margins: Vec<usize>,
        pairs: Vec<((usize, usize), Support)>,
    }

    let chunks: Result<Vec<ChunkResult>> = runtime::install(|| {
        (0..docs.len())
            .step_by(chunk_size)
            .enumerate()
            .collect::<Vec<_>>()
            .into_par_iter()
            .map(|(chunk_idx, start)| -> Result<ChunkResult> {
                let end = (start + chunk_size).min(docs.len());
                let mut margins = vec![0usize; v];
                let mut last = vec![0usize; v];
                let mut ids = Vec::new();
                let mut window = Vec::new();
                let mut updates = 0usize;
                let mut local_seq = 0u64;
                let base_seq = (chunk_idx as u64) << 32;

                if use_dense {
                    let mut hits = vec![0u32; tri_len];
                    let mut dcnt = vec![0u32; tri_len];
                    let mut last_doc = vec![0u32; tri_len];
                    let mut touched = Vec::new();
                    let tri_idx = |a: usize, b: usize| -> usize {
                        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                        lo * v - lo * (lo + 1) / 2 + (hi - lo - 1)
                    };
                    for doc in start..end {
                        let d_marker = (doc - start + 1) as u32;
                        let tokens = &docs[doc].tokens;
                        let mut seg_start = 0usize;
                        let mut run_seg = |slice: &[usize]| -> Result<()> {
                            if slice.is_empty() {
                                return Ok(());
                            }
                            if let Some(w) = width {
                                for (i, &id) in slice.iter().enumerate() {
                                    margins[id] += w.min(i + 1 - last[id]);
                                    last[id] = i + 1;
                                }
                                for &id in slice {
                                    last[id] = 0;
                                }
                                textflow_kernels::window_updates(
                                    slice,
                                    w,
                                    &mut window,
                                    |(a, b), h| -> Result<()> {
                                        updates += 1;
                                        if updates.is_multiple_of(16384) {
                                            control.check()?;
                                        }
                                        let idx = tri_idx(a, b);
                                        if hits[idx] == 0 {
                                            touched.push((idx, a, b));
                                        }
                                        hits[idx] += h as u32;
                                        if last_doc[idx] != d_marker {
                                            dcnt[idx] += 1;
                                            last_doc[idx] = d_marker;
                                        }
                                        Ok(())
                                    },
                                )?;
                            } else {
                                ids.clear();
                                ids.extend_from_slice(slice);
                                ids.sort_unstable();
                                ids.dedup();
                                for (i, &a) in ids.iter().enumerate() {
                                    margins[a] += 1;
                                    for &b in &ids[i + 1..] {
                                        updates += 1;
                                        if updates.is_multiple_of(16384) {
                                            control.check()?;
                                        }
                                        let idx = tri_idx(a, b);
                                        if hits[idx] == 0 {
                                            touched.push((idx, a, b));
                                        }
                                        hits[idx] += 1;
                                        if last_doc[idx] != d_marker {
                                            dcnt[idx] += 1;
                                            last_doc[idx] = d_marker;
                                        }
                                    }
                                }
                            }
                            Ok(())
                        };
                        if let Some(segs) = &doc_segments[doc] {
                            for range in segs {
                                let kept = tokens[range.clone()]
                                    .iter()
                                    .filter(|t| retain(t.as_str()))
                                    .count();
                                run_seg(&doc_token_ids[doc][seg_start..seg_start + kept])?;
                                seg_start += kept;
                            }
                        } else {
                            run_seg(&doc_token_ids[doc])?;
                        }
                    }
                    let pairs = touched
                        .into_iter()
                        .enumerate()
                        .map(|(ord, (idx, a, b))| {
                            (
                                (a, b),
                                Support {
                                    hits: hits[idx] as usize,
                                    docs: dcnt[idx] as usize,
                                    last_doc: 0,
                                    first_seq: base_seq | (ord as u64),
                                },
                            )
                        })
                        .collect();
                    return Ok(ChunkResult {
                        chunk_idx,
                        margins,
                        pairs,
                    });
                }

                let mut map = HashMap::<(usize, usize), Support>::new();
                for doc in start..end {
                    let d_marker = doc + 1;
                    let tokens = &docs[doc].tokens;
                    let mut seg_start = 0usize;
                    let mut run_seg = |slice: &[usize]| -> Result<()> {
                        if slice.is_empty() {
                            return Ok(());
                        }
                        if let Some(w) = width {
                            for (i, &id) in slice.iter().enumerate() {
                                margins[id] += w.min(i + 1 - last[id]);
                                last[id] = i + 1;
                            }
                            for &id in slice {
                                last[id] = 0;
                            }
                            textflow_kernels::window_updates(
                                slice,
                                w,
                                &mut window,
                                |key, h| -> Result<()> {
                                    updates += 1;
                                    if updates.is_multiple_of(16384) {
                                        control.check()?;
                                    }
                                    let entry = map.entry(key).or_insert_with(|| {
                                        let seq = base_seq | local_seq;
                                        local_seq += 1;
                                        Support {
                                            first_seq: seq,
                                            ..Default::default()
                                        }
                                    });
                                    entry.hits += h;
                                    if entry.last_doc != d_marker {
                                        entry.docs += 1;
                                        entry.last_doc = d_marker;
                                    }
                                    Ok(())
                                },
                            )?;
                        } else {
                            ids.clear();
                            ids.extend_from_slice(slice);
                            ids.sort_unstable();
                            ids.dedup();
                            for (i, &a) in ids.iter().enumerate() {
                                margins[a] += 1;
                                for &b in &ids[i + 1..] {
                                    updates += 1;
                                    if updates.is_multiple_of(16384) {
                                        control.check()?;
                                    }
                                    let entry = map.entry((a, b)).or_insert_with(|| {
                                        let seq = base_seq | local_seq;
                                        local_seq += 1;
                                        Support {
                                            first_seq: seq,
                                            ..Default::default()
                                        }
                                    });
                                    entry.hits += 1;
                                    if entry.last_doc != d_marker {
                                        entry.docs += 1;
                                        entry.last_doc = d_marker;
                                    }
                                }
                            }
                        }
                        Ok(())
                    };
                    if let Some(segs) = &doc_segments[doc] {
                        for range in segs {
                            let kept = tokens[range.clone()]
                                .iter()
                                .filter(|t| retain(t.as_str()))
                                .count();
                            run_seg(&doc_token_ids[doc][seg_start..seg_start + kept])?;
                            seg_start += kept;
                        }
                    } else {
                        run_seg(&doc_token_ids[doc])?;
                    }
                }
                Ok(ChunkResult {
                    chunk_idx,
                    margins,
                    pairs: map.into_iter().collect(),
                })
            })
            .collect()
    });
    let mut chunks = chunks?;
    chunks.sort_by_key(|c| c.chunk_idx);

    let mut margins = vec![0usize; v];
    let mut pairs = HashMap::<(usize, usize), Support>::new();
    for c in chunks {
        for (dst, src) in margins.iter_mut().zip(c.margins) {
            *dst += src;
        }
        for (key, sup) in c.pairs {
            let entry = pairs.entry(key).or_insert(Support {
                hits: 0,
                docs: 0,
                last_doc: 0,
                first_seq: sup.first_seq,
            });
            entry.hits += sup.hits;
            entry.docs += sup.docs;
            if sup.first_seq < entry.first_seq {
                entry.first_seq = sup.first_seq;
            }
        }
    }
    Ok(Counter {
        word_ids,
        words,
        margins,
        last: Vec::new(),
        pairs,
        units: total_units,
        updates: 0,
        next_seq: 0,
        ids: Vec::new(),
        window: Vec::new(),
    })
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
    let total_tokens = docs.iter().map(|d| d.tokens.len()).sum::<usize>();
    let impossible =
        o.min_cooccurrence > total_tokens || cfg.pair_min_docs > docs.len() || width == Some(1);
    let mut focus_cache = HashMap::<&str, bool>::new();
    if let Some(fv) = &focus {
        for d in docs {
            for t in &d.tokens {
                let s = t.as_str();
                focus_cache.entry(s).or_insert_with(|| fv.retains(s));
            }
        }
    }
    let use_parallel =
        !impossible && docs.len() >= 64 && total_tokens >= 16_384 && runtime::threads() > 1;
    let mut isolated = 0;
    let counter = if use_parallel {
        let doc_segments: Result<Vec<Option<Vec<Range<usize>>>>> = if cfg.requires_sentences() {
            let res: Result<Vec<(Vec<Range<usize>>, usize)>> = runtime::install(|| {
                docs.par_iter()
                    .enumerate()
                    .map(|(i, d)| {
                        sentence_segments(&d.tokens, sources.raw_text(i), &|| control.check())
                    })
                    .collect()
            });
            let pairs = res?;
            let mut segs = Vec::with_capacity(pairs.len());
            for (s, u) in pairs {
                isolated += u;
                segs.push(Some(s));
            }
            Ok(segs)
        } else {
            Ok(vec![None; docs.len()])
        };
        project_parallel(
            docs,
            &doc_segments?,
            &focus_cache,
            width,
            total_tokens,
            control,
        )?
    } else {
        let mut counter = Counter::default();
        for (i, d) in docs.iter().enumerate() {
            control.check()?;
            let mut process = |range: Range<usize>| {
                let words = d.tokens[range].iter().map(String::as_str).filter(|t| {
                    focus
                        .as_ref()
                        .is_none_or(|_| focus_cache.get(*t).copied().unwrap_or(true))
                });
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
        counter
    };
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
    #[test]
    fn parallel_cooccurrence_matches_single_thread_bitwise() -> Result<()> {
        // 80 docs * 220 tokens = 17,600 tokens (>= 16,384 parallel threshold).
        let vocab: Vec<String> = (0..120).map(|i| format!("t{i:03}")).collect();
        let mut docs = Vec::with_capacity(80);
        for d in 0..80 {
            let mut toks = Vec::with_capacity(220);
            let mut raw = String::new();
            for j in 0..220 {
                let w = &vocab[(d * 17 + j * 13 + j * j % 11) % vocab.len()];
                toks.push(w.clone());
                raw.push_str(w);
                raw.push(if j % 15 == 14 { '.' } else { ' ' });
            }
            docs.push(json!({"doc_id": format!("d{d}"), "raw_text": raw, "filtered_tokens": toks}));
        }
        for (unit, cross) in [
            ("window", true),
            ("window", false),
            ("sentence", false),
            ("document", true),
        ] {
            for score_name in ["log_count", "count", "share", "pmi", "npmi", "llr"] {
                let val = json!({
                    "stage": "filtered",
                    "documents": docs,
                    "options": {
                        "cooccurrence": true,
                        "cooccurrence_window": 5,
                        "min_cooccurrence": 2,
                        "tuning": {
                            "cooccurrence_unit": unit,
                            "cross_sentence": cross,
                            "cooccurrence_score": score_name,
                            "pair_min_docs": 2,
                            "pair_limit": 200
                        }
                    }
                });
                let q1: crate::Query = serde_json::from_value(val.clone())?;
                let q6: crate::Query = serde_json::from_value(val)?;
                let r1 = runtime::with_threads(1, || analyze(q1)).map_err(anyhow::Error::msg)??;
                let r6 = runtime::with_threads(6, || analyze(q6)).map_err(anyhow::Error::msg)??;
                let a = &r1.tables.cooccurrence_table;
                let b = &r6.tables.cooccurrence_table;
                assert_eq!(a.len(), b.len(), "{unit}/{cross}/{score_name}");
                for (x, y) in a.iter().zip(b) {
                    assert_eq!(
                        (
                            &x.term_a,
                            &x.term_b,
                            x.cooccurrence_count,
                            x.document_support,
                            x.unit_support_a,
                            x.unit_support_b,
                            x.total_units,
                            x.score.to_bits()
                        ),
                        (
                            &y.term_a,
                            &y.term_b,
                            y.cooccurrence_count,
                            y.document_support,
                            y.unit_support_a,
                            y.unit_support_b,
                            y.total_units,
                            y.score.to_bits()
                        ),
                        "{unit}/{cross}/{score_name}"
                    );
                }
            }
        }
        Ok(())
    }
}
