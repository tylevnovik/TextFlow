//! Weighted modularity variant of Leiden (Traag, Waltman & van Eck, 2019,
//! Appendix A.2, https://arxiv.org/abs/1810.08473). Community volumes are
//! sums of weighted degrees. Aggregation removes internal edges from adjacency
//! but keeps their full volume, so move gains still use the original null model.
use super::{Graph, round};
use crate::{AnalysisTuning, RunControl, stability::adjusted_rand};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::VecDeque;
use textflow_kernels::runtime;

// Reproducible SplitMix64 stream independent of task scheduling and hash seeds.
struct Random(u64);
impl Random {
    fn draw(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn order(&mut self, n: usize) -> Vec<usize> {
        let mut order = (0..n).collect::<Vec<_>>();
        for i in (1..n).rev() {
            let j = (self.draw() * (i + 1) as f64) as usize;
            order.swap(i, j.min(i));
        }
        order
    }
}

fn compact(labels: &mut [usize]) -> usize {
    let mut index = vec![usize::MAX; labels.len()];
    let mut groups = 0;
    for label in labels {
        if index[*label] == usize::MAX {
            index[*label] = groups;
            groups += 1;
        }
        *label = index[*label];
    }
    groups
}

struct Level<'a> {
    adj: &'a [Vec<(usize, f64)>],
    degree: &'a [f64],
}
struct OwnedLevel {
    adj: Vec<Vec<(usize, f64)>>,
    degree: Vec<f64>,
}
impl<'a> Level<'a> {
    fn aggregate(&self, refined: &[usize], count: usize) -> OwnedLevel {
        let mut degree = vec![0.; count];
        let mut buckets = vec![Vec::<usize>::new(); count];
        for (u, &a) in refined.iter().enumerate() {
            degree[a] += self.degree[u];
            buckets[a].push(u);
        }
        let mut weights = vec![0.; count];
        let mut touched = Vec::<usize>::new();
        let mut adj = Vec::with_capacity(count);
        for (a, members) in buckets.into_iter().enumerate() {
            for u in members {
                for &(v, w) in &self.adj[u] {
                    let b = refined[v];
                    if a != b {
                        if weights[b] == 0. {
                            touched.push(b);
                        }
                        weights[b] += w;
                    }
                }
            }
            touched.sort_unstable();
            let row = touched
                .drain(..)
                .map(|b| (b, std::mem::take(&mut weights[b])))
                .collect();
            adj.push(row);
        }
        OwnedLevel { degree, adj }
    }
    fn volume(&self, labels: &[usize]) -> Vec<f64> {
        let mut volume = vec![0.; labels.len()];
        for (u, &label) in labels.iter().enumerate() {
            volume[label] += self.degree[u];
        }
        volume
    }
    fn modularity(&self, labels: &[usize], resolution: f64, total: f64) -> f64 {
        let internal = self
            .adj
            .iter()
            .enumerate()
            .map(|(u, edges)| {
                edges
                    .iter()
                    .filter(|(v, _)| labels[u] == labels[*v])
                    .map(|&(_, w)| w)
                    .sum::<f64>()
            })
            .sum::<f64>();
        internal / total
            - resolution
                * self
                    .volume(labels)
                    .iter()
                    .map(|x| (x / total).powi(2))
                    .sum::<f64>()
    }
    /// Fast local moving. A singleton destination is always legal, including
    /// after lifting a non-trivial partition onto an aggregated graph.
    fn local(&self, labels: &mut [usize], gamma: f64, rng: &mut Random, control: &RunControl) {
        let n = labels.len();
        let mut volume = self.volume(labels);
        let mut size = vec![0usize; n];
        for &group in labels.iter() {
            size[group] += 1;
        }
        let mut empty = (0..n).filter(|&i| size[i] == 0).collect::<Vec<_>>();
        let mut queue = VecDeque::from(rng.order(n));
        let mut queued = vec![true; n];
        let mut weights = vec![0.; n];
        let mut touched = Vec::new();
        while let Some(u) = queue.pop_front() {
            if control.should_abort_work() {
                return;
            }
            queued[u] = false;
            let old = labels[u];
            let k = self.degree[u];
            let gk = gamma * k;
            for &(v, w) in &self.adj[u] {
                let c = labels[v];
                if weights[c] == 0. {
                    touched.push(c);
                }
                weights[c] += w;
            }
            let tolerance = 32. * f64::EPSILON * k;
            let mut best = old;
            let mut best_gain = weights[old] - gk * (volume[old] - k).max(0.);
            if best_gain < -tolerance
                && let Some(&single) = empty.last()
            {
                best = single;
                best_gain = 0.;
            }
            for c in touched.drain(..) {
                let gain = weights[c] - gk * volume[c];
                weights[c] = 0.;
                if c != old && gain > best_gain + tolerance {
                    best = c;
                    best_gain = gain;
                }
            }
            if best == old {
                continue;
            }
            if size[best] == 0 {
                empty.pop();
            }
            labels[u] = best;
            size[best] += 1;
            volume[best] += k;
            size[old] -= 1;
            volume[old] -= k;
            if size[old] == 0 {
                empty.push(old);
                volume[old] = 0.;
            }
            for &(v, _) in &self.adj[u] {
                if !queued[v] && labels[v] != best {
                    queue.push_back(v);
                    queued[v] = true;
                }
            }
        }
    }
    /// Refine only within each provisional community. Both the singleton
    /// and its destination must satisfy the subset connectivity condition.
    /// Draw among non-decreasing merges using a stable softmax.
    fn refine(
        &self,
        coarse: &[usize],
        gamma: f64,
        rng: &mut Random,
        control: &RunControl,
    ) -> Vec<usize> {
        let n = coarse.len();
        let volume = self.volume(coarse);
        let mut groups = (0..n).collect::<Vec<_>>();
        let mut sizes = vec![1; n];
        let mut mass = self.degree.to_vec();
        let mut cut = self
            .adj
            .iter()
            .enumerate()
            .map(|(u, row)| {
                row.iter()
                    .filter(|(v, _)| coarse[*v] == coarse[u])
                    .map(|&(_, w)| w)
                    .sum::<f64>()
            })
            .collect::<Vec<_>>();
        let mut weights = vec![0.; n];
        let mut touched = Vec::new();
        let mut choices = Vec::new();
        let temperature = 0.01 * self.degree.iter().sum::<f64>() / n as f64;
        for u in rng.order(n) {
            if control.should_abort_work() {
                break;
            }
            let group = coarse[u];
            let threshold = |c: usize| gamma * mass[c] * (volume[group] - mass[c]).max(0.);
            if sizes[u] != 1 || groups[u] != u || cut[u] < threshold(u) {
                continue;
            }
            for &(v, w) in &self.adj[u] {
                if coarse[v] != group {
                    continue;
                }
                let c = groups[v];
                if weights[c] == 0. {
                    touched.push(c);
                }
                weights[c] += w;
            }
            let mut max = 0f64;
            choices.clear();
            for c in touched.drain(..) {
                let edge = std::mem::take(&mut weights[c]);
                let gain = edge - gamma * mass[u] * mass[c];
                if cut[c] >= threshold(c) && gain >= 0. {
                    max = max.max(gain);
                    choices.push((c, gain, edge));
                }
            }
            if choices.is_empty() {
                continue;
            }
            let mut sum = 0.;
            for (_, gain, _) in &mut choices {
                *gain = ((*gain - max) / temperature).exp();
                sum += *gain;
            }
            let mut target = rng.draw() * sum;
            let mut chosen = *choices.last().expect("non-empty choices");
            for &cand in &choices {
                target -= cand.1;
                if target < 0. {
                    chosen = cand;
                    break;
                }
            }
            let (c, _, edge) = chosen;
            groups[u] = c;
            sizes[c] += 1;
            mass[c] += mass[u];
            cut[c] = (cut[c] + cut[u] - 2. * edge).max(0.);
        }
        groups
    }
    fn partition(&self, resolution: f64, seed: u32, control: &RunControl) -> (Vec<usize>, usize) {
        let mut rng = Random(seed as u64);
        let gamma = resolution / self.degree.iter().sum::<f64>();
        let mut original = (0..self.adj.len()).collect::<Vec<_>>();
        let mut labels = original.clone();
        let mut aggregated: Option<OwnedLevel> = None;
        let mut levels = 0;
        loop {
            levels += 1;
            let level = match aggregated.as_ref() {
                Some(owned) => Level {
                    adj: &owned.adj,
                    degree: &owned.degree,
                },
                None => Level {
                    adj: self.adj,
                    degree: self.degree,
                },
            };
            level.local(&mut labels, gamma, &mut rng, control);
            if control.should_abort_work() {
                return (Vec::new(), levels);
            }
            if compact(&mut labels) == labels.len() {
                break;
            }
            let mut refined = level.refine(&labels, gamma, &mut rng, control);
            let count = compact(&mut refined);
            if count == labels.len() {
                break;
            }
            let mut inherited = vec![0; count];
            for (i, &node) in refined.iter().enumerate() {
                inherited[node] = labels[i];
            }
            labels = inherited;
            for node in &mut original {
                *node = refined[*node];
            }
            aggregated = Some(level.aggregate(&refined, count));
        }
        for node in &mut original {
            *node = labels[*node];
        }
        // A terminal round can stop with no admissible merge (e.g. at
        // very high resolution). Only connected components may be returned.
        let mut connected = vec![usize::MAX; original.len()];
        let mut group = 0;
        let mut stack = Vec::new();
        for u in 0..original.len() {
            if connected[u] != usize::MAX {
                continue;
            }
            connected[u] = group;
            stack.push(u);
            while let Some(v) = stack.pop() {
                for &(w, _) in &self.adj[v] {
                    if original[w] == original[v] && connected[w] == usize::MAX {
                        connected[w] = group;
                        stack.push(w);
                    }
                }
            }
            group += 1;
        }
        (connected, levels)
    }
}

pub(super) fn run(g: &Graph<'_>, cfg: &AnalysisTuning, details: &mut Value) -> Vec<Vec<usize>> {
    *details = json!({"leiden_resolution":cfg.leiden_resolution,
        "leiden_seed":cfg.leiden_seed,"leiden_restarts":cfg.leiden_restarts});
    if g.edges.is_empty() {
        return Vec::new();
    }
    let degrees: Vec<f64> = g
        .adj
        .iter()
        .map(|edges| edges.iter().map(|p| p.1).sum())
        .collect();
    let graph = Level {
        degree: &degrees,
        adj: &g.adj,
    };
    let total = graph.degree.iter().sum::<f64>();
    let runs: Vec<(Vec<usize>, f64, usize)> = if cfg.leiden_restarts > 1 && runtime::threads() > 1 {
        runtime::install(|| {
            (0..cfg.leiden_restarts)
                .into_par_iter()
                .map(|i| {
                    let seed = cfg.leiden_seed.wrapping_add(i as u32);
                    let (labels, n) = graph.partition(cfg.leiden_resolution, seed, &g.control);
                    if g.control.should_abort_work() {
                        return (Vec::new(), f64::NEG_INFINITY, n);
                    }
                    let quality = graph.modularity(&labels, cfg.leiden_resolution, total);
                    (labels, quality, n)
                })
                .collect()
        })
    } else {
        (0..cfg.leiden_restarts)
            .map(|i| {
                let seed = cfg.leiden_seed.wrapping_add(i as u32);
                let (labels, n) = graph.partition(cfg.leiden_resolution, seed, &g.control);
                if g.control.should_abort_work() {
                    return (Vec::new(), f64::NEG_INFINITY, n);
                }
                let quality = graph.modularity(&labels, cfg.leiden_resolution, total);
                (labels, quality, n)
            })
            .collect()
    };
    if g.control.should_abort_work() {
        return Vec::new();
    }
    let mut candidates = Vec::<Vec<usize>>::with_capacity(runs.len());
    let mut scores = Vec::with_capacity(runs.len());
    let mut levels = Vec::with_capacity(runs.len());
    let mut best = 0;
    let mut stability = 0.;
    let mut pairs = 0;
    for (i, (labels, quality, n)) in runs.into_iter().enumerate() {
        for previous in &candidates {
            if g.control.should_abort_work() {
                return Vec::new();
            }
            stability += adjusted_rand(previous, &labels);
            pairs += 1;
        }
        candidates.push(labels);
        scores.push(quality);
        levels.push(n);
        if quality > scores[best] {
            best = i;
        }
    }
    details["modularity"] = json!(round(scores[best]));
    details["selected_seed"] = json!(cfg.leiden_seed.wrapping_add(best as u32));
    details["modularity_by_run"] = json!(scores);
    details["levels_by_run"] = json!(levels);
    if pairs > 0 {
        details["stability_ari"] = json!(round(stability / pairs as f64));
    }
    let max_group = candidates[best].iter().copied().max().unwrap_or(0);
    let mut result = vec![Vec::<usize>::new(); max_group + 1];
    for (i, &group) in candidates[best].iter().enumerate() {
        result[group].push(i);
    }
    result.retain(|v| !v.is_empty());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weighted_blocks_reproduce_modularity_and_resolution_effects() {
        let g = Graph::from_edges(&[
            ("a", "b", 10),
            ("a", "c", 10),
            ("b", "c", 10),
            ("d", "e", 10),
            ("d", "f", 10),
            ("e", "f", 10),
            ("a", "d", 1),
        ]);
        let mut details = Value::Null;
        let mut cfg = AnalysisTuning::default();
        let groups = run(&g, &cfg, &mut details);
        assert_eq!(groups, vec![vec![0, 1, 2], vec![3, 4, 5]]);
        assert_eq!(details["modularity"], round(60. / 61. - 0.5));
        assert_eq!(details["stability_ari"], 1.);
        assert!(details["levels_by_run"][0].as_u64().unwrap() >= 2);
        let mut second = Value::Null;
        assert_eq!(groups, run(&g, &cfg, &mut second));
        assert_eq!(details, second);
        cfg.leiden_resolution = 20.;
        cfg.leiden_restarts = 1;
        assert_eq!(run(&g, &cfg, &mut details).len(), 6);
        assert!(details["stability_ari"].is_null());
    }
    #[test]
    fn agreement_ignores_numbering_and_adjusts_chance() {
        assert_eq!(adjusted_rand(&[0, 0, 1, 1], &[1, 1, 0, 0]), 1.);
        assert!((adjusted_rand(&[0, 0, 1, 1], &[0, 1, 0, 1]) + 0.5).abs() < 1e-12);
    }
    #[test]
    fn parallel_restarts_match_single_thread_bitwise() {
        let names: Vec<String> = (0..36).map(|i| format!("n{i:02}")).collect();
        let mut edges = Vec::new();
        for i in 0..36 {
            for j in i + 1..36 {
                let same = i / 12 == j / 12;
                if same && (i + j) % 2 == 0 {
                    edges.push((names[i].as_str(), names[j].as_str(), 8));
                } else if !same && (i * 7 + j * 11) % 23 == 0 {
                    edges.push((names[i].as_str(), names[j].as_str(), 1));
                }
            }
        }
        let g = Graph::from_edges(&edges);
        let cfg = AnalysisTuning {
            leiden_restarts: 6,
            ..Default::default()
        };
        let mut d1 = Value::Null;
        let mut d6 = Value::Null;
        let c1 = runtime::with_threads(1, || run(&g, &cfg, &mut d1)).unwrap();
        let c6 = runtime::with_threads(6, || run(&g, &cfg, &mut d6)).unwrap();
        assert_eq!(c1, c6);
        assert_eq!(d1, d6);
    }
}
