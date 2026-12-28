//! Exact weighted Brandes centrality and unweighted closeness. A worker uses
//! O(V) distance and dependency scratch plus a frontier. It reconstructs
//! predecessors from the shared adjacency lists in reverse distance order.
use super::{Graph, round};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};
use textflow_kernels::runtime;

pub(super) fn page_rank(adj: &[Vec<(usize, usize)>]) -> Vec<f64> {
    pagerank_with(adj, 0.85, 200)
}
fn pagerank_with(adj: &[Vec<(usize, usize)>], damping: f64, iterations: usize) -> Vec<f64> {
    let restart = if damping == 0.85 { 0.15 } else { 1. - damping };
    let n = adj.len();
    if n == 0 {
        return vec![];
    }
    let strength = adj
        .iter()
        .map(|edges| edges.iter().map(|&(_, w)| w as f64).sum::<f64>())
        .collect::<Vec<_>>();
    let mut rank = vec![1. / (n as f64); n];
    let mut next = vec![0.; n];
    for _ in 0..iterations {
        let missing = strength
            .iter()
            .zip(&rank)
            .filter(|&(&s, _)| s == 0.)
            .map(|(_, &r)| r)
            .sum::<f64>();
        next.fill((restart + damping * missing) / (n as f64));
        for (u, edges) in adj.iter().enumerate() {
            if strength[u] == 0. {
                continue;
            }
            let transfer = damping * rank[u] / strength[u];
            for &(v, w) in edges {
                next[v] += transfer * w as f64
            }
        }
        let delta = rank
            .iter()
            .zip(&next)
            .map(|(a, b)| (a - b).abs())
            .sum::<f64>();
        std::mem::swap(&mut rank, &mut next);
        if delta < n as f64 * 1e-6 {
            break;
        }
    }
    rank
}

struct Centrality {
    between: Vec<f64>,
    close: Vec<f64>,
}
fn sources(g: &Graph<'_>, range: Range<usize>, unweighted: bool) -> Centrality {
    let n = g.adj.len();
    let mut between = vec![0.; n];
    let mut close = vec![];
    let mut order = Vec::with_capacity(n);
    let mut distance = vec![usize::MAX; n];
    let mut paths = vec![0f64; n];
    let mut dep = vec![0f64; n];
    let mut frontier = BinaryHeap::new();
    for source in range {
        if g.control.should_abort_work() {
            break;
        }
        if unweighted {
            // Single-pass BFS computes distance, closeness, shortest-path counts,
            // and reverse traversal order simultaneously (eliminates Dijkstra + heap).
            order.clear();
            order.push(source);
            distance[source] = 0;
            paths[source] = 1.;
            let mut idx = 0;
            let mut sum = 0usize;
            while idx < order.len() {
                let u = order[idx];
                idx += 1;
                let du = distance[u];
                let d_next = du + 1;
                let pu = paths[u];
                for &(v, _) in &g.adj[u] {
                    if distance[v] == usize::MAX {
                        distance[v] = d_next;
                        sum += d_next;
                        paths[v] = pu;
                        order.push(v);
                    } else if distance[v] == d_next {
                        paths[v] += pu;
                        if paths[v] > 1e270 {
                            for p in &mut paths {
                                *p *= 1e-100;
                            }
                        }
                    }
                }
            }
            let reached = order.len() - 1;
            close.push(if sum > 0 {
                reached as f64 / sum as f64 * reached as f64 / (n - 1) as f64
            } else {
                0.
            });
            for &u in order.iter().rev() {
                if u == source {
                    continue;
                }
                between[u] += dep[u];
                let scale = (1. + dep[u]) / paths[u].max(f64::MIN_POSITIVE);
                let prev_d = distance[u] - 1;
                for &(v, _) in &g.adj[u] {
                    if distance[v] == prev_d {
                        dep[v] += scale * paths[v];
                    }
                }
            }
            for &u in &order {
                distance[u] = usize::MAX;
                paths[u] = 0.;
                dep[u] = 0.;
            }
            continue;
        }
        order.clear();
        order.push(source);
        distance[source] = 0;
        let mut idx = 0;
        let mut sum = 0usize;
        while idx < order.len() {
            let u = order[idx];
            idx += 1;
            for &(v, _) in &g.adj[u] {
                if distance[v] == usize::MAX {
                    distance[v] = distance[u] + 1;
                    sum += distance[v];
                    order.push(v);
                }
            }
        }
        let reached = order.len() - 1;
        close.push(if sum > 0 {
            reached as f64 / sum as f64 * reached as f64 / (n - 1) as f64
        } else {
            0.
        });
        // Positive integer edge weights are distances in legacy workflows.
        // Log-space path multiplicities are only needed for exceptionally
        // deep graphs. Rescale uniformly if ordinary counters approach f64::MAX.
        for &u in &order {
            distance[u] = usize::MAX;
            paths[u] = 0.;
            dep[u] = 0.;
        }
        order.clear();
        distance[source] = 0;
        paths[source] = 1.;
        frontier.push(Reverse((0, source)));
        while let Some(Reverse((dist, u))) = frontier.pop() {
            if dist != distance[u] {
                continue;
            }
            order.push(u);
            for &(v, w) in &g.adj[u] {
                let d = dist.saturating_add(w);
                if d < distance[v] {
                    distance[v] = d;
                    paths[v] = paths[u];
                    frontier.push(Reverse((d, v)));
                } else if d == distance[v] {
                    paths[v] += paths[u];
                    if paths[v] > 1e270 {
                        for p in &mut paths {
                            *p *= 1e-100;
                        }
                    }
                }
            }
        }
        for &u in order.iter().rev() {
            if u == source {
                continue;
            }
            between[u] += dep[u];
            let scale = (1. + dep[u]) / paths[u].max(f64::MIN_POSITIVE);
            for &(v, w) in &g.adj[u] {
                if distance[v].saturating_add(w) == distance[u] {
                    dep[v] += scale * paths[v];
                }
            }
        }
        for &u in &order {
            distance[u] = usize::MAX;
        }
    }
    Centrality { between, close }
}

pub(super) fn metrics(g: &Graph<'_>, cfg: &crate::AnalysisTuning) -> Vec<Value> {
    let n = g.terms.len();
    if n == 0 {
        return vec![];
    }
    let page = pagerank_with(&g.adj, cfg.pagerank_damping, cfg.pagerank_iterations);
    let block = n.div_ceil(16).max(32);
    let work = (0..n)
        .step_by(block)
        .map(|i| i..(i + block).min(n))
        .collect::<Vec<_>>();
    // Fixed boundaries keep the summation order independent of the CPU budget.
    let effective_unweighted = cfg.unweighted_paths || g.edges.iter().all(|e| e.2 == 1);
    let chunks: Vec<_> = if runtime::threads() > 1 && work.len() > 1 {
        runtime::install(|| {
            work.into_par_iter()
                .map(|range| sources(g, range, effective_unweighted))
                .collect()
        })
    } else {
        work.into_iter()
            .map(|range| sources(g, range, effective_unweighted))
            .collect()
    };
    if g.control.should_abort_work() {
        return vec![];
    }
    let mut betweenness = vec![0.; n];
    let mut closeness = Vec::with_capacity(n);
    for part in chunks {
        for (v, x) in betweenness.iter_mut().zip(part.between) {
            *v += x
        }
        closeness.extend(part.close)
    }
    let norm = if n > 2 {
        1. / ((n - 1) as f64 * (n - 2) as f64)
    } else {
        0.
    };
    g.terms
        .iter()
        .enumerate()
        .map(|(i, term)| {
            json!({
                "term":term,"degree":g.adj[i].len(),"pagerank":round(page[i]),
                "betweenness":round(betweenness[i]*norm),"closeness":round(closeness[i])
            })
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weighted_paths_multiplicity_and_disconnected_components() {
        let g = Graph::from_edges(&[("a", "b", 1), ("b", "c", 1), ("a", "c", 2), ("d", "e", 2)]);
        let rows = metrics(&g, &Default::default());
        assert_eq!(rows[1]["betweenness"], 0.083333);
        assert_eq!(rows[1]["closeness"], 0.5);
        assert_eq!(rows[4]["closeness"], 0.25);
        assert!(
            (rows
                .iter()
                .map(|r| r["pagerank"].as_f64().unwrap())
                .sum::<f64>()
                - 1.)
                .abs()
                < 3e-6
        );
    }

    #[test]
    fn unweighted_single_pass_bfs_matches_weighted_unit_edges() {
        // Diamond with equal shortest paths + disconnected component + isolated node.
        let g = Graph::from_edges(&[
            ("a", "b", 1),
            ("a", "c", 1),
            ("b", "d", 1),
            ("c", "d", 1),
            ("d", "e", 1),
            ("e", "f", 1),
            ("g", "h", 1),
            ("h", "i", 1),
            ("g", "i", 1),
        ]);
        let mut out_bfs = vec![0.; g.terms.len()];
        let mut out_dij = vec![0.; g.terms.len()];
        let r_bfs = sources(&g, 0..g.terms.len(), true);
        let r_dij = sources(&g, 0..g.terms.len(), false);
        assert_eq!(r_bfs.close, r_dij.close);
        for (a, b) in out_bfs.iter_mut().zip(r_bfs.between) {
            *a += b;
        }
        for (a, b) in out_dij.iter_mut().zip(r_dij.between) {
            *a += b;
        }
        for (a, b) in out_bfs.iter().zip(&out_dij) {
            assert!((a - b).abs() < 1e-12, "bfs={a} dij={b}");
        }
    }
}
