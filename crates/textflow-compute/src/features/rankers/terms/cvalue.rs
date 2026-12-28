//! C-Value and NC-Value (Frantzi, Ananiadou & Mima, 2000, eqs. 3, 9–10).
use super::{
    AnalysisTuning, Corpus, GAP, MAX_SEEDS, Phrase, Score, WIDTH, boundary, check_candidates,
};
use crate::RunControl;
use anyhow::Result;
use foldhash::HashMap;
use rayon::prelude::*;
use textflow_kernels::runtime;
use textflow_language::semantic::compact_script;

#[derive(Default, Clone, Copy)]
struct Term {
    first: u32,
    frequency: u32,
    documents: u32,
    last_end: u32,
    parents: u32,
    whole_run: bool,
    nested_frequency: u64,
    c: f64,
    context: u64,
}

impl Term {
    fn observe(&mut self, first: u32, ends: &mut &[u32]) {
        self.frequency += 1;
        // Each width is scanned in document order. The start passed by
        // scan() is the position immediately before the first token.
        while let Some(&end) = ends.first() {
            if first < end {
                if self.last_end != end {
                    self.documents += 1;
                    self.last_end = end;
                }
                break;
            }
            *ends = &ends[1..];
        }
    }
}

type Bucket = HashMap<Phrase, Term>;

// The left and right words immediately outside each window are also
// available during counting and both NC passes. GAP is never a word.
fn scan(
    corpus: &Corpus,
    width: usize,
    control: &RunControl,
    mut visit: impl FnMut(u32, &[u32], u32, u32) -> Result<()>,
) -> Result<()> {
    for (i, window) in corpus.ids.windows(width + 2).enumerate() {
        if i.is_multiple_of(1024) {
            control.check()?;
        }
        let words = &window[1..=width];
        if !words.iter().copied().any(boundary) {
            visit(i as u32, words, window[0], window[width + 1])?;
        }
    }
    Ok(())
}

fn compound(word: &str) -> bool {
    word.contains([' ', '-', '/', '_'])
        || word.chars().filter(|&c| compact_script(c)).nth(1).is_some()
}

fn doc_ranges(corpus: &Corpus, width: usize, max_chunks: usize) -> Vec<(usize, usize, usize)> {
    // Returns (start_window, end_window, doc_end_start_idx).
    let total_win = corpus.ids.len().saturating_sub(width + 1);
    if total_win == 0 {
        return Vec::new();
    }
    if corpus.doc_ends.is_empty() {
        let step = total_win.div_ceil(max_chunks);
        return (0..total_win)
            .step_by(step)
            .map(|s| (s, (s + step).min(total_win), 0))
            .collect();
    }
    let docs = corpus.doc_ends.len();
    let step = docs.div_ceil(max_chunks);
    let mut ranges = Vec::with_capacity(max_chunks);
    let mut d = 0usize;
    let mut win_start = 0usize;
    while d < docs {
        let d_end = (d + step).min(docs);
        // Window i covers ids[i..i+width+2]; its first word is ids[i+1].
        // A document ending at doc_end has all its words at index < doc_end,
        // so its last possible window start is `doc_end - 1` (clamped).
        let boundary = corpus.doc_ends[d_end - 1] as usize;
        let win_end = if d_end == docs {
            total_win
        } else {
            boundary.min(total_win)
        };
        if win_end > win_start {
            ranges.push((win_start, win_end, d));
        }
        win_start = win_end;
        d = d_end;
    }
    ranges
}

fn counts(corpus: &Corpus, support: u32, control: &RunControl) -> Result<[Bucket; WIDTH]> {
    let mut buckets: [Bucket; WIDTH] = std::array::from_fn(|_| Bucket::default());
    // Flat dense table for width == 1 eliminates HashMap hashing for single words
    // and cuts two HashMap lookups per token during width == 2 counting.
    let mut word_freq = vec![0u32; corpus.words.len()];
    let mut word_terms = vec![Term::default(); corpus.words.len()];
    {
        let mut ends = corpus.doc_ends.as_slice();
        scan(corpus, 1, control, |first, words, left, right| {
            let wid = words[0] as usize;
            let whole = corpus.whole_run(left, words, right);
            let term = &mut word_terms[wid];
            if term.frequency == 0 {
                term.first = first;
            }
            term.observe(first, &mut ends);
            term.whole_run |= whole;
            word_freq[wid] += 1;
            Ok(())
        })?;
    }
    let mut single_active = 0usize;
    for &freq in &word_freq {
        if freq > 0 {
            single_active += 1;
            check_candidates(single_active)?;
        }
    }
    let mut total = single_active;
    let use_par = corpus.ids.len() >= 32_768 && runtime::threads() > 1;
    let max_chunks = runtime::threads().clamp(1, 8);

    for width in 2..=WIDTH {
        let (shorter, current) = buckets.split_at_mut(width - 1);
        let bucket = &mut current[0];
        let prev_bucket = if width > 2 {
            Some(&shorter[width - 2])
        } else {
            None
        };
        let is_repeated = |words: &[u32]| -> bool {
            if let Some(prev) = prev_bucket {
                prev.get(&Phrase::new(words))
                    .is_some_and(|term| term.frequency >= support)
            } else {
                word_freq[words[0] as usize] >= support
            }
        };
        if use_par {
            let ranges = doc_ranges(corpus, width, max_chunks);
            let partials: Vec<Bucket> = runtime::install(|| {
                ranges
                    .into_par_iter()
                    .map(|(ws, we, doc_start)| -> Result<Bucket> {
                        let mut local = Bucket::default();
                        let mut ends = if corpus.doc_ends.is_empty() {
                            &[][..]
                        } else {
                            &corpus.doc_ends[doc_start..]
                        };
                        let slice_end = (we + width + 1).min(corpus.ids.len());
                        for (rel, window) in
                            corpus.ids[ws..slice_end].windows(width + 2).enumerate()
                        {
                            if rel.is_multiple_of(1024) {
                                control.check()?;
                            }
                            let words = &window[1..=width];
                            if words.iter().copied().any(boundary) {
                                continue;
                            }
                            let first = (ws + rel) as u32;
                            let whole = corpus.whole_run(window[0], words, window[width + 1]);
                            if !whole
                                && !(is_repeated(&words[..width - 1]) && is_repeated(&words[1..]))
                            {
                                continue;
                            }
                            let term = local.entry(Phrase::new(words)).or_insert_with(|| Term {
                                first,
                                ..Term::default()
                            });
                            term.observe(first, &mut ends);
                            term.whole_run |= whole;
                        }
                        Ok(local)
                    })
                    .collect::<Result<_>>()
            })?;
            for part in partials {
                for (phrase, pt) in part {
                    let dst = bucket.entry(phrase).or_insert_with(|| Term {
                        first: pt.first,
                        ..Term::default()
                    });
                    if pt.first < dst.first {
                        dst.first = pt.first;
                    }
                    dst.frequency += pt.frequency;
                    dst.documents += pt.documents;
                    dst.whole_run |= pt.whole_run;
                }
            }
            check_candidates(total + bucket.len())?;
        } else {
            let mut ends = corpus.doc_ends.as_slice();
            scan(corpus, width, control, |first, words, left, right| {
                let whole = corpus.whole_run(left, words, right);
                if !whole && !(is_repeated(&words[..width - 1]) && is_repeated(&words[1..])) {
                    return Ok(());
                }
                let term = bucket.entry(Phrase::new(words)).or_insert_with(|| Term {
                    first,
                    ..Term::default()
                });
                term.observe(first, &mut ends);
                term.whole_run |= whole;
                check_candidates(total + bucket.len())
            })?;
        }
        bucket.retain(|_, term| term.whole_run || term.frequency >= support);
        if bucket.capacity() > 4096.max(4 * bucket.len()) {
            bucket.shrink_to_fit();
        }
        total += bucket.len();
    }
    // Materialize eligible compound single words into buckets[0].
    for (wid, term) in word_terms.into_iter().enumerate() {
        if term.frequency > 0 && compound(&corpus.words[wid]) {
            buckets[0].insert(Phrase::new(&[wid as u32]), term);
        }
    }
    // Don't promote unsegmented repetitions such as "solar energy solar
    // energy" over the underlying term. Wait until all extensions are counted.
    for bucket in &mut buckets[2..] {
        bucket.retain(|phrase, term| {
            term.whole_run
                || phrase
                    .words()
                    .iter()
                    .enumerate()
                    .all(|(i, id)| !phrase.0[..i].contains(id))
        });
    }
    if support <= 2 && buckets.iter().all(Bucket::is_empty) {
        // A short, already filtered document can contain only one long run
        // with no repeated phrases and no natural boundaries.
        let bucket = &mut buckets[1];
        let mut ends = corpus.doc_ends.as_slice();
        scan(corpus, 2, control, |first, words, _, _| {
            bucket
                .entry(Phrase::new(words))
                .or_insert_with(|| Term {
                    first,
                    ..Term::default()
                })
                .observe(first, &mut ends);
            check_candidates(bucket.len())
        })?;
    }
    Ok(buckets)
}

fn c_values(buckets: &mut [Bucket], control: &RunControl) -> Result<()> {
    // Count each longer term once, even if it contains the same shorter
    // term in more than one position. All accumulators are integers.
    for index in (0..buckets.len()).rev() {
        let (shorter, current) = buckets.split_at_mut(index);
        let length_factor = ((index + 1).max(2) as f64).log2();
        for (i, (phrase, term)) in current[0].iter_mut().enumerate() {
            if i.is_multiple_of(1024) {
                control.check()?;
            }
            let discount = term.nested_frequency as f64 / f64::from(term.parents.max(1));
            term.c = (f64::from(term.frequency) - discount) * length_factor;
            if term.c <= 0. {
                continue;
            }
            let words = phrase.words();
            for (k, subterms) in shorter.iter_mut().enumerate() {
                for (position, sub) in words.windows(k + 1).enumerate() {
                    if words
                        .windows(k + 1)
                        .take(position)
                        .any(|earlier| earlier == sub)
                    {
                        continue;
                    }
                    if let Some(child) = subterms.get_mut(&Phrase::new(sub)) {
                        child.nested_frequency += u64::from(term.frequency);
                        child.parents += 1;
                    }
                }
            }
        }
    }
    Ok(())
}

fn context(
    corpus: &Corpus,
    buckets: &mut [Bucket],
    scores: &mut [Score],
    context_weight: f64,
    control: &RunControl,
) -> Result<()> {
    // A bit per seed counts distinct terms for w even when a term occurs
    // next to w thousands of times. The second pass uses occurrence counts.
    const { assert!(MAX_SEEDS <= u128::BITS as usize) };
    let n = scores.len().min(MAX_SEEDS);
    if n == 0 {
        return Ok(());
    }
    if scores.len() > n {
        scores.select_nth_unstable_by(n, Score::compare);
    }
    let masks_len = corpus.words.len();
    let mut masks = vec![0u128; masks_len];
    let neighbor = |id: u32| if boundary(id) { GAP } else { id } as usize;
    let use_par = corpus.ids.len() >= 32_768 && runtime::threads() > 1;
    let max_chunks = runtime::threads().clamp(1, 8);
    for width in 1..=WIDTH {
        let seeds: HashMap<Phrase, u128> = scores[..n]
            .iter()
            .enumerate()
            .filter(|(_, item)| item.phrase.words().len() == width)
            .map(|(i, item)| (item.phrase, 1u128 << i))
            .collect();
        if !seeds.is_empty() {
            if use_par {
                let total_win = corpus.ids.len().saturating_sub(width + 1);
                let step = total_win.div_ceil(max_chunks).max(1);
                let hits: Vec<Vec<(usize, u128)>> = runtime::install(|| {
                    (0..total_win)
                        .into_par_iter()
                        .step_by(step)
                        .map(|ws| -> Result<Vec<(usize, u128)>> {
                            let we = (ws + step).min(total_win);
                            let slice_end = (we + width + 1).min(corpus.ids.len());
                            let mut local = Vec::new();
                            for (rel, window) in
                                corpus.ids[ws..slice_end].windows(width + 2).enumerate()
                            {
                                if rel.is_multiple_of(1024) {
                                    control.check()?;
                                }
                                let words = &window[1..=width];
                                if words.iter().copied().any(boundary) {
                                    continue;
                                }
                                if let Some(&mask) = seeds.get(&Phrase::new(words)) {
                                    local.push((neighbor(window[0]), mask));
                                    local.push((neighbor(window[width + 1]), mask));
                                }
                            }
                            Ok(local)
                        })
                        .collect::<Result<_>>()
                })?;
                for list in hits {
                    for (idx, mask) in list {
                        masks[idx] |= mask;
                    }
                }
            } else {
                scan(corpus, width, control, |_, words, left, right| {
                    if let Some(&mask) = seeds.get(&Phrase::new(words)) {
                        masks[neighbor(left)] |= mask;
                        masks[neighbor(right)] |= mask;
                    }
                    Ok(())
                })?;
            }
        }
    }
    masks[GAP as usize] = 0;
    // Compact 1-byte popcount table (16x smaller cache footprint than u128 masks).
    let mask_counts: Vec<u8> = masks.iter().map(|m| m.count_ones() as u8).collect();
    for (index, bucket) in buckets.iter_mut().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let width = index + 1;
        if use_par {
            let total_win = corpus.ids.len().saturating_sub(width + 1);
            let step = total_win.div_ceil(max_chunks).max(1);
            let b_ref: &Bucket = bucket;
            let partials: Vec<HashMap<Phrase, u64>> = runtime::install(|| {
                (0..total_win)
                    .into_par_iter()
                    .step_by(step)
                    .map(|ws| -> Result<HashMap<Phrase, u64>> {
                        let we = (ws + step).min(total_win);
                        let slice_end = (we + width + 1).min(corpus.ids.len());
                        let mut local: HashMap<Phrase, u64> = HashMap::default();
                        for (rel, window) in
                            corpus.ids[ws..slice_end].windows(width + 2).enumerate()
                        {
                            if rel.is_multiple_of(1024) {
                                control.check()?;
                            }
                            let words = &window[1..=width];
                            if words.iter().copied().any(boundary) {
                                continue;
                            }
                            let w = u64::from(mask_counts[neighbor(window[0])])
                                + u64::from(mask_counts[neighbor(window[width + 1])]);
                            if w == 0 {
                                continue;
                            }
                            let key = Phrase::new(words);
                            if b_ref.contains_key(&key) {
                                *local.entry(key).or_default() += w;
                            }
                        }
                        Ok(local)
                    })
                    .collect::<Result<_>>()
            })?;
            for part in partials {
                for (key, w) in part {
                    if let Some(term) = bucket.get_mut(&key) {
                        term.context += w;
                    }
                }
            }
        } else {
            scan(corpus, width, control, |_, words, left, right| {
                let w = u64::from(mask_counts[neighbor(left)])
                    + u64::from(mask_counts[neighbor(right)]);
                if w == 0 {
                    return Ok(());
                }
                if let Some(term) = bucket.get_mut(&Phrase::new(words)) {
                    term.context += w;
                }
                Ok(())
            })?;
        }
    }
    for (i, item) in scores.iter_mut().enumerate() {
        if i.is_multiple_of(1024) {
            control.check()?;
        }
        let term = &buckets[item.phrase.words().len() - 1][&item.phrase];
        item.score =
            (1. - context_weight) * term.c + context_weight * (term.context as f64 / n as f64);
    }
    Ok(())
}

pub(super) fn score(
    corpus: &Corpus,
    nc: bool,
    cfg: &AnalysisTuning,
    min_docs: usize,
    control: &RunControl,
) -> Result<Vec<Score>> {
    let mut buckets = counts(corpus, cfg.term_support, control)?;
    c_values(&mut buckets, control)?;
    let mut scores = Vec::new();
    for bucket in &buckets {
        for (i, (&phrase, term)) in bucket.iter().enumerate() {
            if i.is_multiple_of(1024) {
                control.check()?;
            }
            if term.c > 0. {
                scores.push(Score {
                    phrase,
                    first: term.first,
                    frequency: term.frequency,
                    score: term.c,
                });
            }
        }
    }
    if nc && cfg.nc_context_weight > 0. {
        context(
            corpus,
            &mut buckets,
            &mut scores,
            cfg.nc_context_weight,
            control,
        )?;
    }
    if min_docs > 1 {
        scores.retain(|item| {
            let term = &buckets[item.phrase.words().len() - 1][&item.phrase];
            term.documents as usize >= min_docs
        });
    }
    Ok(scores)
}
