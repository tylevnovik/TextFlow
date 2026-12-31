//! Resolve missing, mandatory graph edges without guessing a research choice.
//! A proposal is evaluated on the unchanged graph. Accepting it is one undoable
//! edit. Rechecking on commit prevents stale pickers observing a different graph.
use super::{ConnectionRoute, Edge, Node, Port, Workflow};
use crate::model::Workspace;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Default)]
pub struct Wiring {
    pub automatic: Vec<Edge>,
    /// Alternatives for one required input, or a mutually exclusive group.
    pub choices: Vec<Vec<Edge>>,
}

impl Edge {
    pub fn reason(&self) -> Option<&str> {
        self.extra.get("binding_reason").and_then(Value::as_str)
    }
}

impl Node {
    fn selector(&self, port: &Port) -> Option<&str> {
        let key = match (self.node_type.as_str(), port.port_id.as_str()) {
            ("join_results", "left_table_in") => "left_artifact",
            ("join_results", "right_table_in") => "right_artifact",
            ("result_gate", "metric_table_in") => "metric_artifact",
            _ => return None,
        };
        self.config[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Only supply required data. Optional observations can change the meaning
    /// of a study and have to be connected by the researcher.
    fn mandatory(&self, port: &Port) -> bool {
        if let Some(format) = self.node_type.strip_prefix("save_")
            && self.config[format!("export_{format}")] == false
        {
            return false;
        }
        match (self.node_type.as_str(), port.port_id.as_str()) {
            ("network_chart", "vertices_in") => self.config["plot_mode"] == "fixed",
            ("technology_indicators", "graph_metric_table_in")
            | ("result_gate", "payload_in")
            | ("merge_corpora", _) => false,
            ("conditional_router", input) => {
                let table = matches!(
                    self.config["source_kind"].as_str(),
                    Some("table_field" | "comparison_result")
                );
                table == (input == "table_in")
            }
            _ => port.extra.get("optional") != Some(&Value::Bool(true)),
        }
    }
}

impl Workflow {
    pub fn wiring(&self, ws: &Workspace) -> Wiring {
        self.wiring_while(ws, || true)
    }

    /// Interruption discards every proposal, including automatic edits.
    pub fn wiring_while(&self, ws: &Workspace, proceed: impl Fn() -> bool) -> Wiring {
        self.wiring_for(ws, None, proceed)
    }

    /// A promotion may attach the new consumer. Do not silently repair or
    /// even search for missing inputs on unrelated branches of the draft.
    pub(crate) fn wiring_for(
        &self,
        ws: &Workspace,
        target_id: Option<&str>,
        proceed: impl Fn() -> bool,
    ) -> Wiring {
        let mut proposed = Vec::new();
        let mut choices = Vec::new();
        let linked: HashSet<_> = self
            .edges
            .iter()
            .map(|e| (e.to_node.as_str(), e.to_port.as_str()))
            .collect();
        let producers: Vec<_> = self
            .nodes
            .iter()
            .filter(|s| !s.bypassed())
            .flat_map(|s| s.outputs.iter().map(move |o| (s, o)))
            .collect();
        for target in self.nodes.iter().filter(|n| {
            target_id.is_none_or(|id| id == n.node_id) && !n.bypassed() && !n.inputs.is_empty()
        }) {
            let bound = |i: &Port| linked.contains(&(target.node_id.as_str(), i.port_id.as_str()));
            let alternate = target.node_type == "institution_topic_analysis";
            if alternate && target.inputs.iter().any(bound) {
                continue;
            }
            let mut group = Vec::new();
            for input in target
                .inputs
                .iter()
                .filter(|i| !bound(i) && target.mandatory(i))
            {
                let selector = target.selector(input);
                let mut options = Vec::new();
                for &(source, output) in &producers {
                    if !proceed() {
                        return Wiring::default();
                    }
                    if source.node_id == target.node_id
                        || !ws.port_compatibility.can_link(output, input)
                        || !matches!(
                            self.connection_route(ws, source, output, target, input),
                            Ok(ConnectionRoute::Direct)
                        )
                    {
                        continue;
                    }
                    // Do not silently use the already-wired side of a binary
                    // operator as its other side. Self-joins are manual.
                    if matches!(input.port_id.as_str(), "left_table_in" | "right_table_in")
                        && self.edges.iter().any(|e| {
                            e.to_node == target.node_id
                                && e.from_node == source.node_id
                                && e.from_port == output.port_id
                        })
                    {
                        continue;
                    }
                    let edge = Edge {
                        from_node: source.node_id.clone(),
                        from_port: output.port_id.clone(),
                        to_node: target.node_id.clone(),
                        to_port: input.port_id.clone(),
                        ..Default::default()
                    };
                    options.push(edge);
                }
                if alternate {
                    group.extend(options);
                    continue;
                }
                let matches: Vec<_> = options
                    .iter()
                    .filter(|e| selector.is_none_or(|s| s == key(&e.from_port)))
                    .collect();
                let bilateral =
                    matches!(input.port_id.as_str(), "left_table_in" | "right_table_in")
                        && target
                            .inputs
                            .iter()
                            .all(|p| !bound(p) && target.selector(p).is_none());
                if let [only] = matches.as_slice()
                    && !bilateral
                {
                    let mut edge = (*only).clone();
                    let why = selector.map_or_else(
                        || format!("只有这项输出可以接入「{}」", input.label),
                        |s| format!("指定表名 {s} 只有一个来源"),
                    );
                    edge.extra.insert(
                        "binding_reason".into(),
                        Value::String(format!("自动接线 · {why}")),
                    );
                    proposed.push(edge);
                } else if !options.is_empty() {
                    choices.push(options);
                }
            }
            if let [only] = group.as_mut_slice() {
                only.extra.insert(
                    "binding_reason".into(),
                    Value::String("自动接线 · 唯一可用的聚类类型，统计方式见参数".into()),
                );
                proposed.append(&mut group);
            } else if !group.is_empty() {
                choices.push(group);
            }
        }
        // Evaluate the simultaneous proposals before accepting any. Never pick
        // one orientation of a cycle based on canvas or storage order.
        if proposed.len() > 1 {
            let mut combined = Workflow {
                edges: self.edges.clone(),
                ..Default::default()
            };
            combined.edges.extend(proposed.iter().cloned());
            proposed.retain(|e| !combined.cyclic(&e.from_node, &e.to_node));
        }
        Wiring {
            automatic: proposed,
            choices,
        }
    }

    pub fn with_wires(&self, ws: &Workspace, edges: &[Edge]) -> Result<Self> {
        let mut next = self.clone();
        for edge in edges {
            let (a, o, b, i) = next.ports(edge)?;
            ensure!(
                next.connection_route(ws, a, o, b, i)? == ConnectionRoute::Direct,
                "连接路径已变化，请重新检查"
            );
            next.connect(
                &edge.from_node,
                &edge.from_port,
                &edge.to_node,
                &edge.to_port,
                &ws.port_compatibility,
            )?;
            if let Some(reason) = edge.reason() {
                next.edges
                    .last_mut()
                    .unwrap()
                    .extra
                    .insert("binding_reason".into(), Value::String(reason.into()));
            }
        }
        Ok(next)
    }
}

pub(crate) fn key(port: &str) -> &str {
    match port {
        "feature_term_table" => "selected_feature_terms",
        "keyword_table" => "keyword_result",
        "keyword_cluster_table" => "keyword_cluster_result",
        "institution_keyword_table" => "institution_keyword_cooccurrence",
        "institution_topic_table" => "institution_topic_cooccurrence",
        "document_cluster_table" => "clustering_result",
        "group_metric_table" => "group_compare_table",
        "time_bucket_table" => "time_bucket_assignments",
        "split_assignment_table" => "split_assignments",
        "route_summary" => "conditional_route_summary",
        "gate_summary" => "result_gate_summary",
        other => other,
    }
}
