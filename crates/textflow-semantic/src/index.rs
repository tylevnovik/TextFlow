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
    pub id: u32,
    pub score: f32,
}
impl Hit {
    #[inline]
    pub fn index(self) -> usize {
        self.id as usize
    }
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

#[inline]
fn consider(heap: &mut Best, worst: &mut Hit, k: usize, id: usize, score: f32) {
    let hit = Hit {
        id: id as u32,
        score,
    };
    if (heap.len() < k || hit > *worst) && offer(heap, k, hit) && heap.len() == k {
        *worst = heap.peek().unwrap().0;
    }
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
    anyhow::ensure!(
        matrix.len() <= u32::MAX as usize,
        "语义索引文档数超出 u32 上限"
    );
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
            "layers":graph.upper[graph.entry].len()+1}),
        ))
    } else {
        Ok((
            exact(matrix, k, budget, check, progress)?,
            json!({"method":"exact","k":k,"approximate":false,"query_block":ROWS,"target_block":COLS}),
        ))
    }
}

const ROWS: usize = 32;
const COLS: usize = 64;
const _: () = assert!(COLS.is_multiple_of(2));

fn exact(
    matrix: &[Unit<'_>],
    k: usize,
    budget: &super::budget::Budget,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<Graph> {
    let n = matrix.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut graph: Graph = vec![Vec::new(); n];
    // Symmetric upper-triangle blocked evaluation with per-task local reduction:
    // compute each unordered pair (i, j) with i < j exactly once using 2x4 batched
    // dots that keep `dot()`'s exact 16-lane reduction order (bit-identical results),
    // merging directly into each task's private N-row heaps so memory scales as
    // O(workers * N * k) instead of O(N^2 * k / 64).
    if n <= 16_384 && n > COLS {
        let tile = COLS;
        let n_blocks = n.div_ceil(tile);
        let pair_count = n_blocks.div_ceil(2);
        let workers = rayon::current_num_threads().clamp(1, 32);
        let num_tasks = workers.min(pair_count).max(1);
        let extra = (num_tasks - 1)
            .saturating_mul(storage(n, k))
            .saturating_add(num_tasks.saturating_mul(n.saturating_mul(std::mem::size_of::<Hit>())));
        if let Ok(_workspace) = budget.reserve("精确近邻分块工作集", extra) {
            let task_heaps: Vec<Vec<Best>> = (0..num_tasks)
                .into_par_iter()
                .map(|task_id| -> Result<Vec<Best>> {
                    check()?;
                    let mut heaps: Vec<Best> = (0..n).map(|_| Best::with_capacity(k)).collect();
                    let mut worsts: Vec<Hit> = vec![
                        Hit {
                            id: u32::MAX,
                            score: f32::NEG_INFINITY,
                        };
                        n
                    ];
                    for p in (task_id..pair_count).step_by(num_tasks) {
                        check()?;
                        let mirror = n_blocks - 1 - p;
                        let pair = if mirror > p {
                            [Some(p), Some(mirror)]
                        } else {
                            [Some(p), None]
                        };
                        for bi in pair.into_iter().flatten() {
                            check()?;
                            let r0 = bi * tile;
                            let r1 = (r0 + tile).min(n);
                            for bj in bi..n_blocks {
                                check()?;
                                let c0 = bj * tile;
                                let c1 = (c0 + tile).min(n);
                                if bi == bj {
                                    let row_heaps = &mut heaps[r0..r1];
                                    let row_worsts = &mut worsts[r0..r1];
                                    for i in r0..r1 {
                                        let q = matrix[i];
                                        let li = i - r0;
                                        let (_, right_heaps) = row_heaps.split_at_mut(li);
                                        let (ri_heap, rest_heaps) =
                                            right_heaps.split_first_mut().unwrap();
                                        let (_, right_worsts) = row_worsts.split_at_mut(li);
                                        let (ri_worst, rest_worsts) =
                                            right_worsts.split_first_mut().unwrap();
                                        let tail = &matrix[(i + 1)..c1];
                                        let (t_pairs, t_rem) = tail.as_chunks::<2>();
                                        for (pi, &[ta, tb]) in t_pairs.iter().enumerate() {
                                            let (sa, sb) = q.similarity_2(ta, tb);
                                            for (sub, sim) in [(0, sa), (1, sb)] {
                                                let off = pi * 2 + sub;
                                                let j = i + 1 + off;
                                                let hi = Hit {
                                                    id: j as u32,
                                                    score: sim,
                                                };
                                                if ri_heap.len() < k || hi > *ri_worst {
                                                    offer(ri_heap, k, hi);
                                                    if ri_heap.len() == k {
                                                        *ri_worst = ri_heap.peek().unwrap().0;
                                                    }
                                                }
                                                let hj = Hit {
                                                    id: i as u32,
                                                    score: sim,
                                                };
                                                let ch = &mut rest_heaps[off];
                                                let cw = &mut rest_worsts[off];
                                                if ch.len() < k || hj > *cw {
                                                    offer(ch, k, hj);
                                                    if ch.len() == k {
                                                        *cw = ch.peek().unwrap().0;
                                                    }
                                                }
                                            }
                                        }
                                        if let Some(&target) = t_rem.first() {
                                            let off = t_pairs.len() * 2;
                                            let j = i + 1 + off;
                                            let sim = q.similarity(target);
                                            let hi = Hit {
                                                id: j as u32,
                                                score: sim,
                                            };
                                            if ri_heap.len() < k || hi > *ri_worst {
                                                offer(ri_heap, k, hi);
                                                if ri_heap.len() == k {
                                                    *ri_worst = ri_heap.peek().unwrap().0;
                                                }
                                            }
                                            let hj = Hit {
                                                id: i as u32,
                                                score: sim,
                                            };
                                            let ch = &mut rest_heaps[off];
                                            let cw = &mut rest_worsts[off];
                                            if ch.len() < k || hj > *cw {
                                                offer(ch, k, hj);
                                                if ch.len() == k {
                                                    *cw = ch.peek().unwrap().0;
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    let (left_h, right_h) = heaps.split_at_mut(c0);
                                    let (left_w, right_w) = worsts.split_at_mut(c0);
                                    let row_heaps = &mut left_h[r0..r1];
                                    let row_worsts = &mut left_w[r0..r1];
                                    let col_heaps = &mut right_h[..(c1 - c0)];
                                    let col_worsts = &mut right_w[..(c1 - c0)];
                                    let cols = &matrix[c0..c1];
                                    let (col_quads, col_rem) = cols.as_chunks::<4>();
                                    // The earlier block has COLS rows because a later block exists.
                                    for (pair, &[a, b]) in
                                        matrix[r0..r1].as_chunks::<2>().0.iter().enumerate()
                                    {
                                        let mut update = |li: usize, lj: usize, score: f32| {
                                            // Strict inequality preserves signed zeros, ties and ID order.
                                            if score < row_worsts[li].score
                                                && score < col_worsts[lj].score
                                            {
                                                return;
                                            }
                                            consider(
                                                &mut row_heaps[li],
                                                &mut row_worsts[li],
                                                k,
                                                c0 + lj,
                                                score,
                                            );
                                            consider(
                                                &mut col_heaps[lj],
                                                &mut col_worsts[lj],
                                                k,
                                                r0 + li,
                                                score,
                                            );
                                        };
                                        for (qi, &quad) in col_quads.iter().enumerate() {
                                            for (i, sims) in a.tile(b, quad).into_iter().enumerate()
                                            {
                                                for (t, score) in sims.into_iter().enumerate() {
                                                    update(2 * pair + i, 4 * qi + t, score);
                                                }
                                            }
                                        }
                                        for (t, &target) in col_rem.iter().enumerate() {
                                            let (sa, sb) = target.similarity_2(a, b);
                                            update(2 * pair, 4 * col_quads.len() + t, sa);
                                            update(2 * pair + 1, 4 * col_quads.len() + t, sb);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(heaps)
                })
                .collect::<Result<_>>()?;
            progress(0.8, "合并分块精确近邻结果");
            // Merge each row independently in parallel while preserving task order.
            let task_refs: &[Vec<Best>] = &task_heaps;
            graph.par_iter_mut().enumerate().for_each(|(i, slot)| {
                let mut dst = Best::with_capacity(k);
                for th in task_refs {
                    for rev in &th[i] {
                        offer(&mut dst, k, rev.0);
                    }
                }
                *slot = finish(dst);
            });
            progress(1.0, "分块计算文档近邻");
            return Ok(graph);
        }
    }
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
                    let (quads, rem) = targets.as_chunks::<4>();
                    for (row, heap) in heaps.iter_mut().enumerate() {
                        let q_id = row + start;
                        let query = matrix[q_id];
                        let mut worst = if heap.len() == k {
                            heap.peek().unwrap().0
                        } else {
                            Hit {
                                id: u32::MAX,
                                score: f32::NEG_INFINITY,
                            }
                        };
                        for (qi, quad) in quads.iter().enumerate() {
                            let sims = query.similarity_4(*quad);
                            let base = column * COLS + qi * 4;
                            for (t, &sim) in sims.iter().enumerate() {
                                let id = base + t;
                                if id != q_id {
                                    let hi = Hit {
                                        id: id as u32,
                                        score: sim,
                                    };
                                    if heap.len() < k || hi > worst {
                                        offer(heap, k, hi);
                                        if heap.len() == k {
                                            worst = heap.peek().unwrap().0;
                                        }
                                    }
                                }
                            }
                        }
                        let rem_base = column * COLS + quads.len() * 4;
                        for (t, target) in rem.iter().enumerate() {
                            let id = rem_base + t;
                            if id != q_id {
                                let hi = Hit {
                                    id: id as u32,
                                    score: query.similarity(*target),
                                };
                                if heap.len() < k || hi > worst {
                                    offer(heap, k, hi);
                                    if heap.len() == k {
                                        worst = heap.peek().unwrap().0;
                                    }
                                }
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

const BASE_LINKS: usize = 2 * M + 2;

// One allocation for all base lists. Upper layers are rare and retain
// their variable depth. The last two slots are only for connectivity.
#[derive(Clone)]
struct BaseLinks {
    items: [Hit; BASE_LINKS],
    len: usize,
}

impl BaseLinks {
    fn new() -> Self {
        Self {
            items: [Hit { id: 0, score: 0. }; BASE_LINKS],
            len: 0,
        }
    }

    fn push(&mut self, hit: Hit) {
        self.items[self.len] = hit;
        self.len += 1;
    }

    fn links(&self) -> &[Hit] {
        &self.items[..self.len]
    }
}

struct Hnsw {
    entry: usize,
    base: Vec<BaseLinks>,
    upper: Vec<Vec<Vec<Hit>>>,
}

impl Hnsw {
    fn links(&self, id: usize, level: usize) -> &[Hit] {
        if level == 0 {
            self.base[id].links()
        } else {
            &self.upper[id][level - 1]
        }
    }

    fn reverse(&mut self, id: usize, level: usize, hit: Hit) {
        let full = if level == 0 {
            let row = &mut self.base[id];
            if row.len < 2 * M {
                row.push(hit);
                return;
            }
            &mut row.items[..row.len]
        } else {
            let row = &mut self.upper[id][level - 1];
            if row.len() < M {
                row.push(hit);
                return;
            }
            &mut row[..]
        };
        if let Some(worst) = full.iter_mut().min()
            && hit > *worst
        {
            *worst = hit;
        }
    }
    fn greedy(&self, matrix: &[Unit<'_>], q: Unit<'_>, mut entry: Hit, level: usize) -> Hit {
        loop {
            let previous = entry;
            let links = self.links(previous.index(), level);
            let (pairs, rem) = links.as_chunks::<2>();
            for &[la, lb] in pairs {
                let (sa, sb) = q.similarity_2(matrix[la.index()], matrix[lb.index()]);
                entry = entry.max(Hit {
                    id: la.id,
                    score: sa,
                });
                entry = entry.max(Hit {
                    id: lb.id,
                    score: sb,
                });
            }
            if let Some(&link) = rem.first() {
                let next = Hit {
                    id: link.id,
                    score: q.similarity(matrix[link.index()]),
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
        visits.first(entry.index());
        let mut nearest = Best::with_capacity(ef);
        let mut work = BinaryHeap::with_capacity(ef);
        nearest.push(Reverse(entry));
        work.push(entry);
        let mut fresh_ids = [0u32; BASE_LINKS];
        while let Some(head) = work.pop() {
            if nearest.len() == ef && nearest.peek().is_some_and(|h| h.0 > head) {
                break;
            }
            let mut worst = if nearest.len() == ef {
                Some(nearest.peek().unwrap().0)
            } else {
                None
            };
            let mut len = 0;
            for link in self.links(head.index(), level) {
                if visits.first(link.index()) {
                    fresh_ids[len] = link.id;
                    len += 1;
                }
            }
            let mut visit = |id, score| {
                let item = Hit { id, score };
                if worst.is_none_or(|w| item > w) && offer(&mut nearest, ef, item) {
                    work.push(item);
                    if nearest.len() == ef {
                        worst = Some(nearest.peek().unwrap().0);
                    }
                }
            };
            let (quads, rem) = fresh_ids[..len].as_chunks::<4>();
            for &ids in quads {
                let scores = q.similarity_4(ids.map(|id| matrix[id as usize]));
                for (id, score) in ids.into_iter().zip(scores) {
                    visit(id, score);
                }
            }
            let (pairs, last) = rem.as_chunks::<2>();
            for &[a, b] in pairs {
                let (sa, sb) = q.similarity_2(matrix[a as usize], matrix[b as usize]);
                visit(a, sa);
                visit(b, sb);
            }
            if let Some(&id) = last.first() {
                visit(id, q.similarity(matrix[id as usize]));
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
            let cand = matrix[hit.index()];
            if kept
                .iter()
                .any(|v| cand.similarity(matrix[v.index()]) > hit.score)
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

    fn plan_insert(
        &self,
        matrix: &[Unit<'_>],
        id: usize,
        height: usize,
        visits: &mut Visits,
    ) -> Vec<Vec<Hit>> {
        let max_level = self.upper[self.entry].len();
        let q = matrix[id];
        let mut entry = Hit {
            id: self.entry as u32,
            score: q.similarity(matrix[self.entry]),
        };
        for layer in ((height + 1)..=max_level).rev() {
            entry = self.greedy(matrix, q, entry, layer);
        }
        let mut planned = vec![Vec::new(); height + 1];
        for level in (0..=max_level.min(height)).rev() {
            let nearest = self.search_layer(matrix, q, entry, level, EF_BUILD, visits);
            entry = nearest[0];
            planned[level] = Self::diverse(matrix, &nearest);
        }
        planned
    }

    fn apply_insert(&mut self, id: usize, height: usize, planned: Vec<Vec<Hit>>) {
        let max_level = self.upper[self.entry].len();
        self.upper[id] = vec![Vec::new(); height];
        for (level, links) in planned.into_iter().enumerate().take(max_level + 1) {
            for link in &links {
                self.reverse(
                    link.index(),
                    level,
                    Hit {
                        id: id as u32,
                        score: link.score,
                    },
                );
            }
            if level == 0 {
                for link in links {
                    self.base[id].push(link);
                }
            } else {
                self.upper[id][level - 1] = links;
            }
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
        let heights: Vec<usize> = (0..n)
            .map(|i| {
                if i == 0 {
                    0
                } else {
                    let mut h = 0;
                    while h < 12 && random.index(M) == 0 {
                        h += 1;
                    }
                    h
                }
            })
            .collect();
        let mut graph = Self {
            entry: order[0],
            base: vec![BaseLinks::new(); n],
            upper: vec![Vec::new(); n],
        };
        let mut visits = Visits::new(n);
        let every = n.div_ceil(80);
        let seq_end = n.min(128);
        for i in 1..seq_end {
            check()?;
            if i % every == 0 {
                progress(0.6 * i as f32 / n as f32, "构建分层近邻索引");
            }
            let id = order[i];
            let h = heights[i];
            let planned = graph.plan_insert(matrix, id, h, &mut visits);
            graph.apply_insert(id, h, planned);
        }
        // Deterministic batched parallel HNSW build: compute all neighbors
        // for a 64-node batch against the frozen pre-batch snapshot, then
        // apply edges & pruning in exact ascending order (1T == NT bit-identical).
        const BATCH: usize = 64;
        let use_par = rayon::current_num_threads() > 1;
        let mut start = seq_end;
        while start < n {
            check()?;
            let end = (start + BATCH).min(n);
            progress(0.6 * start as f32 / n as f32, "构建分层近邻索引");
            let planned_batch: Vec<Vec<Vec<Hit>>> = if use_par {
                let g_ref = &graph;
                (start..end)
                    .into_par_iter()
                    .map_init(
                        || Visits::new(n),
                        |v, i| -> Result<Vec<Vec<Hit>>> {
                            check()?;
                            Ok(g_ref.plan_insert(matrix, order[i], heights[i], v))
                        },
                    )
                    .collect::<Result<_>>()?
            } else {
                (start..end)
                    .map(|i| -> Result<Vec<Vec<Hit>>> {
                        check()?;
                        Ok(graph.plan_insert(matrix, order[i], heights[i], &mut visits))
                    })
                    .collect::<Result<_>>()?
            };
            for (i, planned) in (start..end).zip(planned_batch) {
                graph.apply_insert(order[i], heights[i], planned);
            }
            start = end;
        }
        // Aggressive reverse pruning in identical or highly skewed data can
        // isolate an insertion. Reserve two extra links per item at level 0
        // for connectivity in the deterministic insertion order.
        for pair in order.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let score = matrix[a].similarity(matrix[b]);
            for (i, j) in [(a, b), (b, a)] {
                let ju = j as u32;
                if !graph.base[i].links().iter().any(|v| v.id == ju) {
                    graph.base[i].push(Hit { id: ju, score });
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
                        let id_u = id as u32;
                        let q = matrix[id];
                        let mut entry = Hit {
                            id: self.entry as u32,
                            score: q.similarity(matrix[self.entry]),
                        };
                        for layer in (1..=self.upper[self.entry].len()).rev() {
                            entry = self.greedy(matrix, q, entry, layer);
                        }
                        let hits = self.search_layer(matrix, q, entry, 0, ef, &mut visits);
                        *row = hits
                            .into_iter()
                            .filter(|hit| hit.id != id_u)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{Budget, with_host_budget};

    fn make_vectors(n: usize, dim: usize) -> Vec<Vec<f32>> {
        let mut rng = Sequence::new(0x1234_5678);
        (0..n)
            .map(|_| (0..dim).map(|_| (rng.uniform() - 0.5) as f32).collect())
            .collect()
    }

    fn graphs_eq(a: &Graph, b: &Graph) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(ra, rb)| {
                ra.len() == rb.len()
                    && ra
                        .iter()
                        .zip(rb)
                        .all(|(ha, hb)| ha.id == hb.id && ha.score.to_bits() == hb.score.to_bits())
            })
    }

    #[test]
    fn exact_local_reduction_matches_single_thread_and_tight_budget_fallback() -> Result<()> {
        let n = 323;
        let k = 12;
        let vecs = make_vectors(n, 80);
        let units: Vec<Unit<'_>> = vecs.iter().map(|v| Unit::new(v, "vec").unwrap()).collect();
        let check = || Ok(());
        let mut noop = |_, _| {};

        let one_thread = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()?
            .install(|| {
                let budget = Budget::new()?;
                exact(&units, k, &budget, &check, &mut noop)
            })?;
        let multi_thread = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()?
            .install(|| {
                let budget = Budget::new()?;
                exact(&units, k, &budget, &check, &mut noop)
            })?;
        let fallback = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()?
            .install(|| {
                let tight = with_host_budget(Some(0), Budget::new)?;
                exact(&units, k, &tight, &check, &mut noop)
            })?;

        assert!(graphs_eq(&one_thread, &multi_thread));
        assert!(graphs_eq(&one_thread, &fallback));
        Ok(())
    }

    #[test]
    fn base_links_keep_connectivity_and_tied_order_across_batches() -> Result<()> {
        for vecs in [vec![vec![1.; 65]; 195], make_vectors(195, 65)] {
            let units: Vec<_> = vecs
                .iter()
                .map(|v| Unit::new(v, "row"))
                .collect::<Result<_>>()?;
            let run = |threads| -> Result<Graph> {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()?
                    .install(|| {
                        let g = Hnsw::build(&units, &|| Ok(()), &mut |_, _| {})?;
                        let mut seen = vec![false; units.len()];
                        let mut work = vec![g.entry];
                        while let Some(i) = work.pop() {
                            if !seen[i] {
                                seen[i] = true;
                                let links = g.links(i, 0);
                                assert!(links.len() <= BASE_LINKS);
                                work.extend(links.iter().map(|h| h.index()));
                            }
                        }
                        assert!(seen.into_iter().all(|s| s));
                        g.query_all(&units, 10, 96, &|| Ok(()), &mut |_, _| {})
                    })
            };
            let graph = run(1)?;
            assert!(graphs_eq(&graph, &run(4)?));
            for (i, row) in graph.iter().enumerate() {
                assert_eq!(row.len(), 10);
                assert!(row.iter().all(|hit| hit.index() != i));
                assert!(row.windows(2).all(|pair| pair[0] > pair[1]));
            }
        }
        Ok(())
    }
}
