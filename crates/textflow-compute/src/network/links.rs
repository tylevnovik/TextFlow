//! Neighborhood similarity on nonedges. Only two-hop candidates can have positive scores.
//! Each contiguous range keeps a bounded heap. Zero scores are filled in
//! lexicographic order only when the positive candidates don't fill top K.
use super::Graph;
use foldhash::HashSet;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap};
use textflow_kernels::runtime;

type Pair = (Reverse<u32>, usize, usize);
type Top = BinaryHeap<Pair>;
fn offer(top: &mut Top, k: usize, candidate: Pair) {
    if top.len() < k {
        top.push(candidate)
    } else if let Some(mut last) = top.peek_mut()
        && candidate < *last
    {
        *last = candidate
    }
}

fn search(
    g: &Graph<'_>,
    indices: impl Iterator<Item = usize>,
    k: usize,
    cfg: &crate::AnalysisTuning,
) -> Top {
    let mut top = Top::new();
    let mut counts = vec![0u32; g.terms.len()];
    let mut touched = Vec::new();
    for i in indices {
        if g.control.should_abort_work() {
            return Top::new();
        }
        for &(v, _) in &g.adj[i] {
            counts[v] = u32::MAX;
        }
        for &(v, _) in &g.adj[i] {
            for &(j, _) in g.adj[v].iter().rev() {
                if j <= i {
                    break;
                }
                if counts[j] == u32::MAX {
                    continue;
                }
                if counts[j] == 0 {
                    touched.push(j)
                }
                counts[j] += 1;
            }
        }
        for j in touched.drain(..) {
            let n = std::mem::take(&mut counts[j]) as usize;
            if n < cfg.link_min_common {
                continue;
            }
            let (a, b) = (g.adj[i].len(), g.adj[j].len());
            let value = match cfg.link_metric {
                crate::tuning::LinkMetric::Jaccard => n as f64 / (a + b - n) as f64,
                crate::tuning::LinkMetric::Dice => 2. * n as f64 / (a + b) as f64,
                crate::tuning::LinkMetric::Overlap => n as f64 / a.min(b) as f64,
            };
            let score = (value * 1e6).round_ties_even() as u32;
            offer(&mut top, k, (Reverse(score), i, j));
        }
        for &(v, _) in &g.adj[i] {
            counts[v] = 0;
        }
    }
    top
}
pub(super) fn predict(g: &Graph<'_>, k: usize, cfg: &crate::AnalysisTuning) -> Vec<Value> {
    let n = g.terms.len();
    if k == 0 || n < 2 {
        return vec![];
    }
    let mut top = if n >= 256 && runtime::threads() > 1 && k <= 8192 {
        let stripes = 16usize;
        runtime::install(|| {
            (0..stripes)
                .into_par_iter()
                .map(|s| search(g, (s..n).step_by(stripes), k, cfg))
                .reduce(Top::new, |mut a, b| {
                    for v in b {
                        offer(&mut a, k, v)
                    }
                    a
                })
        })
    } else {
        search(g, 0..n, k, cfg)
    };
    if g.control.should_abort_work() {
        return vec![];
    }
    if cfg.link_min_common == 0 && top.len() < k {
        let seen = top.iter().map(|&(_, i, j)| (i, j)).collect::<HashSet<_>>();
        'pairs: for (i, edges) in g.adj.iter().enumerate() {
            if g.control.should_abort_work() {
                return vec![];
            }
            for j in (i + 1)..n {
                if !seen.contains(&(i, j)) && edges.binary_search_by_key(&j, |p| p.0).is_err() {
                    top.push((Reverse(0), i, j));
                    if top.len() == k {
                        break 'pairs;
                    }
                }
            }
        }
    }
    top.into_sorted_vec().into_iter().map(|(Reverse(v),i,j)|json!({"term_a":g.terms[i],"term_b":g.terms[j],"score":v as f64/1e6})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_against_all_non_edges() {
        for n in [11usize, 47, 275] {
            let labels = (0..n).map(|i| format!("t{i:04}")).collect::<Vec<_>>();
            let mut pairs = vec![];
            for i in 0..n {
                for j in i + 1..n {
                    if (i * 47 + j * 13 + i * j) % 19 < 3 {
                        pairs.push((labels[i].as_str(), labels[j].as_str(), 1))
                    }
                }
            }
            let g = Graph::from_edges(&pairs);
            let mut expected = vec![];
            let sets = g
                .adj
                .iter()
                .map(|a| a.iter().map(|v| v.0).collect::<HashSet<_>>())
                .collect::<Vec<_>>();
            for (i, l) in sets.iter().enumerate() {
                for (j, r) in sets.iter().enumerate().skip(i + 1) {
                    if !l.contains(&j) {
                        let score = l.intersection(r).count() as f64 / l.union(r).count() as f64;
                        expected.push((Reverse((score * 1e6).round_ties_even() as u32), i, j))
                    }
                }
            }
            expected.sort_unstable();
            let got = predict(&g, 180, &Default::default());
            assert_eq!(got.len(), 180.min(expected.len()));
            for ((Reverse(s), i, j), v) in expected.into_iter().zip(got) {
                assert_eq!(
                    v,
                    json!({"term_a":g.terms[i],"term_b":g.terms[j],"score":s as f64/1e6})
                );
            }
        }
    }
    #[test]
    fn missing_links_ties_and_zeroes() {
        let g = Graph::from_edges(&[("a", "b", 4), ("b", "c", 3), ("d", "e", 2), ("b", "f", 1)]);
        let out = predict(&g, 5, &Default::default());
        assert_eq!(out[0], json!({"term_a":"a","term_b":"c","score":1.}));
        assert_eq!(out[1], json!({"term_a":"a","term_b":"f","score":1.}));
        assert_eq!(out[2], json!({"term_a":"c","term_b":"f","score":1.}));
        assert_eq!(out[3], json!({"term_a":"a","term_b":"d","score":0.}));
        assert_eq!(predict(&g, 2, &Default::default()), out[..2]);
        assert_eq!(predict(&g, 1000, &Default::default()).len(), 11);
    }
}
