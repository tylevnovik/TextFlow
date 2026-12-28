use super::{Community, Graph};
use foldhash::HashMap;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

type Gain = (i128, Reverse<(usize, usize)>);
fn gain(i: usize, j: usize, weight: usize, m: i128, degree: &[i128]) -> Gain {
    let delta = 2 * m * (weight as i128) - degree[i] * degree[j];
    (delta, Reverse((i.min(j), i.max(j))))
}

// Clauset-Newman-Moore greedy modularity. Integer gain numerators avoid
// floating point tie drift. Keep only cross-community edges, never V² pairs.
fn greedy(g: &Graph<'_>) -> Vec<Vec<usize>> {
    let n = g.terms.len();
    let m = g.edges.iter().map(|p| p.2 as i128).sum::<i128>();
    let mut groups = (0..n).map(|i| vec![i]).collect::<Vec<_>>();
    let mut adj = g
        .adj
        .iter()
        .map(|row| row.iter().copied().collect::<HashMap<_, _>>())
        .collect::<Vec<_>>();
    let mut degree = adj
        .iter()
        .map(|v| v.values().map(|&w| w as i128).sum::<i128>())
        .collect::<Vec<_>>();
    let mut queue = g
        .edges
        .iter()
        .map(|&(i, j, w)| gain(i, j, w, m, &degree))
        .collect::<BinaryHeap<_>>();
    while let Some((delta, Reverse((i, j)))) = queue.pop() {
        if g.control.should_abort_work() {
            return vec![];
        }
        if delta < 0 {
            break;
        }
        let Some(&w) = adj[i].get(&j) else { continue };
        if gain(i, j, w, m, &degree).0 != delta {
            continue;
        }
        let gone = std::mem::take(&mut groups[i]);
        groups[j].extend(gone);
        degree[j] += degree[i];
        degree[i] = 0;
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
            queue.push(gain(other, j, w, m, &degree));
        }
        // Remove stale priorities on hub-heavy graphs.
        if queue.len() > 4 * g.edges.len() {
            queue.clear();
            for (a, neighbors) in adj.iter().enumerate() {
                for (&b, &w) in neighbors {
                    if b > a {
                        queue.push(gain(a, b, w, m, &degree))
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

pub(super) fn detect(g: &Graph<'_>, method: Community) -> Vec<Value> {
    let mut communities = match method {
        Community::GreedyModularity => greedy(g),
        Community::LabelPropagation => propagate(g),
    };
    for row in &mut communities {
        row.sort_unstable()
    }
    communities.sort_unstable_by_key(|v| (Reverse(v.len()), v[0]));
    let mut out = Vec::with_capacity(g.terms.len());
    for (id, members) in communities.into_iter().enumerate() {
        let count = members.len();
        for u in members {
            out.push(json!({"term":g.terms[u],"community_id":id,"community_size":count}));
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
        let rows = detect(&g, Community::GreedyModularity);
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().all(|r| r["community_size"] == 3));
        assert_eq!(rows[0]["community_id"], rows[2]["community_id"]);
        assert_ne!(rows[0]["community_id"], rows[3]["community_id"]);
        assert_eq!(detect(&g, Community::LabelPropagation).len(), 6);
    }
}
