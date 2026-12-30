//! Explain structural differences only. Corpus, file and model identities
//! remain the responsibility of the execution transaction and its caches.
use super::{BindingReport, NodeBinding};
use crate::{
    model::{field, rows},
    workflow::Workflow,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn settings(now: &NodeBinding, then: &Value) -> Vec<String> {
    let mut diff = vec![];
    let inputs = rows(&then["inputs"]);
    if inputs.len() != now.inputs.len()
        || now.inputs.iter().zip(inputs).any(|(i, old)| {
            old["port"] != i.port
                || old["outlet"] != i.outlet
                || i.source.as_deref() != old["source"].as_str()
        })
    {
        diff.push("输入来源、端口或顺序已变".into());
    }
    let old: HashMap<_, _> = rows(&then["parameters"])
        .iter()
        .map(|p| (field(p, "key"), p))
        .collect();
    let mut effective = false;
    for p in &now.parameters {
        let Some(prev) = old.get(p.key.as_str()) else {
            continue;
        };
        if prev["value"] != p.value {
            effective = true;
            diff.push(format!(
                "{} · {} → {}",
                p.label,
                field(prev, "value"),
                p.value
            ));
        }
    }
    if !then["configuration"].is_string() || now.configuration.is_empty() {
        diff.push("缺少当时的配置摘要，无法逐项确认".into());
    } else if then["configuration"] != now.configuration && !effective {
        diff.push("已保存的设置有变动。请检查文本、来源选择和未启用项。".into());
    }
    if then["engine"]
        .as_str()
        .is_some_and(|v| !v.is_empty() && v != now.engine)
    {
        diff.push("引擎版本已变".into());
    }
    diff
}
impl BindingReport {
    /// Compare a recompiled draft with only this run's node records. Ignore
    /// position, labels, other branches and presentation-only component state.
    pub fn changes(&self, draft: &Workflow, run: &Value, node_id: &str) -> Vec<[String; 2]> {
        if run["workflow_id"] != draft.workflow_id {
            return vec![["工作流".into(), "来自不同工作流，无法逐节点对照。".into()]];
        }
        let past: HashMap<_, _> = rows(&run["node_runs"])
            .iter()
            .map(|v| (field(v, "node_id"), v))
            .collect();
        let nodes: HashMap<_, _> = draft
            .nodes
            .iter()
            .map(|n| (n.node_id.as_str(), n))
            .collect();
        let mut pending = vec![node_id];
        let mut visited = HashSet::new();
        let mut changed = vec![];
        let mut dictionary = false;
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(current) = self.nodes.get(id) else {
                continue;
            };
            let Some(node) = nodes.get(id) else { continue };
            let mut diff = match past.get(id) {
                Some(v) if v["node_type"] == node.node_type && v["binding"].is_object() => {
                    settings(current, &v["binding"])
                }
                _ => vec!["该次运行没有同一节点的可比记录".into()],
            };
            if !diff.is_empty() {
                if diff.len() > 5 {
                    let rest = diff.len() - 5;
                    diff.truncate(5);
                    diff.push(format!("另有 {rest} 处变化，可打开节点核对。"));
                }
                changed.push([
                    format!(
                        "{} · {}",
                        if id == node_id { "本步" } else { "上游" },
                        node.label
                    ),
                    diff.join("\n"),
                ]);
            }
            pending.extend(current.inputs.iter().filter_map(|i| i.source.as_deref()));
            // The dictionary can affect normalization and segmentation even
            // without an explicit apply-rules edge in this ancestry.
            if !dictionary
                && matches!(
                    node.node_type.as_str(),
                    "tokenize" | "normalize_text" | "apply_dictionary_rules"
                )
            {
                dictionary = true;
                let resource = |kind: &str| super::super::plan::RESOURCES.contains(&kind);
                pending.extend(
                    draft
                        .nodes
                        .iter()
                        .filter(|n| resource(&n.node_type) && !n.bypassed())
                        .map(|n| n.node_id.as_str()),
                );
                if past.iter().any(|(key, v)| {
                    resource(field(v, "node_type")) && !self.nodes.contains_key(*key)
                }) {
                    changed.push(["词表输入".into(), "当时参与的词表节点已停用或移除。".into()]);
                }
            }
        }
        if changed.len() > 12 {
            let extra = changed.len() - 12;
            changed.truncate(12);
            changed.push([
                "其他上游".into(),
                format!("另有 {extra} 个节点，请展开流程核对。"),
            ]);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::super::Input;
    use super::*;
    use crate::workflow::Node;
    use serde_json::json;

    #[test]
    fn traces_only_real_parents_and_detects_equal_length_private_text_changes() {
        let draft = Workflow {
            workflow_id: "abc".into(),
            nodes: ["root", "side", "view"]
                .into_iter()
                .map(|id| Node {
                    node_id: id.into(),
                    label: id.into(),
                    node_type: "table_input".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut report = BindingReport::default();
        for n in &draft.nodes {
            report.nodes.insert(
                n.node_id.clone(),
                NodeBinding {
                    configuration: textflow_compute::fingerprint("old").unwrap(),
                    ..Default::default()
                },
            );
        }
        report.nodes.get_mut("view").unwrap().inputs.push(Input {
            port: "table".into(),
            label: "table".into(),
            source: Some("root".into()),
            upstream: "root".into(),
            outlet: "values".into(),
            key: "values".into(),
            via: String::new(),
        });
        let history = json!({"workflow_id":"abc","node_runs":report.nodes.iter().map(|(id,b)|json!({
            "node_id":id,"node_type":"table_input","binding":b
        })).collect::<Vec<_>>()});
        report.nodes.get_mut("side").unwrap().configuration = "side".into();
        assert!(report.changes(&draft, &history, "view").is_empty());
        report.nodes.get_mut("root").unwrap().configuration =
            textflow_compute::fingerprint("new").unwrap();
        let diffs = report.changes(&draft, &history, "view");
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0][0].contains("root") && diffs[0][1].contains("变动"));
        report.nodes.get_mut("view").unwrap().inputs[0].source = Some("side".into());
        let diffs = report.changes(&draft, &history, "view");
        assert!(diffs[0][1].contains("端口"));
        assert!(diffs[1][0].contains("side"));
        assert!(!diffs.iter().any(|d| d[0].contains("root")));
    }
}
