//! CPU-only scheduling. Balance real token lengths across worker buckets and
//! reuse the same per-thread scratch across groups and inference requests.
use super::{Encoder, Scratch, valid_indices};
use crate::encode::{ATTENTION_CELLS, Encoded, PADDED_TOKENS};
use anyhow::Result;
use rayon::prelude::*;
use std::{cell::RefCell, sync::Mutex};
use textflow_neural::{Input, Prediction};

thread_local! {
    static SCRATCH: RefCell<Scratch> =
        RefCell::new(Scratch::default());
}

static SCRATCH_OVERFLOW: Mutex<Vec<Scratch>> = Mutex::new(Vec::new());

/// Run `f` with a reusable per-thread `Scratch`. If Rayon work-stealing
/// re-enters the same thread (e.g. an inner `rten_gemm` call triggers stealing),
/// pull a spare `Scratch` from `SCRATCH_OVERFLOW` instead of panicking.
fn with_scratch<R>(f: impl FnOnce(&mut Scratch) -> R) -> R {
    SCRATCH.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            f(&mut guard)
        } else {
            let mut spare = SCRATCH_OVERFLOW
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop()
                .unwrap_or_default();
            let out = f(&mut spare);
            SCRATCH_OVERFLOW
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(spare);
            out
        }
    })
}

#[derive(Debug)]
struct Bucket {
    indices: Vec<usize>,
    tokens: usize,
    cells: usize,
    cost: usize,
}

const MAX_WIDE_T1_TOKENS: usize = 384;

fn lpt_buckets(
    rows: &[Encoded],
    indices: &[usize],
    threads: usize,
    width: usize,
) -> (Vec<Bucket>, bool) {
    if indices.is_empty() {
        return (Vec::new(), false);
    }
    let count = indices.len();
    if threads <= 1 || count == 1 {
        let token_limit = if width >= 1024 {
            MAX_WIDE_T1_TOKENS
        } else {
            PADDED_TOKENS
        };
        let mut buckets = Vec::new();
        let mut cur = Bucket {
            indices: Vec::new(),
            tokens: 0,
            cells: 0,
            cost: 0,
        };
        for &idx in indices {
            let n = rows[idx].len();
            let c = n * n;
            if !cur.indices.is_empty()
                && (cur.tokens + n > token_limit || cur.cells + c > ATTENTION_CELLS)
            {
                buckets.push(cur);
                cur = Bucket {
                    indices: Vec::new(),
                    tokens: 0,
                    cells: 0,
                    cost: 0,
                };
            }
            cur.indices.push(idx);
            cur.tokens += n;
            cur.cells += c;
            cur.cost += n * 512 + c;
        }
        if !cur.indices.is_empty() {
            buckets.push(cur);
        }
        return (buckets, threads > 1);
    }

    // Estimate per-sentence compute cost (dense GEMM + quadratic attention).
    let mut ranked: Vec<(usize, usize, usize)> = indices
        .iter()
        .map(|&idx| {
            let n = rows[idx].len();
            let cost = n * 512 + n * n;
            (idx, n, cost)
        })
        .collect();
    ranked.sort_by_key(|&(_, n, cost)| std::cmp::Reverse((cost, n)));

    let total_tokens: usize = ranked.iter().map(|&(_, n, _)| n).sum();
    let total_cells: usize = ranked.iter().map(|&(_, n, _)| n * n).sum();
    let avg_len = total_tokens / count;
    let max_len = ranked[0].1;
    // When there are too few docs to saturate workers across buckets, merge them
    // into one intra-parallel bucket (when within limits) so GEMM gets a wider M
    // while Attention still parallelizes across (span, head).
    if count * 2 <= threads && (avg_len >= 96 || max_len >= 48) {
        if total_tokens <= PADDED_TOKENS && total_cells <= ATTENTION_CELLS {
            let cost = ranked.iter().map(|&(_, _, c)| c).sum();
            return (
                vec![Bucket {
                    indices: ranked.into_iter().map(|(idx, _, _)| idx).collect(),
                    tokens: total_tokens,
                    cells: total_cells,
                    cost,
                }],
                true,
            );
        }
        let buckets = ranked
            .into_iter()
            .map(|(idx, n, cost)| Bucket {
                indices: vec![idx],
                tokens: n,
                cells: n * n,
                cost,
            })
            .collect();
        return (buckets, true);
    }
    // Long paragraphs already fill a core's L2 cache: keep one document per bucket.
    if avg_len >= 96 {
        let buckets = ranked
            .into_iter()
            .map(|(idx, n, cost)| Bucket {
                indices: vec![idx],
                tokens: n,
                cells: n * n,
                cost,
            })
            .collect();
        return (buckets, false);
    }

    let num_buckets = threads.min(count);

    // Keep bucket_count an exact multiple of num_buckets so no trailing bucket
    // leaves most cores idle, while keeping per-bucket working set L2-resident.
    let rounds = total_tokens.div_ceil(num_buckets * 96).max(1);
    let bucket_count = (rounds * num_buckets).min(count);

    let mut buckets: Vec<Bucket> = (0..bucket_count)
        .map(|_| Bucket {
            indices: Vec::new(),
            tokens: 0,
            cells: 0,
            cost: 0,
        })
        .collect();

    for (idx, n, cost) in ranked {
        let c = n * n;
        let bi = buckets
            .iter()
            .enumerate()
            .min_by_key(|(_, b)| (b.cost, b.tokens))
            .map(|(i, _)| i)
            .unwrap();
        buckets[bi].indices.push(idx);
        buckets[bi].tokens += n;
        buckets[bi].cells += c;
        buckets[bi].cost += cost;
    }
    buckets.retain(|b| !b.indices.is_empty());
    buckets.sort_by_key(|b| std::cmp::Reverse((b.cost, b.tokens)));
    (buckets, false)
}

fn bucket_wave(buckets: &[Bucket]) -> usize {
    let (mut tokens, mut cells) = (0, 0);
    for (i, b) in buckets.iter().enumerate() {
        tokens += b.tokens;
        cells += b.cells;
        if tokens > PADDED_TOKENS || cells > ATTENTION_CELLS {
            return i.max(1);
        }
    }
    buckets.len()
}

impl Encoder {
    pub(crate) fn predict(
        &self,
        items: &[Input],
        rows: &[Encoded],
        dispatch: Option<&rayon::ThreadPool>,
        output: &mut [Prediction],
    ) -> Result<()> {
        let valid = valid_indices(rows);
        if valid.is_empty() {
            return Ok(());
        }
        let (buckets, intra_parallel) = lpt_buckets(
            rows,
            &valid,
            dispatch.map_or(1, rayon::ThreadPool::current_num_threads),
            self.profile.width,
        );
        if intra_parallel {
            let run_one = |bucket: &Bucket| -> Result<Vec<(usize, Prediction)>> {
                with_scratch(|scratch| {
                    let preds = self.run_indices(items, rows, &bucket.indices, scratch, true)?;
                    Ok(bucket.indices.iter().copied().zip(preds).collect())
                })
            };
            for bucket in &buckets {
                let pairs = if let Some(dispatch) = dispatch {
                    dispatch.install(|| run_one(bucket))?
                } else {
                    run_one(bucket)?
                };
                for (idx, pred) in pairs {
                    output[idx] = pred;
                }
            }
            return Ok(());
        }

        let mut pending = buckets.as_slice();
        while !pending.is_empty() {
            let take = bucket_wave(pending);
            let (now, rest) = pending.split_at(take);
            let run_bucket = |bucket: &Bucket| -> Result<Vec<(usize, Prediction)>> {
                with_scratch(|scratch| {
                    let preds = self.run_indices(items, rows, &bucket.indices, scratch, false)?;
                    Ok(bucket.indices.iter().copied().zip(preds).collect())
                })
            };
            let results: Vec<Vec<(usize, Prediction)>> = if now.len() > 1
                && let Some(dispatch) = dispatch
            {
                dispatch.install(|| now.par_iter().map(run_bucket).collect::<Result<Vec<_>>>())?
            } else {
                now.iter().map(run_bucket).collect::<Result<Vec<_>>>()?
            };
            for pairs in results {
                for (idx, pred) in pairs {
                    output[idx] = pred;
                }
            }
            pending = rest;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(len: usize, truncated: bool) -> Encoded {
        Encoded::test_row(len, truncated)
    }

    #[test]
    fn lpt_balances_lengths_and_uses_intra_parallel_for_few_long_docs() {
        let rows: Vec<_> = [10, 12, 14, 16, 18, 20, 22, 24]
            .into_iter()
            .map(|n| row(n, false))
            .collect();
        let indices: Vec<_> = (0..rows.len()).collect();
        let (buckets, intra) = lpt_buckets(&rows, &indices, 4, 384);
        assert!(!intra);
        assert_eq!(buckets.len(), 4);
        let covered: usize = buckets.iter().map(|b| b.indices.len()).sum();
        assert_eq!(covered, rows.len());

        let long_rows = [row(130, false), row(140, false)];
        let (buckets, intra) = lpt_buckets(&long_rows, &[0, 1], 6, 384);
        assert!(intra);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].indices.len(), 2);
    }

    #[test]
    fn wide_model_bounds_single_thread_buckets_and_keeps_multithread_inter_parallel() {
        let rows: Vec<_> = (0..32).map(|i| row(64 + (i % 7) * 20, false)).collect();
        let indices: Vec<_> = (0..rows.len()).collect();
        let (buckets, intra) = lpt_buckets(&rows, &indices, 6, 1024);
        assert!(!intra);
        assert!(buckets.len() >= 2 && buckets.len() <= rows.len());
        let mut seen: Vec<usize> = buckets
            .iter()
            .flat_map(|b| b.indices.iter().copied())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, indices);

        let (t1_buckets, t1_intra) = lpt_buckets(&rows, &indices, 1, 1024);
        assert!(!t1_intra);
        assert!(t1_buckets.len() >= 2);
        assert!(
            t1_buckets
                .iter()
                .all(|b| b.tokens <= MAX_WIDE_T1_TOKENS && b.cells <= ATTENTION_CELLS)
        );
        let mut t1_seen: Vec<usize> = t1_buckets
            .iter()
            .flat_map(|b| b.indices.iter().copied())
            .collect();
        t1_seen.sort_unstable();
        assert_eq!(t1_seen, indices);
    }

    #[test]
    fn single_thread_large_batch_splits_into_valid_buckets_and_terminates() {
        let rows: Vec<_> = (0..40).map(|_| row(300, false)).collect();
        let indices: Vec<_> = (0..rows.len()).collect();
        let (buckets, intra) = lpt_buckets(&rows, &indices, 1, 384);
        assert!(!intra);
        assert!(buckets.len() >= 2);
        assert!(
            buckets
                .iter()
                .all(|b| b.tokens <= PADDED_TOKENS && b.cells <= ATTENTION_CELLS)
        );
        let covered: usize = buckets.iter().map(|b| b.indices.len()).sum();
        assert_eq!(covered, rows.len());
        let mut pending = buckets.as_slice();
        let mut waves = 0;
        while !pending.is_empty() {
            let take = bucket_wave(pending);
            assert!(take >= 1);
            pending = &pending[take..];
            waves += 1;
            assert!(waves <= buckets.len());
        }
    }
}
