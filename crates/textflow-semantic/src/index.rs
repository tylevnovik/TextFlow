//! Blocked exact neighbours and deterministic, bounded-degree HNSW.
//! Top-K is always ordered by descending cosine, then original document order.
use super::{
    Check, IndexKind, Progress,
    matrix::{Sequence, Unit},
};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
};

pub(super) type Graph = Vec<Vec<Hit>>;

#[derive(Copy, Clone, Debug)]
pub(super) struct Hit {
    pub id: usize,
    pub score: f32,
}
impl Ord for Hit {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.id.cmp(&self.id))
    }
}
impl PartialOrd for Hit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Hit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Hit {}

type Best = BinaryHeap<Reverse<Hit>>;

#[inline]
fn offer(heap: &mut Best, k: usize, item: Hit) -> bool {
    if heap.len() < k {
        heap.push(Reverse(item));
    } else if heap.peek().is_some_and(|v| v.0 < item) {
        *heap.peek_mut().expect("full bounded heap") = Reverse(item);
    } else {
        return false;
    }
    true
}

fn finish(heap: Best) -> Vec<Hit> {
    heap.into_sorted_vec().into_iter().map(|v| v.0).collect()
}

pub(super) fn storage(n: usize, k: usize) -> usize {
    let row = std::mem::size_of::<Vec<Hit>>()
        .saturating_add(k.saturating_mul(std::mem::size_of::<Hit>()));
    n.saturating_mul(row)
}

pub(super) fn build(
    matrix: &[Unit<'_>],
    k: usize,
    mode: IndexKind,
    budget: &super::budget::Budget,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<(Graph, Value)> {
    debug_assert!(k > 0 && k < matrix.len());
    let approximate = match mode {
        IndexKind::Auto => matrix.len() > 4096.max(k * 32),
        IndexKind::Exact => false,
        IndexKind::Hnsw => true,
    };
    if approximate {
        // Layer-zero links, upper layers, insert order and per-worker visit stamps.
        let extra = 640 + 4 * rayon::current_num_threads().min(32);
        let _workspace = budget.reserve("分层近邻索引", matrix.len().saturating_mul(extra))?;
        let graph = Hnsw::build(matrix, check, progress)?;
        let ef = (k * 3).max(96).min(matrix.len());
        let output = graph.query_all(matrix, k, ef, check, progress)?;
        Ok((
            output,
            json!({"method":"hnsw","k":k,"approximate":true,"m":M,
            "ef_construction":EF_BUILD, "ef_search":ef, "seed":SEED,
            "layers":graph.nodes[graph.entry].len()}),
        ))
    } else {
        Ok((
            exact(matrix, k, check, progress)?,
            json!({"method":"exact","k":k,"approximate":false,"query_block":ROWS,"target_block":COLS}),
        ))
    }
}

const ROWS: usize = 16;
const COLS: usize = 96;

fn exact(
    matrix: &[Unit<'_>],
    k: usize,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<Graph> {
    let n = matrix.len();
    let mut graph: Graph = vec![Vec::new(); n];
    for (batch, outputs) in graph.chunks_mut(512).enumerate() {
        check()?;
        progress((batch * 512) as f32 / n as f32, "分块计算文档近邻");
        outputs
            .par_chunks_mut(ROWS)
            .enumerate()
            .try_for_each(|(offset, block)| -> Result<()> {
                let start = batch * 512 + offset * ROWS;
                let mut heaps: Vec<Best> =
                    (0..block.len()).map(|_| Best::with_capacity(k)).collect();
                for (column, targets) in matrix.chunks(COLS).enumerate() {
                    check()?;
                    for (row, heap) in heaps.iter_mut().enumerate() {
                        let query = matrix[row + start];
                        for (i, target) in targets.iter().enumerate() {
                            let id = column * COLS + i;
                            if id != row + start {
                                offer(
                                    heap,
                                    k,
                                    Hit {
                                        id,
                                        score: query.similarity(*target),
                                    },
                                );
                            }
                        }
                    }
                }
                for (slot, heap) in block.iter_mut().zip(heaps) {
                    *slot = finish(heap);
                }
                Ok(())
            })?;
    }
    Ok(graph)
}

const M: usize = 12;
const EF_BUILD: usize = 72;
const SEED: u64 = 20261226;

/// Reuse a generation-stamped bit set. Clearing it for every single query
/// would turn a large neighbourhood search back into quadratic work.
struct Visits {
    seen: Vec<u32>,
    tick: u32,
}
impl Visits {
    fn new(n: usize) -> Self {
        Self {
            seen: vec![0; n],
            tick: 0,
        }
    }
    fn fresh(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.tick == 0 {
            self.tick = 1;
            self.seen.fill(0);
        }
    }
    #[inline]
    fn first(&mut self, i: usize) -> bool {
        let old = self.seen[i];
        self.seen[i] = self.tick;
        old != self.tick
    }
}

struct Hnsw {
    entry: usize,
    // nodes[id][level] stores navigable links, strongest score included so
    // pruning an overflowing reverse list never revisits the source vectors.
    nodes: Vec<Vec<Vec<Hit>>>,
}

impl Hnsw {
    fn greedy(&self, matrix: &[Unit<'_>], q: Unit<'_>, mut entry: Hit, level: usize) -> Hit {
        loop {
            let previous = entry;
            for link in &self.nodes[previous.id][level] {
                let next = Hit {
                    id: link.id,
                    score: q.similarity(matrix[link.id]),
                };
                entry = entry.max(next);
            }
            if entry.id == previous.id {
                return entry;
            }
        }
    }
    fn search_layer(
        &self,
        matrix: &[Unit<'_>],
        q: Unit<'_>,
        entry: Hit,
        level: usize,
        ef: usize,
        visits: &mut Visits,
    ) -> Vec<Hit> {
        visits.fresh();
        visits.first(entry.id);
        let mut nearest = Best::with_capacity(ef);
        let mut work = BinaryHeap::with_capacity(ef);
        nearest.push(Reverse(entry));
        work.push(entry);
        while let Some(head) = work.pop() {
            if nearest.len() == ef && nearest.peek().is_some_and(|h| h.0 > head) {
                break;
            }
            for link in &self.nodes[head.id][level] {
                if !visits.first(link.id) {
                    continue;
                }
                let item = Hit {
                    id: link.id,
                    score: q.similarity(matrix[link.id]),
                };
                if offer(&mut nearest, ef, item) {
                    work.push(item);
                }
            }
        }
        finish(nearest)
    }

    /// Prefer candidates separated from previous neighbours. Fill remaining
    /// capacity by proximity, including the all-tied/identical-vector case.
    fn diverse(matrix: &[Unit<'_>], candidates: &[Hit]) -> Vec<Hit> {
        let mut kept: Vec<Hit> = Vec::with_capacity(M);
        let mut fallback = Vec::with_capacity(M);
        for &hit in candidates {
            if kept
                .iter()
                .any(|v| matrix[hit.id].similarity(matrix[v.id]) > hit.score)
            {
                if fallback.len() < M {
                    fallback.push(hit);
                }
            } else {
                kept.push(hit);
                if kept.len() == M {
                    break;
                }
            }
        }
        kept.extend(fallback.into_iter().take(M - kept.len()));
        kept
    }

    fn insert(&mut self, matrix: &[Unit<'_>], id: usize, height: usize, visits: &mut Visits) {
        let max_level = self.nodes[self.entry].len() - 1;
        let q = matrix[id];
        let mut entry = Hit {
            id: self.entry,
            score: q.similarity(matrix[self.entry]),
        };
        for layer in ((height + 1)..=max_level).rev() {
            entry = self.greedy(matrix, q, entry, layer);
        }
        self.nodes[id] = vec![Vec::new(); height + 1];
        for level in (0..=max_level.min(height)).rev() {
            let nearest = self.search_layer(matrix, q, entry, level, EF_BUILD, visits);
            entry = nearest[0];
            let links = Self::diverse(matrix, &nearest);
            let limit = if level == 0 { 2 * M } else { M };
            for link in &links {
                let reverse = &mut self.nodes[link.id][level];
                let candidate = Hit {
                    id,
                    score: link.score,
                };
                if reverse.len() < limit {
                    reverse.push(candidate);
                } else if let Some(worst) = reverse.iter_mut().min()
                    && candidate > *worst
                {
                    *worst = candidate;
                }
            }
            self.nodes[id][level] = links;
        }
        if height > max_level {
            self.entry = id;
        }
    }

    fn build(matrix: &[Unit<'_>], check: &Check<'_>, progress: &mut Progress<'_>) -> Result<Self> {
        let n = matrix.len();
        let mut random = Sequence::new(SEED);
        let mut order: Vec<_> = (0..n).collect();
        for i in (1..n).rev() {
            order.swap(i, random.index(i + 1));
        }
        let mut graph = Self {
            entry: order[0],
            nodes: vec![Vec::new(); n],
        };
        graph.nodes[graph.entry].push(Vec::new());
        let mut visits = Visits::new(n);
        let every = n.div_ceil(80);
        for (i, &id) in order.iter().enumerate().skip(1) {
            check()?;
            if i % every == 0 {
                progress(0.6 * i as f32 / n as f32, "构建分层近邻索引");
            }
            let mut height = 0;
            while height < 12 && random.index(M) == 0 {
                height += 1;
            }
            graph.insert(matrix, id, height, &mut visits);
        }
        // Aggressive reverse pruning in identical or highly skewed data can
        // isolate an insertion. Reserve two extra links per item at level 0
        // for connectivity in the deterministic insertion order.
        for pair in order.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let score = matrix[a].similarity(matrix[b]);
            for (i, j) in [(a, b), (b, a)] {
                if !graph.nodes[i][0].iter().any(|v| v.id == j) {
                    graph.nodes[i][0].push(Hit { id: j, score });
                }
            }
        }
        Ok(graph)
    }

    fn query_all(
        &self,
        matrix: &[Unit<'_>],
        k: usize,
        ef: usize,
        check: &Check<'_>,
        progress: &mut Progress<'_>,
    ) -> Result<Graph> {
        let n = matrix.len();
        let mut output: Graph = vec![Vec::new(); n];
        let block = n.div_ceil(16);
        let workers = rayon::current_num_threads().min(32);
        for (b, rows) in output.chunks_mut(block).enumerate() {
            progress(
                0.6 + 0.4 * (b * block) as f32 / n as f32,
                "查找近似语义邻居",
            );
            let stride = rows.len().div_ceil(workers);
            rows.par_chunks_mut(stride).enumerate().try_for_each(
                |(part, chunk)| -> Result<()> {
                    let mut visits = Visits::new(n);
                    for (i, row) in chunk.iter_mut().enumerate() {
                        check()?;
                        let id = b * block + part * stride + i;
                        let q = matrix[id];
                        let mut entry = Hit {
                            id: self.entry,
                            score: q.similarity(matrix[self.entry]),
                        };
                        for layer in (1..self.nodes[self.entry].len()).rev() {
                            entry = self.greedy(matrix, q, entry, layer);
                        }
                        let hits = self.search_layer(matrix, q, entry, 0, ef, &mut visits);
                        *row = hits
                            .into_iter()
                            .filter(|hit| hit.id != id)
                            .take(k)
                            .collect();
                    }
                    Ok(())
                },
            )?;
        }
        Ok(output)
    }
}
