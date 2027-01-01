//! A frozen canvas and the indices validated against exactly that canvas.
//! Disabled nodes remain in the edge graph for cycle checks and bypasses.
//! Execution batches contain only enabled nodes. Per-pass choices belong to Plan.
use super::{CORPUS, RESOURCES, plugin, supported};
use crate::{
    native::pipeline::check,
    workflow::{Node, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub struct CheckedGraph {
    pub(in crate::native::pipeline) graph: Workflow,
    pub(in crate::native::pipeline) batches: Vec<Vec<usize>>,
    pub(super) indices: HashMap<String, usize>,
    inputs: Vec<Vec<usize>>,
    // Includes disabled vertices so fingerprints can cross transparent bypasses.
    pub(super) order: Vec<usize>,
}

pub(super) fn enabled(node: &Node) -> bool {
    !node.bypassed() && !matches!(node.node_type.as_str(), "note" | "group")
}

impl CheckedGraph {
    pub(super) fn new(graph: Workflow) -> Result<Self> {
        let n = graph.nodes.len();
        let mut indices = HashMap::new();
        let mut active = vec![false; n];
        let mut inputs = vec![vec![]; n];
        let mut outgoing = vec![vec![]; n];
        for (i, node) in graph.nodes.iter().enumerate() {
            ensure!(
                !node.node_id.is_empty() && indices.insert(node.node_id.clone(), i).is_none(),
                "节点编号缺失或重复"
            );
            if !enabled(node) {
                continue;
            }
            if !supported(&node.node_type) {
                let advice = if graph
                    .nodes
                    .iter()
                    .any(|n| !n.bypassed() && plugin(&n.node_type).is_some())
                {
                    "当前流程含 Wasm 表格插件，请替换不支持的节点或拆分为两个流程"
                } else {
                    "请替换或移除该节点，旧版插件可改用受支持的 Wasm 插件"
                };
                return Err(check::failure(
                    node,
                    format!("原生引擎暂不支持「{}」，{advice}", node.label),
                ));
            }
            active[i] = true;
        }
        let mut ids = HashSet::new();
        for (j, e) in graph.edges.iter().enumerate() {
            ensure!(ids.insert(e.edge_id.as_str()), "连线编号重复");
            let from = *indices.get(&e.from_node).context("连线起点不存在")?;
            let to = *indices.get(&e.to_node).context("连线终点不存在")?;
            let a = &graph.nodes[from];
            let b = &graph.nodes[to];
            ensure!(
                a.outputs.iter().any(|q| q.port_id == e.from_port)
                    && b.inputs.iter().any(|q| q.port_id == e.to_port),
                "「{}」到「{}」之间的端口不存在",
                a.label,
                b.label
            );
            if active[to] {
                b.check_early_link(a, &e.from_port, &e.to_port, false)
                    .context(check::At(b.node_id.clone()))?;
            }
            inputs[to].push(j);
            outgoing[from].push(to);
        }
        let mut need: Vec<usize> = inputs.iter().map(Vec::len).collect();
        let mut ready: Vec<_> = (0..n).filter(|&i| need[i] == 0).collect();
        let mut batches = vec![];
        let mut order = Vec::with_capacity(n);
        while !ready.is_empty() {
            order.extend_from_slice(&ready);
            let mut next = vec![];
            for &i in &ready {
                for &to in &outgoing[i] {
                    need[to] -= 1;
                    if need[to] == 0 {
                        next.push(to);
                    }
                }
            }
            ready.retain(|&i| active[i]);
            if !ready.is_empty() {
                batches.push(ready);
            }
            next.sort_unstable();
            ready = next;
        }
        ensure!(order.len() == n, "计算图存在环路，请检查连线");
        let rules = &crate::workflow::registry().compatibility;
        for (to, incoming) in inputs.iter().enumerate().filter(|(i, _)| active[*i]) {
            let b = &graph.nodes[to];
            for (i, &j) in incoming.iter().enumerate() {
                let e = &graph.edges[j];
                let a = &graph.nodes[indices[&e.from_node]];
                if a.bypassed() {
                    continue;
                }
                let output = a.outputs.iter().find(|p| p.port_id == e.from_port).unwrap();
                let input = b.inputs.iter().find(|p| p.port_id == e.to_port).unwrap();
                let via = rules
                    .role(
                        a,
                        output,
                        b,
                        input,
                        incoming[..i].iter().map(|&k| &graph.edges[k]),
                    )
                    .with_context(|| {
                        format!(
                            "「{}」的输入「{}」与「{}」的输出「{}」不匹配",
                            b.label, input.label, a.label, output.label
                        )
                    })
                    .context(check::At(b.node_id.clone()))?;
                if via {
                    return Err(check::failure(
                        b,
                        format!(
                            "「{}」的「{}」需要词项。请插入切词节点，再接到这个端口。",
                            b.label, input.label
                        ),
                    ));
                }
            }
        }
        Ok(Self {
            graph,
            batches,
            indices,
            inputs,
            order,
        })
    }

    pub(super) fn with_canvas(&self, graph: Workflow) -> Self {
        Self {
            graph,
            batches: self.batches.clone(),
            indices: self.indices.clone(),
            inputs: self.inputs.clone(),
            order: self.order.clone(),
        }
    }

    pub fn ordered(&self) -> impl Iterator<Item = &Node> {
        self.batches.iter().flatten().map(|&i| &self.graph.nodes[i])
    }
    pub(in crate::native::pipeline) fn wires(
        &self,
        node: &Node,
    ) -> impl Iterator<Item = (&Node, &crate::workflow::Edge)> {
        self.inputs[self.indices[&node.node_id]].iter().map(|&idx| {
            let link = &self.graph.edges[idx];
            (&self.graph.nodes[self.indices[&link.from_node]], link)
        })
    }
    pub fn inputs(&self, node: &Node) -> impl Iterator<Item = (&Node, &str, &str)> {
        self.wires(node)
            .map(|(parent, e)| (parent, e.from_port.as_str(), e.to_port.as_str()))
    }
    pub fn producer_of<'a>(
        &'a self,
        mut node: &'a Node,
        port: &str,
    ) -> Option<(&'a Node, &'a str)> {
        let mut input = port;
        loop {
            let (source, output, _) = self.inputs(node).find(|v| v.2 == input)?;
            if !source.bypassed() {
                return Some((source, output));
            }
            if RESOURCES[1..].contains(&source.node_type.as_str()) {
                node = source;
                input = "dictionary_set_in";
                continue;
            }
            if !CORPUS.contains(&source.node_type.as_str())
                && !matches!(
                    source.node_type.as_str(),
                    "clean_text" | "normalize_text" | "apply_dictionary_rules" | "filter_terms"
                )
            {
                return None;
            }
            node = source;
            input =
                if node.node_type == "apply_dictionary_rules" || node.node_type == "filter_terms" {
                    "token_corpus_in"
                } else {
                    "corpus_in"
                };
        }
    }
    pub fn batches_json(&self) -> Value {
        Value::Array(
            self.batches
                .iter()
                .map(|batch| {
                    Value::Array(
                        batch
                            .iter()
                            .map(|&i| json!(self.graph.nodes[i].node_id))
                            .collect(),
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::pipeline::plan::tests::graph;

    #[test]
    fn bypass_preserves_physical_wires_and_follows_only_transparent_inputs() -> Result<()> {
        let mut draft = graph();
        draft.node_mut("filter_terms").unwrap().ui_state = json!({"bypassed":true});
        let checked = CheckedGraph::new(draft.clone())?;
        assert_eq!(checked.graph, draft);
        let count = checked.graph.node("frequency_statistics").unwrap();
        let physical = checked.inputs(count).next().unwrap();
        assert_eq!(
            (physical.0.node_id.as_str(), physical.1, physical.2),
            ("filter_terms", "filtered_token_corpus", "token_corpus_in")
        );
        let actual = checked.producer_of(count, "token_corpus_in").unwrap();
        assert_eq!(
            (actual.0.node_id.as_str(), actual.1),
            ("tokenize", "token_corpus")
        );
        assert_eq!(checked.batches_json()[0], json!(["corpus_input"]));
        assert_eq!(checked.batches_json()[1], json!(["tokenize"]));
        assert_eq!(checked.batches.len(), 3);
        assert_eq!(checked.batches[2].len(), 4);
        draft.node_mut("tokenize").unwrap().ui_state = json!({"bypassed":true});
        let disabled = CheckedGraph::new(draft)?;
        let count = disabled.graph.node("frequency_statistics").unwrap();
        assert!(disabled.producer_of(count, "token_corpus_in").is_none());
        Ok(())
    }

    #[test]
    fn disabled_nodes_still_participate_in_integrity_checks() {
        let mut draft = graph();
        draft.node_mut("filter_terms").unwrap().ui_state = json!({"bypassed":true});
        let mut bad = draft.clone();
        bad.nodes.push(bad.node("filter_terms").unwrap().clone());
        assert!(
            CheckedGraph::new(bad)
                .unwrap_err()
                .to_string()
                .contains("重复")
        );
        let mut bad = draft.clone();
        bad.edges[0].from_node = "filter_terms".into();
        bad.edges[0].from_port = "filtered_token_corpus".into();
        assert!(
            CheckedGraph::new(bad)
                .unwrap_err()
                .to_string()
                .contains("环路")
        );
        draft.edges[1].to_port = "gone".into();
        assert!(
            CheckedGraph::new(draft)
                .unwrap_err()
                .to_string()
                .contains("端口不存在")
        );
    }
}
