//! A target is a concrete outlet of a concrete node. Canvas selection,
//! folding and drawing position never participate in dependency resolution.
use super::{Node, Workflow};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub node_id: String,
    pub port_id: String,
}

impl Target {
    pub fn new(node: &Node, port: &str) -> Self {
        Self {
            node_id: node.node_id.clone(),
            port_id: port.into(),
        }
    }
}

impl Workflow {
    /// Resolve only incoming edges. A broken, unrelated draft must not
    /// prevent inspecting a branch. Never guess in a graph with duplicate ids.
    pub(crate) fn ancestors(&self, targets: &[Target], extra: &[&str]) -> Result<Self> {
        ensure!(!targets.is_empty(), "请先选择一个输出端口");
        let mut seen = HashSet::new();
        let mut index = HashMap::new();
        for node in &self.nodes {
            ensure!(
                !node.node_id.is_empty() && index.insert(node.node_id.as_str(), node).is_none(),
                "画布中的节点编号为空或重复，请先修复"
            );
        }
        let mut incoming = HashMap::<&str, Vec<&str>>::new();
        for edge in &self.edges {
            incoming
                .entry(&edge.to_node)
                .or_default()
                .push(&edge.from_node);
        }
        let mut visit = vec![];
        for t in targets {
            ensure!(
                seen.insert((&t.node_id, &t.port_id)),
                "同一输出端口只需选择一次"
            );
            let n = index
                .get(t.node_id.as_str())
                .context("目标节点已移除，请重新选择")?;
            ensure!(
                n.can_target(),
                "「{}」无法单独运行，请选择上游数据或分析输出",
                n.label
            );
            ensure!(
                n.port_enabled(&t.port_id) && n.outputs.iter().any(|p| p.port_id == t.port_id),
                "「{}」没有输出端口「{}」",
                n.label,
                t.port_id
            );
            visit.push(n.node_id.as_str());
        }
        visit.extend_from_slice(extra);
        let mut keep = HashSet::new();
        while let Some(id) = visit.pop() {
            if !keep.insert(id) {
                continue;
            }
            let n = index.get(id).context("指定分支包含失效连线，请重新连接")?;
            ensure!(
                !n.node_type.starts_with("save_"),
                "局部运行不会写导出文件，请检查目标的上游连接"
            );
            if let Some(parents) = incoming.get(id) {
                visit.extend_from_slice(parents);
            }
        }
        let mut sub = Self {
            nodes: self
                .nodes
                .iter()
                .filter(|n| keep.contains(n.node_id.as_str()))
                .cloned()
                .collect(),
            edges: self
                .edges
                .iter()
                .filter(|e| keep.contains(e.to_node.as_str()))
                .cloned()
                .collect(),
            workflow_id: self.workflow_id.clone(),
            name: self.name.clone(),
            meta: self.meta.clone(),
        };
        // The original presentation and all component versions are preserved
        // in the canvas snapshot. Part of a group is not a new group version.
        sub.meta.remove("components");
        Ok(sub)
    }
}
