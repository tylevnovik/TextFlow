//! Exact upper-triangle top-k on nonnegative CSR feature matrices.
//! Repeatable ordering and threshold before rounding match the original table.
use crate::runtime;
use rayon::prelude::*;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};

pub type Pair = (usize, usize, f64);

/// Set metrics use the positive support of each row, after feature selection.
/// Two empty rows provide no evidence of similarity and score zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Metric {
    Cosine,
    Jaccard,
    Dice,
}

#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub metric: Metric,
    pub minimum: f64,
    pub limit: usize,
}

/// The heap's root is the worst retained result. Lexical ranks separate sorting
/// of document identifiers from their order in the original corpus.
#[derive(Clone, Copy, Debug, PartialOrd, Ord, Eq, PartialEq)]
struct Candidate(Reverse<u64>, usize, usize);

fn millionths(score: f64) -> u64 {
    let scaled = score * 1_000_000.0;
    // A product rounded to exactly x.5 may lie on either side of the
    // midpoint before scaling. Decimal formatting round-trips the exact f64.
    if scaled.fract() == 0.5 {
        let rounded = format!("{score:.6}")
            .parse::<f64>()
            .expect("finite decimal");
        (rounded * 1_000_000.0).round() as u64
    } else {
        scaled.round_ties_even() as u64
    }
}

/// A row corresponds to doc_ids[i]. Entries within a row are consumed in
/// storage order, preserving the accumulation order of CSR multiplication.
pub fn top_pairs(
    doc_ids: &[String],
    offsets: &[usize],
    terms: &[usize],
    weights: &[f64],
    minimum: f64,
    limit: usize,
) -> Result<Vec<Pair>, &'static str> {
    top_pairs_until(doc_ids, offsets, terms, weights, minimum, limit, || false)
}

/// As top_pairs, with a sticky cooperative stop flag checked between rows.
/// An interrupted search never returns a partial ranking.
pub fn top_pairs_until(
    doc_ids: &[String],
    offsets: &[usize],
    terms: &[usize],
    weights: &[f64],
    minimum: f64,
    limit: usize,
    stop: impl Fn() -> bool + Sync,
) -> Result<Vec<Pair>, &'static str> {
    top_pairs_by(
        doc_ids,
        offsets,
        terms,
        weights,
        Search {
            metric: Metric::Cosine,
            minimum,
            limit,
        },
        stop,
    )
}

/// All metrics share the compact posting lists, worker budget, stop checks
/// and global heap. Apply the metric *before* thresholding or truncating.
pub fn top_pairs_by(
    doc_ids: &[String],
    offsets: &[usize],
    terms: &[usize],
    weights: &[f64],
    search: Search,
    stop: impl Fn() -> bool + Sync,
) -> Result<Vec<Pair>, &'static str> {
    let Search {
        metric,
        minimum,
        limit,
    } = search;
    let size = doc_ids.len();
    if offsets.len() != size + 1
        || offsets[0] != 0
        || offsets[size] != terms.len()
        || terms.len() != weights.len()
        || !offsets.is_sorted()
    {
        return Err("invalid CSR dimensions");
    }
    if !minimum.is_finite()
        || limit == 0
        || weights
            .iter()
            .any(|w| !w.is_finite() || *w < 0. || *w > 1.000_001)
    {
        return Err("expected finite nonnegative normalized features and a positive limit");
    }
    let mut order = (0..size).collect::<Vec<_>>();
    if size >= 16_384 && runtime::threads() > 1 {
        runtime::install(|| order.par_sort_unstable_by_key(|&i| &doc_ids[i]));
    } else {
        order.sort_unstable_by_key(|&i| &doc_ids[i]);
    }
    if order.windows(2).any(|w| doc_ids[w[0]] == doc_ids[w[1]]) {
        return Err("document ids must be unique");
    }
    let mut rank = vec![0; size];
    for (pos, i) in order.iter().enumerate() {
        rank[*i] = pos;
    }
    let postings = PostingIndex::build(offsets, terms, weights, metric)?;
    let possible = size.saturating_mul(size.saturating_sub(1)) / 2;
    let work = if minimum <= 0. {
        possible
    } else {
        postings.products
    };
    // Bounded worker memory even for requests retaining the entire triangle.
    let bytes = size
        .saturating_mul(if metric == Metric::Cosine { 16 } else { 12 })
        .saturating_add(limit.min(possible).saturating_mul(24))
        .max(1);
    let workers = if size >= 512 && work >= 131_072 {
        runtime::threads()
            .min((64 * 1024 * 1024 / bytes).max(1))
            .min(work / 65536)
    } else {
        1
    };
    let calculate = |part: usize| {
        let mut best: BinaryHeap<Candidate> = BinaryHeap::new();
        let mut scores = if metric == Metric::Cosine {
            vec![0f64; size]
        } else {
            Vec::new()
        };
        let mut counts = if metric == Metric::Cosine {
            Vec::new()
        } else {
            vec![0u32; size]
        };
        let mut touched = Vec::new();
        // Stripes balance the upper triangle without changing the order of
        // floating-point products inside any dot product.
        for left in (part..size).step_by(workers) {
            if stop() {
                break;
            }
            let start = offsets[left];
            let end_off = offsets[left + 1];
            let mut offer = |right: usize, accumulated: f64| {
                let score = if metric == Metric::Cosine && minimum == 1. {
                    let a = start..end_off;
                    let b = offsets[right]..offsets[right + 1];
                    let error = (8. + 2. * a.len().min(b.len()) as f64) * f64::EPSILON;
                    if (accumulated - 1.).abs() > error || !same_direction(terms, weights, a, b) {
                        return;
                    }
                    1.
                } else if metric == Metric::Cosine || accumulated == 0. {
                    accumulated
                } else {
                    let total = (postings.lengths[left] + postings.lengths[right]) as f64;
                    if metric == Metric::Jaccard {
                        accumulated / (total - accumulated)
                    } else {
                        2. * accumulated / total
                    }
                };
                if score >= minimum {
                    if best.len() == limit
                        && let Some(worst) = best.peek()
                        && score * 1_000_000.0 < (worst.0.0 as f64) - 1.0
                    {
                        return;
                    }
                    let item = Candidate(Reverse(millionths(score)), rank[left], rank[right]);
                    retain(&mut best, item, limit);
                }
            };
            if metric == Metric::Cosine {
                if size > 8192 && minimum > 0. {
                    for tile_start in (left + 1..size).step_by(4096) {
                        let tile_end = (tile_start + 4096).min(size);
                        for (index, &weight) in weights[start..end_off].iter().enumerate() {
                            if weight == 0. {
                                continue;
                            }
                            let (pdocs, pweights) = postings.after_cos(start + index);
                            let lo = pdocs.partition_point(|&d| (d as usize) < tile_start);
                            let hi = pdocs[lo..].partition_point(|&d| (d as usize) < tile_end) + lo;
                            for (&right_u, &other) in pdocs[lo..hi].iter().zip(&pweights[lo..hi]) {
                                let right = right_u as usize;
                                let v = weight * other;
                                if v == 0. {
                                    continue;
                                }
                                if scores[right] == 0. {
                                    touched.push(right);
                                }
                                scores[right] += v;
                            }
                        }
                        for &right in &touched {
                            offer(right, scores[right]);
                        }
                        if touched.len() > (tile_end - tile_start) / 4 {
                            scores[tile_start..tile_end].fill(0.);
                            touched.clear();
                        } else {
                            for right in touched.drain(..) {
                                scores[right] = 0.;
                            }
                        }
                    }
                    continue;
                }
                for (index, &weight) in weights[start..end_off].iter().enumerate() {
                    if weight == 0. {
                        continue;
                    }
                    let (pdocs, pweights) = postings.after_cos(start + index);
                    for (&right_u, &other) in pdocs.iter().zip(pweights) {
                        let right = right_u as usize;
                        let v = weight * other;
                        if v == 0. {
                            continue;
                        }
                        if scores[right] == 0. {
                            touched.push(right);
                        }
                        scores[right] += v;
                    }
                }
                if minimum <= 0. {
                    for (right, &score) in scores.iter().enumerate().skip(left + 1) {
                        offer(right, score);
                    }
                } else {
                    for &right in &touched {
                        offer(right, scores[right]);
                    }
                }
                if touched.len() > (size - left) / 4 {
                    scores[left + 1..].fill(0.);
                    touched.clear();
                } else {
                    for right in touched.drain(..) {
                        scores[right] = 0.;
                    }
                }
            } else {
                for (index, &weight) in weights[start..end_off].iter().enumerate() {
                    if weight == 0. {
                        continue;
                    }
                    for &right_u in postings.after_set(start + index) {
                        let right = right_u as usize;
                        if counts[right] == 0 {
                            touched.push(right);
                        }
                        counts[right] += 1;
                    }
                }
                if minimum <= 0. {
                    for (right, &c) in counts.iter().enumerate().skip(left + 1) {
                        offer(right, c as f64);
                    }
                } else {
                    for &right in &touched {
                        offer(right, counts[right] as f64);
                    }
                }
                if touched.len() > (size - left) / 4 {
                    counts[left + 1..].fill(0);
                    touched.clear();
                } else {
                    for right in touched.drain(..) {
                        counts[right] = 0;
                    }
                }
            }
        }
        best
    };
    let best = if workers == 1 {
        calculate(0)
    } else {
        runtime::install(|| {
            (0..workers)
                .into_par_iter()
                .map(calculate)
                .reduce(BinaryHeap::new, |mut a, mut b| {
                    if b.len() > a.len() {
                        std::mem::swap(&mut a, &mut b);
                    }
                    for item in b {
                        retain(&mut a, item, limit);
                    }
                    a
                })
        })
    };
    if stop() {
        return Err("similarity search stopped");
    }
    Ok(best
        .into_sorted_vec()
        .into_iter()
        .map(|Candidate(Reverse(score), left, right)| {
            (order[left], order[right], score as f64 / 1_000_000.0)
        })
        .collect())
}

/// Check support and ratios, ignoring masked features and the small rounding
/// error of separate L2 normalizations. Compute emits ordered columns, but the
/// public CSR API also accepts unsorted rows.
fn same_direction(
    terms: &[usize],
    weights: &[f64],
    a: std::ops::Range<usize>,
    b: std::ops::Range<usize>,
) -> bool {
    let entries = |range: std::ops::Range<usize>| {
        range
            .filter(|&i| weights[i] > 0.)
            .map(|i| (terms[i], weights[i]))
    };
    let mut first = None;
    let mut matches = |(i, x): (usize, f64), (j, y): (usize, f64)| {
        let (u, v) = *first.get_or_insert((x, y));
        let (p, q) = (x * v, y * u);
        i == j && (p - q).abs() <= 8. * f64::EPSILON * p.max(q)
    };
    if terms[a.clone()].is_sorted() && terms[b.clone()].is_sorted() {
        let mut right = entries(b);
        return entries(a).all(|left| right.next().is_some_and(|r| matches(left, r)))
            && right.next().is_none();
    }
    let sorted = |range| {
        let mut row: Vec<_> = entries(range).collect();
        row.sort_unstable_by_key(|&(i, _)| i);
        row
    };
    let (left, right) = (sorted(a), sorted(b));
    left.len() == right.len() && left.into_iter().zip(right).all(|(l, r)| matches(l, r))
}

#[inline]
fn retain(best: &mut BinaryHeap<Candidate>, item: Candidate, limit: usize) {
    if best.len() < limit {
        best.push(item);
    } else if let Some(mut last) = best.peek_mut()
        && item < *last
    {
        *last = item;
    }
}

/// SoA posting lists: separate contiguous `u32` doc IDs and optional `f64`
/// weights (empty for Jaccard/Dice). `tails` stores `pos + 1`, and `col_of`
/// is avoided by looking up the column end via `starts` in a compact `ends`.
struct PostingIndex {
    posting_docs: Vec<u32>,
    posting_weights: Vec<f64>,
    tails: Vec<u32>,
    tail_ends: Vec<u32>,
    products: usize,
    lengths: Vec<usize>,
}
impl PostingIndex {
    fn build(
        offsets: &[usize],
        terms: &[usize],
        weights: &[f64],
        metric: Metric,
    ) -> Result<Self, &'static str> {
        let size = offsets.len() - 1;
        if size > u32::MAX as usize || terms.len() > u32::MAX as usize {
            return Err("similarity index exceeds u32 capacity");
        }
        let compact;
        let columns =
            if terms.iter().copied().max().unwrap_or(0) > terms.len().saturating_mul(2).max(4096) {
                let mut lookup = HashMap::new();
                compact = terms
                    .iter()
                    .map(|&id| {
                        let next = lookup.len();
                        *lookup.entry(id).or_insert(next)
                    })
                    .collect::<Vec<_>>();
                &compact[..]
            } else {
                terms
            };
        let n = columns.iter().copied().max().map_or(0, |m| m + 1);
        let mut starts = vec![0usize; n + 1];
        for (&column, &w) in columns.iter().zip(weights) {
            if w != 0. {
                starts[column + 1] += 1;
            }
        }
        let mut products = 0usize;
        for i in 0..n {
            let freq = starts[i + 1];
            products = products.saturating_add(freq.saturating_mul(freq.saturating_sub(1)) / 2);
            starts[i + 1] += starts[i];
        }
        let nnz = starts[n];
        let mut posting_docs = vec![0u32; nnz];
        let mut posting_weights = if metric == Metric::Cosine {
            vec![0f64; nnz]
        } else {
            Vec::new()
        };
        let mut write = starts[..n].to_vec();
        let mut tails = vec![0u32; terms.len()];
        let mut tail_ends = vec![0u32; terms.len()];
        let mut lengths = if metric == Metric::Cosine {
            Vec::new()
        } else {
            Vec::with_capacity(size)
        };
        for (left, bounds) in offsets.windows(2).enumerate() {
            let left_u = left as u32;
            let mut count = 0;
            for offset in bounds[0]..bounds[1] {
                if weights[offset] == 0. {
                    continue;
                }
                let column = columns[offset];
                let pos = write[column];
                if pos > starts[column] && posting_docs[pos - 1] == left_u {
                    return Err("duplicate term in row");
                }
                posting_docs[pos] = left_u;
                if metric == Metric::Cosine {
                    posting_weights[pos] = weights[offset];
                }
                count += 1;
                write[column] += 1;
                tails[offset] = (pos + 1) as u32;
                tail_ends[offset] = starts[column + 1] as u32;
            }
            if metric != Metric::Cosine {
                lengths.push(count);
            }
        }
        Ok(Self {
            posting_docs,
            posting_weights,
            tails,
            tail_ends,
            products,
            lengths,
        })
    }
    #[inline]
    fn after_cos(&self, offset: usize) -> (&[u32], &[f64]) {
        let begin = self.tails[offset] as usize;
        let end = self.tail_ends[offset] as usize;
        (
            &self.posting_docs[begin..end],
            &self.posting_weights[begin..end],
        )
    }
    #[inline]
    fn after_set(&self, offset: usize) -> &[u32] {
        let begin = self.tails[offset] as usize;
        let end = self.tail_ends[offset] as usize;
        &self.posting_docs[begin..end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_normalized_vectors_match_at_one_even_with_masks_and_unsorted_terms() {
        let ids = ["a", "b", "c"].map(String::from);
        let x = 1.0 / 2f64.sqrt();
        let pairs = top_pairs(
            &ids,
            &[0, 2, 5, 8],
            &[0, 1, 1, 2, 0, 0, 1, 2],
            &[x, x, x, 0., x, x, x, 1e-12],
            1.,
            10,
        )
        .unwrap();
        assert_eq!(pairs, [(0, 1, 1.)]);
    }
    #[test]
    fn sets_ignore_weights_and_masked_terms_and_threshold_the_actual_metric() {
        let ids = ["a", "b", "c", "d"].map(String::from);
        let calc = |metric, minimum| {
            top_pairs_by(
                &ids,
                &[0, 3, 5, 5, 6],
                &[0, 1, 8, 1, 2, 1],
                &[0.8, 0.6, 0., 0.1, 0.9, 0.],
                Search {
                    metric,
                    minimum,
                    limit: 10,
                },
                || false,
            )
            .unwrap()
        };
        assert_eq!(calc(Metric::Jaccard, 0.3), [(0, 1, 0.333333)]);
        assert!(calc(Metric::Jaccard, 0.33333334).is_empty());
        assert_eq!(calc(Metric::Dice, 0.5), [(0, 1, 0.5)]);
        let pairs = calc(Metric::Dice, 0.);
        assert_eq!(pairs.len(), 6);
        assert_eq!(pairs.last(), Some(&(2, 3, 0.)));
    }
    #[test]
    fn limits_are_global_zeros_and_ties_use_doc_ids() {
        let ids = ["z", "b", "a", "c"].map(String::from);
        let calc = |min, cap| {
            top_pairs(
                &ids,
                &[0, 1, 2, 3, 3],
                &[1, 1, 1],
                &[0.5, 0.5, 0.5],
                min,
                cap,
            )
            .unwrap()
        };
        assert_eq!(calc(0.25, 2), [(1, 2, 0.25), (0, 2, 0.25)]);
        assert_eq!(
            calc(0., 4),
            [(1, 2, 0.25), (0, 2, 0.25), (0, 1, 0.25), (2, 3, 0.)]
        );
        assert!(calc(0.2500001, 5).is_empty());
    }
    #[test]
    fn threshold_precedes_rounding_and_invalid_shapes_do_not_panic() {
        let ids = ["b", "a"].map(String::from);
        let calc = |offsets: &[usize], w: &[f64], min| top_pairs(&ids, offsets, &[4, 4], w, min, 1);
        assert!(calc(&[0, 1, 2], &[1., 0.1999999], 0.2).unwrap().is_empty());
        assert_eq!(
            calc(&[0, 1, 2], &[1., 0.1999999], 0.19).unwrap(),
            [(0, 1, 0.2)]
        );
        assert!(calc(&[0, 3, 2], &[1., 1.], 0.1).is_err());
        assert!(calc(&[0, 2, 2], &[1., 1.], 0.1).is_err());
        assert!(calc(&[0, 1, 2], &[f64::NAN, 1.], 0.1).is_err());
        assert_eq!(millionths(0.0078125), 7812);
        assert_eq!(millionths(0.0000025), 3);
        assert_eq!(millionths(0.0000005), 0);
    }
    #[test]
    fn parallel_top_k_and_unbounded_ids() {
        let n = 1240;
        let ids = (0..n).map(|i| format!("d{:04}", n - i)).collect::<Vec<_>>();
        let offsets = (0..=n).collect::<Vec<_>>();
        let mut terms = vec![usize::MAX; n];
        let weights = vec![0.25; n];
        let top = top_pairs(&ids, &offsets, &terms, &weights, 0.01, 3).unwrap();
        assert_eq!(
            top,
            [
                (n - 2, n - 1, 0.0625),
                (n - 3, n - 1, 0.0625),
                (n - 3, n - 2, 0.0625)
            ]
        );
        terms[0] = 4;
        assert!(
            top_pairs(&ids, &offsets, &terms, &weights, 0.07, 3)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn parallel_set_search_merges_ties_and_discards_cancelled_results() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // All rows share one sparse column, enough work to enable stripes.
        // Only rows with the same second column have identical support.
        let n = 640;
        let ids = (0..n).map(|i| format!("d{:04}", n - i)).collect::<Vec<_>>();
        let offsets = (0..=n).map(|i| 2 * i).collect::<Vec<_>>();
        let terms = (0..n).flat_map(|i| [usize::MAX, i % 4]).collect::<Vec<_>>();
        let weights = vec![0.25; 2 * n];
        for metric in [Metric::Jaccard, Metric::Dice] {
            let search = Search {
                metric,
                minimum: 0.01,
                limit: 3,
            };
            let pairs = top_pairs_by(&ids, &offsets, &terms, &weights, search, || false).unwrap();
            assert_eq!(
                pairs,
                [(n - 5, n - 1, 1.), (n - 6, n - 2, 1.), (n - 7, n - 3, 1.),]
            );
            let polls = AtomicUsize::new(0);
            let stopped = top_pairs_by(&ids, &offsets, &terms, &weights, search, || {
                polls.fetch_add(1, Ordering::Relaxed) >= 9
            });
            assert_eq!(stopped, Err("similarity search stopped"));
            assert!(polls.load(Ordering::Relaxed) < n);
        }
    }
    #[test]
    fn unsorted_sparse_columns_match_dense_oracle() {
        let names = (0..90)
            .map(|i| format!("d{}", (i * 53) % 90))
            .collect::<Vec<_>>();
        let mut offsets = vec![0];
        let mut terms = Vec::new();
        let mut weights = Vec::new();
        let mut dense = Vec::new();
        for i in 0..names.len() {
            let mut row = [0.; 20];
            for t in (0..20).rev() {
                let value = if (i * 31 + t * 97) % 17 < 3 {
                    0.125
                } else {
                    0.
                };
                row[t] = value;
                if value > 0. {
                    terms.push(t);
                    weights.push(value);
                }
            }
            dense.push(row);
            offsets.push(terms.len());
        }
        for minimum in [0., 0.001, 0.03] {
            let mut oracle = Vec::new();
            for i in 0..names.len() {
                for j in (i + 1)..names.len() {
                    let s = (0..20).map(|t| dense[i][t] * dense[j][t]).sum::<f64>();
                    if s >= minimum {
                        oracle.push((i, j, s));
                    }
                }
            }
            oracle.sort_by_key(|&(i, j, s)| (Reverse(millionths(s)), &names[i], &names[j]));
            oracle.truncate(138);
            assert_eq!(
                top_pairs(&names, &offsets, &terms, &weights, minimum, 138).unwrap(),
                oracle
            );
        }
    }
}
