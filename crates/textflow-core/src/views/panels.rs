//! Editable, ordered slots reference stable figure instances. The graph keeps
//! real edges so a change of source cannot silently inherit another caption.
use crate::{
    model::field,
    workflow::{Node, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use textflow_files::ReportPanel;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PanelSlot {
    pub source: String,
    pub caption: String,
}
impl PanelSlot {
    pub const MAX: usize = ReportPanel::MAX;
    fn decode(cfg: &Value) -> Result<Vec<Self>> {
        let raw = field(cfg, "panel_layout");
        if raw.is_empty() {
            return Ok(vec![]);
        }
        ensure!(raw.len() <= 32 * 1024, "面板设置超过 32 KiB");
        let items: Vec<Self> =
            serde_json::from_str(raw).context("请重新打开组合报告，核对面板设置")?;
        Self::check(&items)?;
        Ok(items)
    }
    fn check(items: &[Self]) -> Result<()> {
        let mut used = HashSet::new();
        ensure!(
            items.len() <= Self::MAX,
            "每份组合报告最多放 {} 张图",
            Self::MAX
        );
        for (i, s) in items.iter().enumerate() {
            ensure!(
                !s.source.is_empty() && used.insert(&s.source),
                "面板 {} 没有图表或来源重复",
                i + 1
            );
            ensure!(
                s.caption.chars().count() <= 320,
                "第 {} 张图的图注最多 320 字",
                i + 1
            );
        }
        Ok(())
    }
    pub fn encode(items: &[Self]) -> Result<Value> {
        Self::check(items)?;
        if items.is_empty() {
            return Ok("".into());
        }
        Ok(serde_json::to_string(items)?.into())
    }
    fn sources<'a>(g: &'a Workflow, n: &'a Node) -> impl Iterator<Item = &'a str> {
        g.edges
            .iter()
            .filter(move |e| e.to_node == n.node_id && e.to_port == "figures_in")
            .map(|e| e.from_node.as_str())
    }
    /// Leave unchanged captions attached to their own charts when repairing
    /// an edited graph. This draft is not applied until the user commits it.
    pub fn draft(g: &Workflow, n: &Node, cfg: &Value) -> Vec<Self> {
        let mut saved = Self::decode(cfg).unwrap_or_default();
        let inputs: Vec<_> = Self::sources(g, n).collect();
        saved.retain(|s| inputs.contains(&s.source.as_str()));
        for source in inputs {
            if saved.len() >= Self::MAX {
                break;
            }
            if !saved.iter().any(|s| s.source == source) {
                saved.push(Self {
                    source: source.into(),
                    caption: String::new(),
                });
            }
        }
        saved
    }
    pub(crate) fn resolve(g: &Workflow, n: &Node) -> Result<Vec<Self>> {
        let sources = Self::sources(g, n).collect::<Vec<_>>();
        ensure!(
            (1..=Self::MAX).contains(&sources.len()),
            "请连接 1 至 {} 个独立图表节点",
            Self::MAX
        );
        ensure!(n.config["panel_layout"].is_string(), "请重新保存面板设置");
        let slots = Self::decode(&n.config)?;
        if slots.is_empty() {
            let draft = Self::draft(g, n, &n.config);
            ensure!(draft.len() == sources.len(), "组合报告含重复来源");
            return Ok(draft);
        }
        ensure!(
            slots.len() == sources.len()
                && slots.iter().all(|s| sources.contains(&s.source.as_str())),
            "接入图表已改变。请重新打开组合报告，核对顺序和图注后应用修改。"
        );
        Ok(slots)
    }
    pub(crate) fn remap(n: &mut Node, ids: &HashMap<&str, String>) -> Result<()> {
        if n.node_type != "compose_report" {
            return Ok(());
        }
        let mut slots = Self::decode(&n.config)?;
        for s in &mut slots {
            if let Some(new) = ids.get(s.source.as_str()) {
                s.source.clone_from(new);
            }
        }
        n.config["panel_layout"] = Self::encode(&slots)?;
        Ok(())
    }
}
