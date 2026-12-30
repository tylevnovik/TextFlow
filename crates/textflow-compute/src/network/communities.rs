use super::{Community, Graph};
use foldhash::HashMap;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

// Use integer gain numerators for count edges (exact tie-breaking), real
// ones for decimal association scores. A graph uses just one representation.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Delta {
    Integer(i128),
    Decimal(super::Real),
}
impl Delta {
    fn negative(&self) -> bool {
        match self {
            Self::Integer(n) => *n < 0,
            Self::Decimal(n) => n.0 < 0.,
        }
    }
}
type Gain = (Delta, Reverse<(usize, usize)>);

// Clauset-Newman-Moore greedy modularity with small-to-large adjacency merge
// via logical community indirection (`slot_of[cid] -> physical_slot`,
// `label_of[slot] -> cid`), preserving exact logical IDs and tie-breaking.
fn greedy(g: &Graph<'_>) -> Vec<Vec<usize>> {
    let n = g.terms.len();
    let m = g.edges.iter().map(|p| p.2).sum::<f64>();
    let integral = g.edges.iter().all(|p| p.2.fract() == 0.) && m < 2f64.powi(52);
    let m_i128 = m as i128;
    let delta_of = |w: f64, di: f64, dj: f64| -> Delta {
        if integral {
            Delta::Integer(2 * m_i128 * (w as i128) - (di as i128) * (dj as i128))
        } else {
            Delta::Decimal(super::Real(2. * m * w - di * dj))
        }
    };
    let mut groups = (0..n).map(|i| vec![i]).collect::<Vec<_>>();
    // Each physical slot tracks its adjacency map keyed by neighbor physical slot,
    // and its current logical community ID.
    let mut adj = g
        .adj
        .iter()
        .map(|row| row.iter().copied().collect::<HashMap<_, _>>())
        .collect::<Vec<_>>();
    let mut degree = g
        .adj
        .iter()
        .map(|v| v.iter().map(|&(_, w)| w).sum::<f64>())
        .collect::<Vec<_>>();
    let mut slot_of: Vec<usize> = (0..n).collect();
    let mut label_of: Vec<usize> = (0..n).collect();
    let mut alive = vec![true; n];
    let mut queue: BinaryHeap<Gain> = g
        .edges
        .iter()
        .map(|&(i, j, w)| {
            (
                delta_of(w, degree[i], degree[j]),
                Reverse((i.min(j), i.max(j))),
            )
        })
        .collect();
    while let Some((delta, Reverse((i, j)))) = queue.pop() {
        if g.control.should_abort_work() {
            return vec![];
        }
        if delta.negative() {
            break;
        }
        if !alive[i] || !alive[j] || i == j {
            continue;
        }
        let si = slot_of[i];
        let sj = slot_of[j];
        let Some(&w) = adj[si].get(&sj) else { continue };
        if delta_of(w, degree[si], degree[sj]) != delta {
            continue;
        }
        // Always merge logical `i` into logical `j`, keeping logical ID `j`.
        // Physically absorb the smaller adjacency map into the larger one.
        let (keep_s, drop_s) = if adj[si].len() <= adj[sj].len() {
            (sj, si)
        } else {
            (si, sj)
        };
        let gone = std::mem::take(&mut groups[drop_s]);
        groups[keep_s].extend(gone);
        degree[keep_s] += degree[drop_s];
        degree[drop_s] = 0.;
        alive[i] = false;
        label_of[keep_s] = j;
        slot_of[j] = keep_s;
        adj[keep_s].remove(&drop_s);
        for (other_s, w) in std::mem::take(&mut adj[drop_s]) {
            if other_s == keep_s {
                continue;
            }
            adj[other_s].remove(&drop_s);
            let entry = adj[keep_s].entry(other_s).or_default();
            *entry += w;
            let new_w = *entry;
            adj[other_s].insert(keep_s, new_w);
        }
        for (&other_s, &w) in &adj[keep_s] {
            let other_id = label_of[other_s];
            let pair = if other_id < j {
                (other_id, j)
            } else {
                (j, other_id)
            };
            queue.push((delta_of(w, degree[other_s], degree[keep_s]), Reverse(pair)));
        }
        // Remove stale priorities on hub-heavy graphs.
        if queue.len() > 4 * g.edges.len().max(1) {
            queue.clear();
            for (sa, neighbors) in adj.iter().enumerate() {
                if neighbors.is_empty() {
                    continue;
                }
                let ida = label_of[sa];
                for (&sb, &w) in neighbors {
                    if sb > sa {
                        let idb = label_of[sb];
                        let pair = if ida < idb { (ida, idb) } else { (idb, ida) };
                        queue.push((delta_of(w, degree[sa], degree[sb]), Reverse(pair)));
                    }
                }
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

fn propagate(g: &Graph<'_>) -> Vec<Vec<usize>> {
    let mut order = (0..g.terms.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| Reverse(g.adj[i].len()));
    let mut labels = (0..g.terms.len()).collect::<Vec<_>>();
    let mut frequencies = vec![0; labels.len()];
    let mut seen = Vec::new();
    // A node moves only for a strict increase in agreeing neighbors.
    // Each move increases the number of agreeing undirected edges.
    loop {
        let mut changed = false;
        for &i in &order {
            if g.control.should_abort_work() {
                return vec![];
            }
            let mut max = 0;
            for &(j, _) in &g.adj[i] {
                let key = labels[j];
                if frequencies[key] == 0 {
                    seen.push(key)
                }
                frequencies[key] += 1;
                max = max.max(frequencies[key]);
            }
            if frequencies[labels[i]] < max {
                labels[i] = seen
                    .iter()
                    .copied()
                    .filter(|&t| frequencies[t] == max)
                    .max()
                    .unwrap();
                changed = true;
            }
            for v in seen.drain(..) {
                frequencies[v] = 0
            }
        }
        if !changed {
            break;
        }
    }
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for (i, v) in labels.into_iter().enumerate() {
        groups.entry(v).or_default().push(i);
    }
    groups.into_values().collect()
}

pub(super) fn detect(
    g: &Graph<'_>,
    method: Community,
    cfg: &crate::AnalysisTuning,
    details: &mut Value,
) -> Vec<Value> {
    let mut communities = match method {
        Community::GreedyModularity => greedy(g),
        Community::LabelPropagation => propagate(g),
        Community::Leiden => super::leiden::run(g, cfg, details),
    };
    for row in &mut communities {
        row.sort_unstable()
    }
    communities.sort_unstable_by_key(|v| (Reverse(v.len()), v[0]));
    let mut out = Vec::with_capacity(g.terms.len());
    for (id, members) in communities.into_iter().enumerate() {
        let count = members.len();
        for u in members {
            let mut row = json!({"term":g.terms[u],"community_id":id,"community_size":count});
            if matches!(method, Community::Leiden) {
                row["modularity"] = details["modularity"].clone();
                row["stability_ari"] = details["stability_ari"].clone();
            }
            out.push(row);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_groups_and_a_weak_bridge() {
        let g = Graph::from_edges(&[
            ("a", "b", 4),
            ("a", "c", 4),
            ("b", "c", 4),
            ("d", "e", 4),
            ("d", "f", 4),
            ("e", "f", 4),
            ("c", "d", 1),
        ]);
        let rows = detect(
            &g,
            Community::GreedyModularity,
            &Default::default(),
            &mut Value::Null,
        );
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().all(|r| r["community_size"] == 3));
        assert_eq!(rows[0]["community_id"], rows[2]["community_id"]);
        assert_ne!(rows[0]["community_id"], rows[3]["community_id"]);
        assert_eq!(
            detect(
                &g,
                Community::LabelPropagation,
                &Default::default(),
                &mut Value::Null
            )
            .len(),
            6
        );
    }
    fn reference_greedy(g: &Graph<'_>) -> Vec<Vec<usize>> {
        let n = g.terms.len();
        let m = g.edges.iter().map(|p| p.2).sum::<f64>();
        let integral = g.edges.iter().all(|p| p.2.fract() == 0.) && m < 2f64.powi(52);
        let gain = |i: usize, j: usize, w: f64, degree: &[f64]| -> Gain {
            let delta = if integral {
                Delta::Integer(
                    2 * (m as i128) * (w as i128) - (degree[i] as i128) * (degree[j] as i128),
                )
            } else {
                Delta::Decimal(super::super::Real(2. * m * w - degree[i] * degree[j]))
            };
            (delta, Reverse((i.min(j), i.max(j))))
        };
        let mut groups = (0..n).map(|i| vec![i]).collect::<Vec<_>>();
        let mut adj = g
            .adj
            .iter()
            .map(|row| row.iter().copied().collect::<HashMap<_, _>>())
            .collect::<Vec<_>>();
        let mut degree = g
            .adj
            .iter()
            .map(|v| v.iter().map(|&(_, w)| w).sum::<f64>())
            .collect::<Vec<_>>();
        let mut queue = g
            .edges
            .iter()
            .map(|&(i, j, w)| gain(i, j, w, &degree))
            .collect::<BinaryHeap<_>>();
        while let Some((delta, Reverse((i, j)))) = queue.pop() {
            if delta.negative() {
                break;
            }
            let Some(&w) = adj[i].get(&j) else { continue };
            if gain(i, j, w, &degree).0 != delta {
                continue;
            }
            let gone = std::mem::take(&mut groups[i]);
            groups[j].extend(gone);
            degree[j] += degree[i];
            degree[i] = 0.;
            adj[j].remove(&i);
            for (other, w) in std::mem::take(&mut adj[i]) {
                if other == j {
                    continue;
                }
                adj[other].remove(&i);
                let weight = adj[j].entry(other).or_default();
                *weight += w;
                let weight = *weight;
                adj[other].insert(j, weight);
            }
            for (&other, &w) in &adj[j] {
                queue.push(gain(other, j, w, &degree));
            }
        }
        groups.retain(|g| !g.is_empty());
        groups
    }
    #[test]
    fn small_to_large_greedy_matches_reference_across_50_graphs() {
        let mut s = 0x517cc1b7_27220a95u64;
        let mut next = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 32) as usize
        };
        let norm = |mut cs: Vec<Vec<usize>>| {
            for c in &mut cs {
                c.sort_unstable();
            }
            cs.sort_unstable_by_key(|c| (Reverse(c.len()), c[0]));
            cs
        };
        for trial in 0..50usize {
            let n = 6 + (trial % 19);
            let names: Vec<String> = (0..n).map(|i| format!("t{i:02}")).collect();
            let is_float = trial % 2 == 1;
            let mut edges_f = Vec::new();
            let mut edges_i = Vec::new();
            for i in 0..n {
                for j in i + 1..n {
                    let hub = i == 0 || j == n - 1;
                    if (hub && next() % 3 == 0) || (!hub && next() % 5 == 0) {
                        let w = 1 + (next() % 9);
                        if is_float {
                            edges_f.push((names[i].as_str(), names[j].as_str(), w as f64 + 0.25));
                        } else {
                            edges_i.push((names[i].as_str(), names[j].as_str(), w));
                        }
                    }
                }
            }
            let g = if is_float {
                Graph::from_weights(&edges_f)
            } else {
                Graph::from_edges(&edges_i)
            };
            assert_eq!(
                norm(greedy(&g)),
                norm(reference_greedy(&g)),
                "mismatch on trial {trial}"
            );
        }
    }
}
