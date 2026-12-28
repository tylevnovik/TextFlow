//! C-Value and NC-Value (Frantzi, Ananiadou & Mima, 2000, eqs. 3, 9–10).
use super::{
    AnalysisTuning, Corpus, GAP, MAX_SEEDS, Phrase, Score, WIDTH, boundary, check_candidates,
};
use crate::RunControl;
use anyhow::Result;
use foldhash::HashMap;
use textflow_language::semantic::compact_script;

#[derive(Default)]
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

fn counts(corpus: &Corpus, support: u32, control: &RunControl) -> Result<[Bucket; WIDTH]> {
    let mut buckets: [Bucket; WIDTH] = std::array::from_fn(|_| Bucket::default());
    let mut total = 0;
    for width in 1..=WIDTH {
        let mut ends = corpus.doc_ends.as_slice();
        let (shorter, current) = buckets.split_at_mut(width - 1);
        let bucket = &mut current[0];
        let repeated = |words: &[u32]| {
            shorter[width - 2]
                .get(&Phrase::new(words))
                .is_some_and(|term| term.frequency >= support)
        };
        scan(corpus, width, control, |first, words, left, right| {
            // Every repeated n-gram has a repeated prefix and suffix.
            // Avoid retaining millions of one-off windows in long runs.
            let whole = corpus.whole_run(left, words, right);
            if width > 1 && !whole && !(repeated(&words[..width - 1]) && repeated(&words[1..])) {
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
        if width > 1 {
            bucket.retain(|_, term| term.whole_run || term.frequency >= support);
            if bucket.capacity() > 4096.max(4 * bucket.len()) {
                bucket.shrink_to_fit();
            }
        }
        total += bucket.len();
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
    // A dictionary compound, e.g. "稀土", may occupy one token. Ordinary
    // single English words only supply support for extending bigrams.
    buckets[0].retain(|key, _| compound(&corpus.words[key.0[0] as usize]));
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
    let mut masks = vec![0u128; corpus.words.len()];
    let neighbor = |id: u32| if boundary(id) { GAP } else { id } as usize;
    for width in 1..=WIDTH {
        let seeds: HashMap<Phrase, u128> = scores[..n]
            .iter()
            .enumerate()
            .filter(|(_, item)| item.phrase.words().len() == width)
            .map(|(i, item)| (item.phrase, 1u128 << i))
            .collect();
        if !seeds.is_empty() {
            scan(corpus, width, control, |_, words, left, right| {
                if let Some(&mask) = seeds.get(&Phrase::new(words)) {
                    masks[neighbor(left)] |= mask;
                    masks[neighbor(right)] |= mask;
                }
                Ok(())
            })?;
        }
    }
    masks[GAP as usize] = 0;
    for (index, bucket) in buckets.iter_mut().enumerate() {
        if !bucket.is_empty() {
            scan(corpus, index + 1, control, |_, words, left, right| {
                if let Some(term) = bucket.get_mut(&Phrase::new(words)) {
                    term.context += u64::from(
                        masks[neighbor(left)].count_ones() + masks[neighbor(right)].count_ones(),
                    );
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
