use super::{Backbone, Graph, metrics, round};
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap};

// A single topological relaxation computes the heaviest path over all
// sources and targets. Only explicitly directed inputs carry citation meaning.
pub(super) fn path(g: &Graph<'_>, mode: Backbone) -> Vec<Value> {
    if matches!(mode, Backbone::CooccurrenceBackbone) {
        return forest(g);
    }
    let n = g.terms.len();
    if n == 0 {
        return vec![];
    }
    let mut adj = vec![vec![]; n];
    let mut degree = vec![0; n];
    let mut cost = vec![0.; n];
    let mut prev = vec![None; n];
    for &(u, v, w) in &g.edges {
        adj[u].push((v, w));
        degree[v] += 1;
    }
    let mut roots = degree
        .iter()
        .enumerate()
        .filter_map(|(i, &d)| (d == 0).then_some(Reverse(i)))
        .collect::<BinaryHeap<_>>();
    let mut total = 0;
    let mut last = 0;
    while let Some(Reverse(u)) = roots.pop() {
        total += 1;
        if cost[u] > cost[last] {
            last = u
        }
        for &(v, w) in &adj[u] {
            let next = cost[u] + w;
            if next > cost[v] {
                cost[v] = next;
                prev[v] = Some(u)
            }
            degree[v] -= 1;
            if degree[v] == 0 {
                roots.push(Reverse(v))
            }
        }
    }
    if total == n {
        let mut vertices = vec![last];
        while let Some(u) = prev[last] {
            vertices.push(u);
            last = u;
        }
        let size = vertices.len();
        return vertices.into_iter().rev().enumerate().map(|(i,u)|json!({
            "term":g.terms[u],"position":i,"path_length":size,"main_path_mode":"directed_longest_path"
        })).collect();
    }
    let mut ranked = metrics::page_rank(&adj)
        .into_iter()
        .enumerate()
        .collect::<Vec<_>>();
    ranked.sort_unstable_by(|(i, a), (j, b)| b.total_cmp(a).then_with(|| i.cmp(j)));
    ranked
        .into_iter()
        .enumerate()
        .map(|(i, (u, v))| {
            json!({"term":g.terms[u],"position":i,
        "pagerank":round(v),"path_length":n,"main_path_mode":"weighted_backbone"})
        })
        .collect()
}

fn root(parent: &mut [usize], mut elem: usize) -> usize {
    while parent[elem] != elem {
        parent[elem] = parent[parent[elem]];
        elem = parent[elem];
    }
    elem
}

// Return the actual selected edges. A flattened list of vertices cannot
// reconstruct a branching tree. Orientation and order of tied pairs must
// not affect the undirected result.
fn forest(g: &Graph<'_>) -> Vec<Value> {
    let mut parent = (0..g.terms.len()).collect::<Vec<_>>();
    let mut candidates = g
        .edges
        .iter()
        .map(|&(a, b, w)| {
            if g.terms[a] <= g.terms[b] {
                (a, b, w)
            } else {
                (b, a, w)
            }
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable_by(|&(a, b, w), &(c, d, v)| {
        v.total_cmp(&w)
            .then_with(|| g.terms[a].cmp(g.terms[c]))
            .then_with(|| g.terms[b].cmp(g.terms[d]))
    });
    let mut edges = vec![];
    for (u, v, w) in candidates {
        let a = root(&mut parent, u);
        let b = root(&mut parent, v);
        if a != b {
            parent[b] = a;
            edges.push((u, v, w));
        }
    }
    let length = edges.len();
    edges.into_iter().enumerate().map(|(i,(u,v,w))|json!({
        "term_a":g.terms[u],"term_b":g.terms[v],"position":i,"edge_weight":super::weight(w),"path_length":length,"main_path_mode":"cooccurrence_backbone"
    })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_weighted_path_cycle_and_spanning_tree() {
        let g = Graph::from_edges(&[("a", "c", 7), ("b", "c", 6), ("a", "b", 2)]);
        let rows = path(&g, Backbone::DirectedCitationOrWeightedBackbone);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["term"], "b");
        let g = Graph::from_edges(&[("c", "a", 7), ("b", "c", 6), ("a", "b", 2)]);
        let rows = path(&g, Backbone::DirectedCitationOrWeightedBackbone);
        assert_eq!(rows[0]["main_path_mode"], "weighted_backbone");
        let rows = path(&g, Backbone::CooccurrenceBackbone);
        assert_eq!(rows[0]["path_length"], 2);
        assert_eq!(rows[1]["edge_weight"], 6);
        let reversed = Graph::from_edges(&[("c", "b", 6), ("a", "c", 7), ("b", "a", 2)]);
        assert_eq!(rows, path(&reversed, Backbone::CooccurrenceBackbone));
        let a = Graph::from_edges(&[("y", "z", 1), ("x", "y", 1), ("z", "x", 1)]);
        let b = Graph::from_edges(&[("y", "x", 1), ("x", "z", 1), ("z", "y", 1)]);
        assert_eq!(
            path(&a, Backbone::CooccurrenceBackbone),
            path(&b, Backbone::CooccurrenceBackbone)
        );
    }
}
