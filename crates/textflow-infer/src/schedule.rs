//! One model per process. Share its immutable weights across independent
//! batches, keeping both the thread budget and the original attention limits.
use crate::{
    backend::{Engine, Network},
    decode,
    encode::{self, ATTENTION_CELLS, Encoded, Encoder, PADDED_TOKENS, Padded},
};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::{
    cell::RefCell,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use textflow_models::Model;
use textflow_neural::{Backend, BatchGroup, Input, MAX_GROUP_BATCHES, Prediction};

type Pool = Arc<rten::ThreadPool>;

thread_local! {
    static SCRATCH: RefCell<crate::specialized::Scratch> =
        RefCell::new(crate::specialized::Scratch::default());
}

static SCRATCH_OVERFLOW: Mutex<Vec<crate::specialized::Scratch>> = Mutex::new(Vec::new());

/// Run `f` with a reusable per-thread `Scratch`. If Rayon work-stealing
/// re-enters the same thread (e.g. an inner `rten_gemm` call triggers stealing),
/// pull a spare `Scratch` from `SCRATCH_OVERFLOW` instead of panicking.
fn with_scratch<R>(f: impl FnOnce(&mut crate::specialized::Scratch) -> R) -> R {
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

pub(crate) struct Pools {
    threads: usize,
    lanes: usize,
    specialized: bool,
    pools: Vec<Pool>,
    pub(crate) dispatch: Option<rayon::ThreadPool>,
}

impl Pools {
    pub fn new(threads: usize, backend: Backend) -> Result<Self> {
        let specialized = backend.specialized() || backend.specialized_gpu();
        let lanes = if specialized {
            threads
        } else if backend.grouped() {
            threads.min(MAX_GROUP_BATCHES)
        } else if backend == Backend::Directml || backend == Backend::Ort {
            threads.min(4)
        } else {
            1
        };
        let dispatch = if lanes > 1 {
            Some(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(lanes)
                    .thread_name(|i| format!("textflow-batch-{i}"))
                    .build()?,
            )
        } else {
            None
        };
        Ok(Self {
            threads,
            lanes,
            specialized,
            pools: Vec::new(),
            dispatch,
        })
    }

    fn prepare(&mut self, jobs: usize) {
        if self.specialized {
            return;
        }
        let count = if jobs > self.lanes / 2 {
            self.lanes
        } else {
            self.lanes.min(jobs)
        };
        if self.pools.len() != count {
            self.pools.clear();
            for i in 0..count {
                let threads = self.threads / count + usize::from(i < self.threads % count);
                self.pools
                    .push(Arc::new(rten::ThreadPool::with_num_threads(threads)));
            }
        }
    }
}

#[derive(Debug)]
struct Job {
    range: Range<usize>,
    tokens: usize,
    cells: usize,
}

#[derive(Debug)]
struct Bucket {
    indices: Vec<usize>,
    tokens: usize,
    cells: usize,
    cost: usize,
}

fn lpt_buckets(rows: &[Encoded], indices: &[usize], threads: usize) -> (Vec<Bucket>, bool) {
    if indices.is_empty() {
        return (Vec::new(), false);
    }
    let count = indices.len();
    if threads <= 1 || count == 1 {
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
                && (cur.tokens + n > PADDED_TOKENS || cur.cells + c > ATTENTION_CELLS)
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

#[cfg_attr(not(test), allow(dead_code))]
fn jobs(rows: &[Encoded], batches: &[Range<usize>], native_lanes: Option<usize>) -> Vec<Job> {
    let target = native_lanes.map(|lanes| {
        let n = rows
            .iter()
            .filter(|r| !r.truncated)
            .map(|r| r.len())
            .sum::<usize>();
        n.div_ceil(lanes).clamp(24, 80)
    });
    let mut jobs = Vec::new();
    for batch in batches {
        let mut start = batch.start;
        while start < batch.end {
            let remaining = &rows[start..batch.end];
            let (size, forward) = encode::group_plan(remaining);
            if !forward {
                start += size;
                continue;
            }
            let mut width = 0;
            let mut tokens = 0;
            let mut cells = 0;
            let mut end = start;
            for row in &remaining[..size] {
                let n = row.len();
                if end > start && target.is_some_and(|limit| tokens + n / 2 > limit) {
                    break;
                }
                width = width.max(n);
                tokens += n;
                cells += n * n;
                end += 1;
            }
            if target.is_none() {
                tokens = (end - start) * width;
                cells = tokens * width;
            }
            jobs.push(Job {
                range: start..end,
                tokens,
                cells,
            });
            start = end;
        }
    }
    jobs
}

fn wave(jobs: &[Job]) -> usize {
    let (mut tokens, mut cells) = (0, 0);
    for (i, job) in jobs.iter().enumerate() {
        tokens += job.tokens;
        cells += job.cells;
        if tokens > PADDED_TOKENS || cells > ATTENTION_CELLS {
            debug_assert!(i > 0);
            return i;
        }
    }
    jobs.len()
}

struct Frame<'a> {
    encoder: &'a Encoder,
    model: &'static Model,
    items: Vec<Input>,
    rows: Vec<Encoded>,
}

impl Frame<'_> {
    fn graph(
        &self,
        job: &Job,
        f: impl FnOnce(&Padded) -> Result<Vec<f32>>,
    ) -> Result<Vec<Prediction>> {
        self.graph_aligned(job, 1, f)
    }

    fn graph_aligned(
        &self,
        job: &Job,
        align: usize,
        f: impl FnOnce(&Padded) -> Result<Vec<f32>>,
    ) -> Result<Vec<Prediction>> {
        let rows = &self.rows[job.range.clone()];
        let padded = self.encoder.pad_aligned(rows, align, self.model.max_tokens);
        let values = f(&padded)?;
        let stride = padded.output_width(self.model);
        ensure!(
            values.len() == stride * rows.len(),
            "模型输出尺寸与注册配置不一致"
        );
        values
            .chunks_exact(stride)
            .enumerate()
            .map(|(i, vector)| {
                decode::prediction(
                    self.model,
                    vector,
                    &rows[i],
                    &self.items[job.range.start + i].text,
                )
            })
            .collect()
    }

    fn parallel_graph(
        &self,
        graph: &crate::backend::CpuGraph,
        pools: &Pools,
        jobs: &mut [Job],
        output: &mut [Prediction],
    ) -> Result<()> {
        jobs.sort_by_key(|job| std::cmp::Reverse((job.tokens, job.cells)));
        let pools_slice = &pools.pools[..pools.pools.len().min(jobs.len())];
        if pools_slice.len() <= 1 {
            let pool = &pools_slice[0];
            for job in jobs.iter() {
                let preds = self.graph(job, |batch| graph.forward(batch, pool))?;
                for (dst, row) in output[job.range.clone()].iter_mut().zip(preds) {
                    *dst = row;
                }
            }
            return Ok(());
        }
        let next = AtomicUsize::new(0);
        let lane = |pool: &Pool| -> Result<Vec<(usize, Vec<Prediction>)>> {
            pool.run(|| {
                let mut results = Vec::new();
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    results.push((
                        job.range.start,
                        self.graph(job, |batch| graph.forward(batch, pool))?,
                    ));
                }
                Ok(results)
            })
        };
        let parts: Vec<Vec<(usize, Vec<Prediction>)>> = if let Some(dispatch) = &pools.dispatch {
            dispatch.install(|| pools_slice.par_iter().map(lane).collect::<Result<Vec<_>>>())?
        } else {
            vec![lane(&pools_slice[0])?]
        };
        for group in parts {
            for (start, rows) in group {
                for (dst, row) in output[start..].iter_mut().zip(rows) {
                    *dst = row;
                }
            }
        }
        Ok(())
    }

    fn parallel_specialized(
        &self,
        encoder: &crate::specialized::Encoder,
        pools: &Pools,
        output: &mut [Prediction],
    ) -> Result<()> {
        let valid: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (!r.truncated).then_some(i))
            .collect();
        if valid.is_empty() {
            return Ok(());
        }
        let (buckets, intra_parallel) = lpt_buckets(&self.rows, &valid, pools.lanes);
        if intra_parallel {
            let run_one = |bucket: &Bucket| -> Result<Vec<(usize, Prediction)>> {
                with_scratch(|scratch| {
                    let preds = encoder.run_indices(
                        &self.items,
                        &self.rows,
                        &bucket.indices,
                        scratch,
                        true,
                    )?;
                    Ok(bucket.indices.iter().copied().zip(preds).collect())
                })
            };
            for bucket in &buckets {
                let pairs = if let Some(dispatch) = &pools.dispatch {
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
                    let preds = encoder.run_indices(
                        &self.items,
                        &self.rows,
                        &bucket.indices,
                        scratch,
                        false,
                    )?;
                    Ok(bucket.indices.iter().copied().zip(preds).collect())
                })
            };
            let results: Vec<Vec<(usize, Prediction)>> = if now.len() > 1
                && let Some(dispatch) = &pools.dispatch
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

pub fn predict(
    engine: &mut Engine,
    model: &'static Model,
    encoder: &Encoder,
    backend: Backend,
    group: BatchGroup,
) -> Result<Vec<Prediction>> {
    let mut items = Vec::new();
    let mut batches = Vec::new();
    for batch in group.batches {
        let start = items.len();
        items.extend(batch.items);
        batches.push(start..items.len());
    }
    let dispatch = match engine {
        Engine::Cpu { pools, .. } => pools.dispatch.as_ref(),
        #[cfg(all(windows, target_arch = "x86_64"))]
        Engine::Windows(_, dispatch) => dispatch.as_ref(),
    };
    let rows = encoder.tokenize(&items, dispatch)?;
    let mut output = rows.iter().map(decode::metadata).collect::<Vec<_>>();
    let frame = Frame {
        encoder,
        model,
        items,
        rows,
    };
    match engine {
        Engine::Cpu {
            network: Network::SpecializedGpu(gpu),
            ..
        } => {
            let valid: Vec<usize> = frame
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (!r.truncated).then_some(i))
                .collect();
            let max_tokens = gpu.max_wave_tokens();
            let mut waves: Vec<&[usize]> = Vec::new();
            let mut pos = 0;
            while pos < valid.len() {
                let mut end = pos;
                let mut toks = 0usize;
                while end < valid.len() {
                    let n = frame.rows[valid[end]].len();
                    if end > pos && toks + n > max_tokens {
                        break;
                    }
                    toks += n;
                    end += 1;
                }
                waves.push(&valid[pos..end]);
                pos = end;
            }
            if !waves.is_empty() {
                let mut preds = gpu
                    .run_waves(&frame.items, &frame.rows, &waves)?
                    .into_iter();
                for slice in waves {
                    for &idx in slice {
                        output[idx] = preds.next().expect("wave prediction count");
                    }
                }
            }
        }
        Engine::Cpu {
            network: Network::Specialized(spec),
            pools,
        } => {
            frame.parallel_specialized(spec, pools, &mut output)?;
        }
        Engine::Cpu {
            network: Network::Graph(graph),
            pools,
        } => {
            let mut tasks = jobs(&frame.rows, &batches, None);
            let mut pending = tasks.as_mut_slice();
            while !pending.is_empty() {
                let (now, rest) = pending.split_at_mut(wave(pending));
                pools.prepare(now.len());
                frame.parallel_graph(graph, pools, now, &mut output)?;
                pending = rest;
            }
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        Engine::Windows(w, _) => {
            let align = if backend == Backend::Directml { 16 } else { 1 };
            for job in jobs(&frame.rows, &batches, None) {
                let rows = frame.graph_aligned(&job, align, |batch| w.forward(batch))?;
                for (dst, row) in output[job.range].iter_mut().zip(rows) {
                    *dst = row;
                }
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(len: usize, truncated: bool) -> Encoded {
        Encoded::test_row(len, truncated)
    }

    #[test]
    fn graph_batches_are_never_merged_and_truncation_is_excluded() {
        let rows = [
            row(5, false),
            row(4, false),
            row(7, false),
            row(512, true),
            row(3, false),
        ];
        let tasks = jobs(&rows, &[0..2, 2..5], None);
        let ranges = tasks.iter().map(|j| j.range.clone()).collect::<Vec<_>>();
        assert_eq!(ranges, [0..2, 2..3, 4..5]);
        assert_eq!((tasks[0].tokens, tasks[0].cells), (10, 50));
        assert_eq!(wave(&tasks), 3);
    }

    #[test]
    fn memory_limits_apply_to_all_concurrent_jobs_together() {
        let rows = [
            row(2048, false),
            row(5, false),
            row(320, false),
            row(5, false),
        ];
        let native = jobs(&rows, &[0..1, 1..4], Some(4));
        assert_eq!(native.len(), 4);
        assert_eq!(wave(&native), 1);
        assert_eq!(wave(&native[1..]), 3);
        let tiny: Vec<_> = (0..32)
            .map(|i| Job {
                range: i..i + 1,
                tokens: 512,
                cells: 512 * 32,
            })
            .collect();
        assert_eq!(wave(&tiny), 16);
    }

    #[test]
    fn lpt_balances_lengths_and_uses_intra_parallel_for_few_long_docs() {
        let rows: Vec<_> = [10, 12, 14, 16, 18, 20, 22, 24]
            .into_iter()
            .map(|n| row(n, false))
            .collect();
        let indices: Vec<_> = (0..rows.len()).collect();
        let (buckets, intra) = lpt_buckets(&rows, &indices, 4);
        assert!(!intra);
        assert_eq!(buckets.len(), 4);
        let covered: usize = buckets.iter().map(|b| b.indices.len()).sum();
        assert_eq!(covered, rows.len());

        let long_rows = [row(130, false), row(140, false)];
        let (buckets, intra) = lpt_buckets(&long_rows, &[0, 1], 6);
        assert!(intra);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].indices.len(), 2);
    }

    #[test]
    fn single_thread_large_batch_splits_into_valid_buckets_and_terminates() {
        let rows: Vec<_> = (0..40).map(|_| row(300, false)).collect();
        let indices: Vec<_> = (0..rows.len()).collect();
        let (buckets, intra) = lpt_buckets(&rows, &indices, 1);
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
