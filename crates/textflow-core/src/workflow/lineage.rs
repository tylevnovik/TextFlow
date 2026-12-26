//! Structural ancestors and descendants of one node. A neighboring analysis
//! that feeds the same export is neither, even when both end at that export.
//! This describes the saved edges, including bypasses, not the runtime plan.
use super::Workflow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Upstream,
    Downstream,
}

pub struct Lineage<'a> {
    root: &'a str,
    up: HashSet<&'a str>,
    down: HashSet<&'a str>,
}

impl Workflow {
    pub fn lineage(&self, selected: &str) -> Option<Lineage<'_>> {
        let root = self.node(selected)?.node_id.as_str();
        let ids: HashSet<_> = self.nodes.iter().map(|n| n.node_id.as_str()).collect();
        let mut incoming = HashMap::<_, Vec<_>>::new();
        let mut outgoing = HashMap::<_, Vec<_>>::new();
        for edge in &self.edges {
            let (a, b) = (edge.from_node.as_str(), edge.to_node.as_str());
            if ids.contains(a) && ids.contains(b) {
                incoming.entry(b).or_default().push(a);
                outgoing.entry(a).or_default().push(b);
            }
        }
        fn walk<'a>(root: &'a str, adj: &HashMap<&'a str, Vec<&'a str>>) -> HashSet<&'a str> {
            let mut queue = vec![root];
            let mut found = HashSet::new();
            while let Some(node) = queue.pop() {
                if let Some(neighbors) = adj.get(node) {
                    for &id in neighbors {
                        if id != root && found.insert(id) {
                            queue.push(id);
                        }
                    }
                }
            }
            found
        }
        Some(Lineage {
            root,
            up: walk(root, &incoming),
            down: walk(root, &outgoing),
        })
    }
}

impl Lineage<'_> {
    pub fn upstream(&self) -> usize {
        self.up.len()
    }
    pub fn downstream(&self) -> usize {
        self.down.len()
    }
    pub fn includes(&self, id: &str) -> bool {
        id == self.root || self.up.contains(id) || self.down.contains(id)
    }
    /// Test an existing edge. A shortcut directly from an ancestor to a
    /// descendant does not pass through the selected node.
    pub fn direction(&self, from: &str, to: &str) -> Option<Direction> {
        if self.up.contains(from) && (to == self.root || self.up.contains(to)) {
            Some(Direction::Upstream)
        } else if (from == self.root || self.down.contains(from)) && self.down.contains(to) {
            Some(Direction::Downstream)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{Edge, Node};
    fn graph(edges: &[(&str, &str)]) -> Workflow {
        Workflow {
            nodes: ["src", "tokens", "freq", "year", "copy", "export"]
                .into_iter()
                .map(|n| Node {
                    node_id: n.into(),
                    ..Default::default()
                })
                .collect(),
            edges: edges
                .iter()
                .map(|&(a, b)| Edge {
                    from_node: a.into(),
                    to_node: b.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn shared_outputs_do_not_merge_unrelated_paths() {
        let wf = graph(&[
            ("src", "tokens"),
            ("tokens", "freq"),
            ("tokens", "freq"),
            ("tokens", "year"),
            ("year", "export"),
            ("freq", "export"),
            ("tokens", "export"),
            ("copy", "export"),
            ("absent", "freq"),
        ]);
        let focus = wf.lineage("freq").unwrap();
        assert_eq!((focus.upstream(), focus.downstream()), (2, 1));
        assert!(focus.includes("src") && focus.includes("freq") && focus.includes("export"));
        assert!(!focus.includes("year") && !focus.includes("copy") && !focus.includes("absent"));
        assert_eq!(focus.direction("src", "tokens"), Some(Direction::Upstream));
        assert_eq!(
            focus.direction("freq", "export"),
            Some(Direction::Downstream)
        );
        assert_eq!(focus.direction("tokens", "export"), None);
        assert!(wf.lineage("missing").is_none());
    }
    #[test]
    fn unfinished_cycle_is_bounded_and_does_not_include_self_in_totals() {
        let wf = graph(&[
            ("src", "tokens"),
            ("tokens", "freq"),
            ("freq", "tokens"),
            ("tokens", "tokens"),
        ]);
        let path = wf.lineage("tokens").unwrap();
        assert_eq!((path.upstream(), path.downstream()), (2, 1));
        let solo = wf.lineage("copy").unwrap();
        assert_eq!((solo.upstream(), solo.downstream()), (0, 0));
    }
}
