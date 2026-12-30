//! Co-occurrence windows retain within-document boundaries and encounter
//! order across shards. Use a bounded triangular table only when it is cheap
//! relative to the number of updates. A sparse vocabulary never allocates V².
use super::runtime;
use foldhash::fast::RandomState;
use indexmap::IndexMap;
use rayon::prelude::*;
use std::cmp::Reverse;

type Key = (usize, usize);
type Sparse = IndexMap<Key, usize, RandomState>;
const DENSE_BUDGET: usize = 2_097_152;
const PARTITION_BUDGET: usize = 6_291_456;

// A document with m tokens has at most sum(min(i, width - 1), i=0..m)
// new pair updates. Singleton documents cannot contribute even with a
// wide window. Avoid sizing hash tables as though all rows were one text.
fn updates(mut begin: usize, ends: &[usize], width: usize) -> usize {
    let mut total = 0usize;
    for &end in ends {
        let len = end - begin;
        begin = end;
        let k = (width - 1).min(len.saturating_sub(1));
        let Some(product) = len.checked_mul(k) else {
            return usize::MAX;
        };
        total = total.saturating_add(product - k * (k + 1) / 2);
    }
    total
}

/// Sweep one segment. A weighted update may represent several consecutive
/// starts containing the same unordered pair. The callback can reject further
/// work, e.g. on cancellation or when a memory budget is reached.
pub fn window_updates<E>(
    ids: &[usize],
    width: usize,
    window: &mut Vec<(usize, usize)>,
    mut add: impl FnMut((usize, usize), usize) -> Result<(), E>,
) -> Result<(), E> {
    if width < 2 || ids.len() < 2 {
        return Ok(());
    }
    if width == 2 {
        for pair in ids.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a != b {
                add((a.min(b), a.max(b)), 1)?;
            }
        }
        return Ok(());
    }
    window.clear();
    for (i, &x) in ids.iter().take(width).enumerate() {
        match window.binary_search_by_key(&x, |&(id, _)| id) {
            Ok(j) => window[j].1 = i,
            Err(j) => window.insert(j, (x, i)),
        }
    }
    // For this prefix, every start up to and including the earlier
    // last occurrence of a pair still contains both terms. This also
    // accounts for the shorter windows at the end of a document.
    for (i, &(a, p)) in window.iter().enumerate() {
        for &(b, q) in &window[i + 1..] {
            add((a, b), p.min(q) + 1)?;
        }
    }
    for i in width..ids.len() {
        let expired = i - width;
        let old = ids[expired];
        let x = ids[i];
        let (at, from) = if old == x {
            let j = window
                .binary_search_by_key(&x, |&(id, _)| id)
                .expect("outgoing token is live");
            let previous = window[j].1;
            window[j].1 = i;
            if previous == i - 1 {
                continue;
            }
            (j, previous + 1)
        } else {
            let drop = window
                .binary_search_by_key(&old, |&(id, _)| id)
                .expect("outgoing token is live");
            let remove_old = window[drop].1 == expired;
            match window.binary_search_by_key(&x, |&(id, _)| id) {
                Ok(j) => {
                    let previous = window[j].1;
                    window[j].1 = i;
                    let new_at = if remove_old {
                        window.remove(drop);
                        if drop < j { j - 1 } else { j }
                    } else {
                        j
                    };
                    if previous == i - 1 {
                        continue;
                    }
                    (new_at, previous + 1)
                }
                Err(ins) => {
                    if remove_old {
                        // Fused in-place shift replacing remove(drop) + insert(ins).
                        if drop < ins {
                            let target = ins - 1;
                            window.copy_within(drop + 1..=target, drop);
                            window[target] = (x, i);
                            (target, expired + 1)
                        } else {
                            window.copy_within(ins..drop, ins + 1);
                            window[ins] = (x, i);
                            (ins, expired + 1)
                        }
                    } else {
                        window.insert(ins, (x, i));
                        (ins, expired + 1)
                    }
                }
            }
        };
        // A new x only extends runs of valid starts beyond its own
        // previous occurrence. For partner y, those starts end at
        // last(y), and we add their count as a single weighted update.
        for &(y, q) in &window[..at] {
            if q >= from {
                add((y, x), q + 1 - from)?;
            }
        }
        for &(y, q) in &window[at + 1..] {
            if q >= from {
                add((x, y), q + 1 - from)?;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Streams {
    ids: Vec<usize>,
    ends: Vec<usize>,
}
impl Streams {
    pub fn push(&mut self, id: usize) {
        self.ids.push(id);
    }
    pub fn finish_row(&mut self) {
        self.ends.push(self.ids.len());
    }
    /// Sweep right endpoints once, retaining one last position per live ID.
    /// The list stays sorted by ID to reproduce first encounters within the
    /// initial window and every subsequent group of ties. No V-sized scratch.
    fn rows(&self, range: std::ops::Range<usize>, width: usize, mut add: impl FnMut(Key, usize)) {
        let mut window = Vec::<(usize, usize)>::new();
        for row in range {
            let start = if row == 0 { 0 } else { self.ends[row - 1] };
            let ids = &self.ids[start..self.ends[row]];
            window_updates(ids, width, &mut window, |k, n| {
                add(k, n);
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
        }
    }

    pub fn count(
        &self,
        terms: usize,
        width: usize,
        min: usize,
        parallel: bool,
    ) -> Vec<(Key, usize)> {
        if terms < 2 || width < 2 || self.ids.is_empty() {
            return vec![];
        }
        let cells = terms.saturating_mul(terms - 1) / 2;
        let estimate = updates(0, &self.ends, width);
        if estimate == 0 || min > self.ids.len() {
            return vec![];
        }
        let dense_limit = if parallel && runtime::threads() > 1 {
            262_144
        } else {
            DENSE_BUDGET
        };
        let dense = cells <= dense_limit && cells <= estimate / 2;
        if !dense
            && terms <= u32::MAX as usize
            && estimate >= 131_072
            && self.ids.len() <= u32::MAX as usize
            && parallel
            && runtime::threads() > 1
        {
            if terms <= 65_536 && estimate <= PARTITION_BUDGET {
                return self.partitioned(width, min, estimate);
            }
            return self.partitioned_wide(width, min, estimate);
        }
        let mut rows = if dense {
            let chunks = if parallel && self.ids.len() >= 16_384 {
                runtime::threads()
                    .min(self.ends.len())
                    .min(self.ids.len() / 8192)
                    .min((DENSE_BUDGET / cells).max(1))
            } else {
                1
            };
            let step = self.ends.len().div_ceil(chunks);
            let part = |i: usize| {
                let mut pairs = Dense::new(cells);
                self.rows(
                    i * step..self.ends.len().min((i + 1) * step),
                    width,
                    |key, n| pairs.add(key, n),
                );
                pairs
            };
            let counts = if chunks <= 1 {
                part(0)
            } else {
                runtime::install(|| {
                    let workers = (0..chunks).into_par_iter().map(part).collect::<Vec<_>>();
                    let mut worker = workers.into_iter();
                    let mut first = worker.next().unwrap();
                    for next in worker {
                        for &key in &next.order {
                            first.add(key, next.get(key));
                        }
                    }
                    first
                })
            };
            counts
                .order
                .iter()
                .map(|&k| (k, counts.get(k)))
                .filter(|&(_, n)| n >= min)
                .collect::<Vec<_>>()
        } else {
            let capacity = estimate
                .min(cells)
                .min(2_097_152)
                .min(terms.saturating_mul(96));
            let mut pairs = Sparse::with_capacity_and_hasher(capacity, RandomState::default());
            self.rows(0..self.ends.len(), width, |key, n| {
                *pairs.entry(key).or_default() += n
            });
            pairs
                .into_iter()
                .filter(|&(_, n)| n >= min)
                .collect::<Vec<_>>()
        };
        if parallel && rows.len() >= 131_072 && runtime::threads() > 1 {
            runtime::install(|| rows.par_sort_by_key(|row| Reverse(row.1)));
        } else {
            rows.sort_by_key(|row| Reverse(row.1));
        }
        rows
    }

    /// A sparse update can go to one bin independently of its neighbors.
    /// Co-locate equal pairs, keeping the original encounter order for ties.
    /// IDs fit in u16, per-pair window totals are bounded by the token count,
    /// and at most PARTITION_BUDGET 12-byte changes enter the worker bins.
    fn partitioned(&self, width: usize, min: usize, estimate: usize) -> Vec<(Key, usize)> {
        use std::collections::HashMap;
        #[derive(Clone, Copy)]
        struct Change {
            pair: u32,
            n: u32,
            order: u32,
        }
        const BUCKETS: usize = 128;
        let rows = runtime::install(|| {
            let workers = runtime::threads()
                .min(self.ends.len())
                .min((estimate / 65_536).max(1));
            let step = self.ends.len().div_ceil(workers);
            let mut next = 0;
            let ranges = self
                .ends
                .chunks(step)
                .enumerate()
                .map(|(i, chunk)| {
                    let first = i * step;
                    let initial = if first == 0 { 0 } else { self.ends[first - 1] };
                    let size = updates(initial, chunk, width);
                    let from = next;
                    next += size;
                    (first..first + chunk.len(), from as u32, size)
                })
                .collect::<Vec<_>>();
            let chunks = ranges
                .into_par_iter()
                .map(|(range, mut order, size)| {
                    let capacity = size / BUCKETS;
                    let mut bins = (0..BUCKETS)
                        .map(|_| Vec::with_capacity(capacity))
                        .collect::<Vec<_>>();
                    // Reserve each document chunk a disjoint range of ordinals.
                    self.rows(range, width, |(a, b), n| {
                        let ix = (a * 31 + b) % BUCKETS;
                        bins[ix].push(Change {
                            pair: ((a as u32) << 16) | b as u32,
                            n: n as u32,
                            order,
                        });
                        order += 1;
                    });
                    bins
                })
                .collect::<Vec<_>>();
            let bins = (0..BUCKETS)
                .into_par_iter()
                .map(|i| {
                    let count = chunks.iter().map(|c| c[i].len()).sum::<usize>();
                    let mut bin = Vec::<Change>::with_capacity(count);
                    let mut table = HashMap::<u32, usize, RandomState>::with_capacity_and_hasher(
                        count.min(131_072),
                        RandomState::default(),
                    );
                    for &e in chunks.iter().flat_map(|c| &c[i]) {
                        let slot = *table.entry(e.pair).or_insert(bin.len());
                        if slot == bin.len() {
                            bin.push(e);
                        } else {
                            bin[slot].n += e.n;
                        }
                    }
                    bin.retain(|e| e.n as usize >= min);
                    bin
                })
                .collect::<Vec<_>>();
            drop(chunks);
            let mut out = Vec::with_capacity(bins.iter().map(Vec::len).sum());
            for bin in bins {
                out.extend(bin)
            }
            out.par_sort_unstable_by_key(|e| (((!e.n) as u64) << 32) | e.order as u64);
            out
        });
        rows.into_iter()
            .map(|e| {
                (
                    ((e.pair >> 16) as usize, (e.pair & 65535) as usize),
                    e.n as usize,
                )
            })
            .collect()
    }

    /// Handles large vocabularies (`terms > 65_536`) or high update estimates
    /// (`estimate > PARTITION_BUDGET`) via u64 keys and bounded per-chunk
    /// pre-aggregation before sharding into 128 buckets.
    fn partitioned_wide(&self, width: usize, min: usize, estimate: usize) -> Vec<(Key, usize)> {
        use std::collections::HashMap;
        #[derive(Clone, Copy)]
        struct Change64 {
            pair: u64,
            n: u32,
            order: u64,
        }
        const BUCKETS: usize = 128;
        let rows = runtime::install(|| {
            let workers = runtime::threads()
                .min(self.ends.len())
                .min((estimate / 65_536).max(1));
            let step = self.ends.len().div_ceil(workers);
            let mut next = 0u64;
            let ranges = self
                .ends
                .chunks(step)
                .enumerate()
                .map(|(i, chunk)| {
                    let first = i * step;
                    let initial = if first == 0 { 0 } else { self.ends[first - 1] };
                    let size = updates(initial, chunk, width);
                    let from = next;
                    next = next.saturating_add(size as u64);
                    (first..first + chunk.len(), from)
                })
                .collect::<Vec<_>>();
            let chunks = ranges
                .into_par_iter()
                .map(|(range, mut order)| {
                    let mut local = HashMap::<u64, (u32, u64), RandomState>::with_hasher(
                        RandomState::default(),
                    );
                    self.rows(range, width, |(a, b), n| {
                        let key = ((a as u64) << 32) | (b as u64);
                        let entry = local.entry(key).or_insert((0, order));
                        entry.0 += n as u32;
                        order += 1;
                    });
                    let mut bins: Vec<Vec<Change64>> = (0..BUCKETS).map(|_| Vec::new()).collect();
                    for (pair, (n, ord)) in local {
                        let ix = (((pair >> 32) * 31 + (pair & 0xffff_ffff)) as usize) % BUCKETS;
                        bins[ix].push(Change64 {
                            pair,
                            n,
                            order: ord,
                        });
                    }
                    bins
                })
                .collect::<Vec<_>>();
            let bins = (0..BUCKETS)
                .into_par_iter()
                .map(|i| {
                    let count = chunks.iter().map(|c| c[i].len()).sum::<usize>();
                    let mut bin = Vec::<Change64>::with_capacity(count);
                    let mut table = HashMap::<u64, usize, RandomState>::with_capacity_and_hasher(
                        count.min(131_072),
                        RandomState::default(),
                    );
                    for &e in chunks.iter().flat_map(|c| &c[i]) {
                        let slot = *table.entry(e.pair).or_insert(bin.len());
                        if slot == bin.len() {
                            bin.push(e);
                        } else {
                            bin[slot].n += e.n;
                            if e.order < bin[slot].order {
                                bin[slot].order = e.order;
                            }
                        }
                    }
                    bin.retain(|e| e.n as usize >= min);
                    bin
                })
                .collect::<Vec<_>>();
            drop(chunks);
            let mut out = Vec::with_capacity(bins.iter().map(Vec::len).sum());
            for bin in bins {
                out.extend(bin);
            }
            out.par_sort_unstable_by(|a, b| b.n.cmp(&a.n).then_with(|| a.order.cmp(&b.order)));
            out
        });
        rows.into_iter()
            .map(|e| {
                (
                    ((e.pair >> 32) as usize, (e.pair & 0xffff_ffff) as usize),
                    e.n as usize,
                )
            })
            .collect()
    }
}

struct Dense {
    values: Vec<usize>,
    order: Vec<Key>,
}
impl Dense {
    fn new(cells: usize) -> Self {
        Self {
            values: vec![0; cells],
            order: vec![],
        }
    }
    #[inline]
    fn offset((a, b): Key) -> usize {
        b * (b - 1) / 2 + a
    }
    #[inline]
    fn add(&mut self, key: Key, n: usize) {
        let value = &mut self.values[Self::offset(key)];
        if *value == 0 {
            self.order.push(key);
        }
        *value += n;
    }
    fn get(&self, key: Key) -> usize {
        self.values[Self::offset(key)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_estimate_counts_only_pairs_within_documents() {
        assert_eq!(updates(0, &[1, 2, 3, 4, 5], 128), 0);
        assert_eq!(updates(0, &[0, 1, 3, 7], usize::MAX), 1 + 6);
        assert_eq!(updates(4, &[5, 7, 12, 12], 3), 1 + 7);
        assert_eq!(updates(0, &[usize::MAX], usize::MAX), usize::MAX);
    }
    fn reference(rows: &Streams, width: usize, min: usize) -> Vec<(Key, usize)> {
        let mut pairs = Sparse::default();
        let mut begin = 0;
        for &end in &rows.ends {
            for offset in begin..end {
                let mut present = rows.ids[offset..offset.saturating_add(width).min(end)].to_vec();
                present.sort_unstable();
                present.dedup();
                for (i, &x) in present.iter().enumerate() {
                    for &y in &present[i + 1..] {
                        *pairs.entry((x, y)).or_default() += 1;
                    }
                }
            }
            begin = end;
        }
        let mut out = pairs
            .into_iter()
            .filter(|(_, n)| *n >= min)
            .collect::<Vec<_>>();
        out.sort_by_key(|(_, n)| Reverse(*n));
        out
    }

    #[test]
    fn sparse_partitions_keep_first_seen_ties_and_high_ids() {
        let mut rows = Streams::default();
        for doc in 0..270 {
            // Empty rows and uneven lengths force different chunk offsets.
            for i in 0..(doc % 9) * 35 {
                rows.push(match i % 9 {
                    0 => 65_535,
                    1 => 0,
                    2 => 65_534,
                    _ => (doc * 413 + i * i + doc * i) % 65535,
                });
            }
            rows.finish_row();
        }
        let expected = reference(&rows, 5, 2);
        let bound = rows.ids.len() * 4;
        assert!(bound >= 131_072);
        assert_eq!(rows.partitioned(5, 2, bound), expected);
        for terms in [65_536, 65_537] {
            for parallel in [true, false] {
                assert_eq!(rows.count(terms, 5, 2, parallel), expected);
            }
        }
        let mut skew = Streams::default();
        for _ in 0..33_000 {
            skew.push(65_535);
            skew.push(0);
        }
        skew.finish_row();
        assert_eq!(
            skew.partitioned(3, 1, skew.ids.len() * 2),
            vec![((0, 65_535), 65_999)]
        );
    }
    #[test]
    fn sliding_pairs_match_every_short_three_word_sequence() {
        for len in 0..=7 {
            for mut bits in 0..3usize.pow(len) {
                let mut row = Streams::default();
                for _ in 0..len {
                    row.push(bits % 3);
                    bits /= 3;
                }
                row.finish_row();
                for width in 0..=len as usize + 1 {
                    assert_eq!(
                        row.count(3, width, 1, false),
                        reference(&row, width, 1),
                        "{:?} width {width}",
                        row.ids
                    );
                }
            }
        }
    }
    #[test]
    fn trailing_windows_and_stable_ties_on_long_multiset_rows() {
        let mut rows = Streams::default();
        for i in 0..12 {
            for j in 0..i * 38 {
                rows.push((17 * i + j * j + j / 3) % 61);
            }
            rows.finish_row();
        }
        for width in [2, 5, 19, 128, usize::MAX] {
            let want = reference(&rows, width, 3);
            for terms in [61, 9999] {
                assert_eq!(rows.count(terms, width, 3, true), want);
            }
        }
    }
    #[test]
    fn sparse_dense_and_sharded_equal_including_stable_ties() {
        let mut rows = Streams::default();
        for i in 0..900 {
            for j in 0..(i * 7) % 66 {
                rows.push((i * 19 + j * j + i * j) % 173);
            }
            rows.finish_row();
        }
        for width in [1, 2, 5, 12] {
            let dense = rows.count(173, width, 2, false);
            assert_eq!(rows.count(173, width, 2, true), dense);
            assert_eq!(rows.count(10_000_000, width, 2, true), dense);
        }
    }
}
