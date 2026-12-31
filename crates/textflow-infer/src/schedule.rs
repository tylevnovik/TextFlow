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
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use textflow_models::Model;
use textflow_neural::{Backend, BatchGroup, Input, Prediction};

type Pool = Arc<rten::ThreadPool>;

pub(crate) struct GraphPools {
    threads: usize,
    lanes: usize,
    pools: Vec<Pool>,
}

impl GraphPools {
    pub(crate) fn new(threads: usize, lanes: usize) -> Self {
        Self {
            threads,
            lanes,
            pools: Vec::new(),
        }
    }

    fn prepare(&mut self, jobs: usize) {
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

// Graph providers consume padded batches. Never merge across logical batch
// boundaries, since adjacent sentences affect dynamic ONNX quantization.
fn jobs(rows: &[Encoded], batches: &[Range<usize>]) -> Vec<Job> {
    let mut jobs = Vec::new();
    for batch in batches {
        let mut start = batch.start;
        while start < batch.end {
            let remaining = &rows[start..batch.end];
            let (size, forward) = encode::group_plan(remaining);
            if forward {
                let width = remaining[..size].iter().map(Encoded::len).max().unwrap();
                let tokens = size * width;
                jobs.push(Job {
                    range: start..start + size,
                    tokens,
                    cells: tokens * width,
                });
            }
            start += size;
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
        pools: &GraphPools,
        dispatch: Option<&rayon::ThreadPool>,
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
        let parts: Vec<Vec<(usize, Vec<Prediction>)>> = if let Some(dispatch) = dispatch {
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
}

pub fn predict(
    engine: &mut Engine,
    model: &'static Model,
    encoder: &Encoder,
    _backend: Backend,
    group: BatchGroup,
) -> Result<Vec<Prediction>> {
    let mut items = Vec::new();
    let mut batches = Vec::new();
    for batch in group.batches {
        let start = items.len();
        items.extend(batch.items);
        batches.push(start..items.len());
    }
    let dispatch = engine.dispatch.as_ref();
    let rows = encoder.tokenize(&items, dispatch)?;
    let mut output = rows.iter().map(decode::metadata).collect::<Vec<_>>();
    let frame = Frame {
        encoder,
        model,
        items,
        rows,
    };
    match &mut engine.network {
        Network::Vulkan(gpu) => gpu.predict(&frame.items, &frame.rows, &mut output)?,
        Network::Specialized(cpu) => {
            cpu.predict(&frame.items, &frame.rows, dispatch, &mut output)?
        }
        Network::Graph { graph, pools } => {
            let mut tasks = jobs(&frame.rows, &batches);
            let mut pending = tasks.as_mut_slice();
            while !pending.is_empty() {
                let (now, rest) = pending.split_at_mut(wave(pending));
                pools.prepare(now.len());
                frame.parallel_graph(graph, pools, dispatch, now, &mut output)?;
                pending = rest;
            }
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        Network::Windows(w) => {
            let align = if _backend == Backend::Directml { 16 } else { 1 };
            for job in jobs(&frame.rows, &batches) {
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
        let tasks = jobs(&rows, &[0..2, 2..5]);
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
        let graph = jobs(&rows, &[0..1, 1..2, 2..3, 3..4]);
        assert_eq!(graph.len(), 4);
        assert_eq!(wave(&graph), 1);
        assert_eq!(wave(&graph[1..]), 3);
        let tiny: Vec<_> = (0..32)
            .map(|i| Job {
                range: i..i + 1,
                tokens: 512,
                cells: 512 * 32,
            })
            .collect();
        assert_eq!(wave(&tiny), 16);
    }
}
