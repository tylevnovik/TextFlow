//! Weighted Brandes centrality, with optional reciprocal strength as distance. A worker uses
//! O(V) distance and dependency scratch plus a frontier. It reconstructs
//! predecessors from the shared adjacency lists in reverse distance order.
use super::{Graph, Real, round};
use crate::tuning::PathDistance;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};
use textflow_kernels::runtime;

pub(super) fn page_rank(adj: &[Vec<(usize, f64)>]) -> Vec<f64> {
    pagerank_with(adj, 0.85, 200)
}
fn pagerank_with(adj: &[Vec<(usize, f64)>], damping: f64, iterations: usize) -> Vec<f64> {
    let restart = if damping == 0.85 { 0.15 } else { 1. - damping };
    let n = adj.len();
    if n == 0 {
        return vec![];
    }
    let inv_strength = adj
        .iter()
        .map(|edges| {
            let s = edges.iter().map(|&(_, w)| w).sum::<f64>();
            if s == 0. { 0. } else { damping / s }
        })
        .collect::<Vec<_>>();
    let mut rank = vec![1. / (n as f64); n];
    let mut next = vec![0.; n];
    for _ in 0..iterations {
        let missing = inv_strength
            .iter()
            .zip(&rank)
            .filter(|&(&inv, _)| inv == 0.)
            .map(|(_, &r)| r)
            .sum::<f64>();
        next.fill((restart + damping * missing) / (n as f64));
        for (u, edges) in adj.iter().enumerate() {
            let inv = inv_strength[u];
            if inv == 0. {
                continue;
            }
            let transfer = inv * rank[u];
            for &(v, w) in edges {
                next[v] += transfer * w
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum Distance {
    Raw,
    Steps,
    Inverse,
}
impl Distance {
    fn resolve(cfg: &crate::AnalysisTuning) -> Self {
        if cfg.unweighted_paths {
            Self::Steps
        } else if cfg.path_distance == PathDistance::Inverse {
            Self::Inverse
        } else {
            Self::Raw
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Steps => "steps",
            Self::Inverse => "inverse",
        }
    }
    fn length(self, w: f64) -> f64 {
        match self {
            Self::Raw => w,
            Self::Steps => 1.,
            Self::Inverse => w.recip(),
        }
    }
}

fn equal_length(a: f64, b: f64) -> bool {
    a == b || (a.is_finite() && b.is_finite() && (a - b).abs() <= 16. * f64::EPSILON * a.max(b))
}

struct Csr {
    offsets: Vec<usize>,
    nbrs: Vec<u32>,
    eff_len: Vec<f64>,
}
impl Csr {
    fn from_graph(g: &Graph<'_>, mode: Distance) -> Self {
        let n = g.adj.len();
        let total: usize = g.adj.iter().map(Vec::len).sum();
        let mut offsets = Vec::with_capacity(n + 1);
        let mut nbrs = Vec::with_capacity(total);
        let mut eff_len = Vec::with_capacity(if mode == Distance::Steps { 0 } else { total });
        offsets.push(0);
        for edges in &g.adj {
            for &(v, w) in edges {
                nbrs.push(v as u32);
                if mode != Distance::Steps {
                    eff_len.push(mode.length(w));
                }
            }
            offsets.push(nbrs.len());
        }
        Self {
            offsets,
            nbrs,
            eff_len,
        }
    }
}

/// Reuse the same shortest path calculation for Brandes and the audit
/// example. Equal-cost paths all count; the example keeps the first one.
struct Dijkstra {
    order: Vec<u32>,
    length: Vec<f64>,
    prev: Vec<usize>,
    paths: Vec<f64>,
    heap: BinaryHeap<Reverse<(Real, u32)>>,
}
impl Dijkstra {
    fn new(n: usize) -> Self {
        Self {
            order: Vec::with_capacity(n),
            length: vec![f64::INFINITY; n],
            prev: vec![usize::MAX; n],
            paths: vec![0.; n],
            heap: BinaryHeap::new(),
        }
    }
    fn solve(&mut self, csr: &Csr, source: usize) {
        for &u in &self.order {
            let ui = u as usize;
            self.length[ui] = f64::INFINITY;
            self.paths[ui] = 0.;
        }
        self.order.clear();
        self.length[source] = 0.;
        self.paths[source] = 1.;
        self.heap.push(Reverse((Real(0.), source as u32)));
        while let Some(Reverse((Real(dist), u))) = self.heap.pop() {
            let ui = u as usize;
            if dist != self.length[ui] {
                continue;
            }
            self.order.push(u);
            let pu = self.paths[ui];
            let start = csr.offsets[ui];
            let end = csr.offsets[ui + 1];
            let is_steps = csr.eff_len.is_empty();
            for e in start..end {
                let vi = csr.nbrs[e] as usize;
                let cur = self.length[vi];
                if dist >= cur {
                    continue;
                }
                let d = dist + if is_steps { 1. } else { csr.eff_len[e] };
                if cur == f64::INFINITY || d < cur && !equal_length(d, cur) {
                    self.length[vi] = d;
                    self.paths[vi] = pu;
                    self.prev[vi] = ui;
                    self.heap.push(Reverse((Real(d), vi as u32)));
                } else if equal_length(d, cur) {
                    self.paths[vi] += pu;
                    if self.paths[vi] > 1e270 {
                        for p in &mut self.paths {
                            *p *= 1e-100;
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn audit(g: &Graph<'_>, cfg: &crate::AnalysisTuning) -> Value {
    let mode = Distance::resolve(cfg);
    let mut info = json!({"path_distance":mode.key(),
        "closeness_distance":if mode==Distance::Inverse {"inverse"} else {"steps"},
        "zero_weight_policy":"skip"});
    if let Some(&(a, b, w)) = g.edges.first()
        && !g.control.should_abort_work()
    {
        let csr = Csr::from_graph(g, mode);
        let mut work = Dijkstra::new(g.terms.len());
        work.solve(&csr, a);
        let mut at = b;
        let mut example = vec![g.terms[b]];
        while at != a {
            at = work.prev[at];
            if at == usize::MAX {
                return info;
            }
            example.push(g.terms[at]);
        }
        example.reverse();
        info["sample_path"] = json!(example);
        info["sample_weight"] = super::weight(w);
        info["sample_distance"] = json!(work.length[b]);
        info["sample_direct_distance"] = json!(mode.length(w));
    }
    info
}

fn sources(
    csr: &Csr,
    range: Range<usize>,
    mode: Distance,
    control: &crate::RunControl,
) -> Centrality {
    let n = csr.offsets.len() - 1;
    let mut between = vec![0.; n];
    let mut close = Vec::with_capacity(range.len());
    let mut order = Vec::<u32>::with_capacity(n);
    let mut distance = vec![u32::MAX; n];
    let mut paths = vec![0f64; n];
    let mut dep = vec![0f64; n];
    let mut work = Dijkstra::new(if mode == Distance::Steps { 0 } else { n });
    for source in range {
        if control.should_abort_work() {
            break;
        }
        if mode == Distance::Steps {
            order.clear();
            order.push(source as u32);
            distance[source] = 0;
            paths[source] = 1.;
            let mut idx = 0;
            let mut sum = 0u64;
            while idx < order.len() {
                let ui = order[idx] as usize;
                idx += 1;
                let d_next = distance[ui] + 1;
                let pu = paths[ui];
                for &v in &csr.nbrs[csr.offsets[ui]..csr.offsets[ui + 1]] {
                    let vi = v as usize;
                    if distance[vi] == u32::MAX {
                        distance[vi] = d_next;
                        sum += d_next as u64;
                        paths[vi] = pu;
                        order.push(v);
                    } else if distance[vi] == d_next {
                        paths[vi] += pu;
                        if paths[vi] > 1e270 {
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
                let ui = u as usize;
                if ui == source {
                    continue;
                }
                between[ui] += dep[ui];
                let scale = (1. + dep[ui]) / paths[ui].max(f64::MIN_POSITIVE);
                let prev_d = distance[ui] - 1;
                for &v in &csr.nbrs[csr.offsets[ui]..csr.offsets[ui + 1]] {
                    let vi = v as usize;
                    if distance[vi] == prev_d {
                        dep[vi] += scale * paths[vi];
                    }
                }
            }
            for &u in &order {
                let ui = u as usize;
                distance[ui] = u32::MAX;
                paths[ui] = 0.;
                dep[ui] = 0.;
            }
            continue;
        }
        work.solve(csr, source);
        if mode == Distance::Raw {
            order.clear();
            order.push(source as u32);
            distance[source] = 0;
            let mut idx = 0;
            let mut sum = 0u64;
            while idx < order.len() {
                let ui = order[idx] as usize;
                idx += 1;
                let d_next = distance[ui] + 1;
                for &v in &csr.nbrs[csr.offsets[ui]..csr.offsets[ui + 1]] {
                    let vi = v as usize;
                    if distance[vi] == u32::MAX {
                        distance[vi] = d_next;
                        sum += d_next as u64;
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
            for &u in &order {
                distance[u as usize] = u32::MAX;
            }
        } else {
            let reached = (work.order.len() - 1) as f64;
            let sum = work
                .order
                .iter()
                .map(|&u| work.length[u as usize])
                .sum::<f64>();
            close.push(if sum > 0. {
                reached / sum * reached / (n - 1) as f64
            } else {
                0.
            });
        }
        for &u in work.order.iter().rev() {
            let ui = u as usize;
            if ui == source {
                continue;
            }
            between[ui] += dep[ui];
            let scale = (1. + dep[ui]) / work.paths[ui].max(f64::MIN_POSITIVE);
            let lu = work.length[ui];
            for e in csr.offsets[ui]..csr.offsets[ui + 1] {
                let vi = csr.nbrs[e] as usize;
                let lv = work.length[vi];
                if lv < lu && equal_length(lv + csr.eff_len[e], lu) {
                    dep[vi] += scale * work.paths[vi];
                }
            }
        }
        for &u in &work.order {
            dep[u as usize] = 0.;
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
    let block = n.div_ceil(32).max(16);
    let work = (0..n)
        .step_by(block)
        .map(|i| i..(i + block).min(n))
        .collect::<Vec<_>>();
    // Fixed boundaries keep the summation order independent of the CPU budget.
    let mode = Distance::resolve(cfg);
    let effective = if g.edges.iter().all(|e| e.2 == 1.) {
        Distance::Steps
    } else {
        mode
    };
    let csr = Csr::from_graph(g, effective);
    let chunks: Vec<_> = if runtime::threads() > 1 && work.len() > 1 {
        runtime::install(|| {
            work.into_par_iter()
                .map(|range| sources(&csr, range, effective, &g.control))
                .collect()
        })
    } else {
        work.into_iter()
            .map(|range| sources(&csr, range, effective, &g.control))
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
                "betweenness":round(betweenness[i]*norm),"closeness":round(closeness[i]),
                "path_distance":mode.key()
            })
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reciprocal_strength_changes_real_paths_but_not_pagerank() {
        let g = Graph::from_edges(&[("A", "B", 10), ("A", "C", 1), ("C", "B", 1)]);
        let mut cfg = crate::AnalysisTuning::default();
        let raw = metrics(&g, &cfg);
        assert_eq!(raw[2]["betweenness"], 1.);
        assert_eq!(audit(&g, &cfg)["sample_path"], json!(["A", "C", "B"]));
        cfg.path_distance = PathDistance::Inverse;
        let inverse = metrics(&g, &cfg);
        assert_eq!(inverse[2]["betweenness"], 0.);
        assert_eq!(inverse[0]["pagerank"], raw[0]["pagerank"]);
        assert_eq!(inverse[0]["closeness"], 1.818182);
        let details = audit(&g, &cfg);
        assert_eq!(details["sample_path"], json!(["A", "B"]));
        assert_eq!(details["sample_distance"], 0.1);
        cfg.unweighted_paths = true;
        assert_eq!(audit(&g, &cfg)["sample_distance"], 1.);
    }
    #[test]
    fn decimal_weights_keep_all_equal_paths() {
        let g = Graph::from_weights(&[("A", "B", 0.1), ("B", "C", 0.2), ("A", "C", 0.3)]);
        assert_eq!(metrics(&g, &Default::default())[1]["betweenness"], 0.5);
    }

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
        let csr_steps = Csr::from_graph(&g, Distance::Steps);
        let csr_raw = Csr::from_graph(&g, Distance::Raw);
        let r_bfs = sources(&csr_steps, 0..g.terms.len(), Distance::Steps, &g.control);
        let r_dij = sources(&csr_raw, 0..g.terms.len(), Distance::Raw, &g.control);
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
