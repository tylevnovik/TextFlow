//! Derive field suggestions from an individual wire. Walk only its upstream
//! graph and use empty frames, so opening a form never scans a user's corpus.
use crate::{
    model::field,
    workflow::{Node, Workflow},
};
use std::collections::HashMap;
use textflow_compute::frame::{self, Frame, Schema};

pub fn input_columns(
    g: &Workflow,
    id: &str,
    slot: usize,
    history: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    input_schema(g, id, slot, |id| Schema::known("", history(id))).columns
}
pub fn input_schema(
    g: &Workflow,
    id: &str,
    slot: usize,
    history: impl Fn(&str) -> Schema,
) -> Schema {
    let Some(n) = g.node(id) else {
        return Schema::default();
    };
    let port = match (n.node_type.as_str(), slot) {
        ("result_gate", 0) => "metric_table_in",
        ("result_gate", _) | ("manual_review_gate", _) => "payload_in",
        ("network_chart", 1) => "vertices_in",
        (k, 0) if frame::binary(k) => "left_table_in",
        (k, 1) if frame::binary(k) => "right_table_in",
        _ => "table_in",
    };
    let mut resolver = Resolver {
        g,
        cache: HashMap::new(),
        history: &history,
    };
    resolver.input(n, port, 0)
}
struct Resolver<'a> {
    g: &'a Workflow,
    cache: HashMap<(String, String), Schema>,
    history: &'a dyn Fn(&str) -> Schema,
}
impl Resolver<'_> {
    fn input(&mut self, n: &Node, inlet: &str, depth: usize) -> Schema {
        if depth > 128 {
            return Schema::default();
        }
        let g = self.g;
        let Some(e) = g
            .edges
            .iter()
            .find(|e| e.to_node == n.node_id && e.to_port == inlet)
        else {
            return Schema::default();
        };
        let Some(s) = g.node(&e.from_node).filter(|n| !n.bypassed()) else {
            return Schema::default();
        };
        let key = (s.node_id.clone(), e.from_port.clone());
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        self.cache.insert(key.clone(), Schema::default());
        let fields = self.output(s, &e.from_port, depth + 1);
        self.cache.insert(key, fields.clone());
        fields
    }
    fn output(&mut self, n: &Node, port: &str, depth: usize) -> Schema {
        let kind = n.node_type.as_str();
        let cfg = &n.config;
        if kind == "table_input" && !field(cfg, "artifact_id").is_empty() {
            return (self.history)(field(cfg, "artifact_id"));
        }
        let columns = self.columns(n, port, depth);
        let mut info = Schema::known(crate::workflow::key(port), columns);
        if let Some((first, second)) = inherited_ports(
            kind,
            port,
            self.g
                .edges
                .iter()
                .any(|e| e.to_node == n.node_id && e.to_port == "payload_in"),
        ) {
            let left = self.input(n, first, depth);
            let right = second
                .map(|inlet| self.input(n, inlet, depth))
                .unwrap_or_default();
            info.derive(kind, cfg, &left, &right);
        }
        info
    }
    fn columns(&mut self, n: &Node, port: &str, depth: usize) -> Vec<String> {
        let k = n.node_type.as_str();
        let cfg = &n.config;
        if k == "compose_report" {
            return textflow_files::ReportPanel::COLUMNS
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        if k.starts_with("wasm_") {
            // Saved metadata helps edit a project even while the exact module is absent.
            // It is never used to authorize a run or to validate its output.
            return n
                .outputs
                .iter()
                .find(|p| p.port_id == port)
                .and_then(|p| p.extra.get("columns")?.as_array())
                .into_iter()
                .flatten()
                .take(128)
                .filter_map(|v| v["key"].as_str().map(str::to_owned))
                .collect();
        }
        if let Some(op) = frame::object::operation(k) {
            return op
                .output_columns(cfg)
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        let known = frame::columns(crate::workflow::key(port));
        if !known.is_empty() {
            return known
                .iter()
                .filter(|&&s| {
                    s != "vector" || k != "semantic_embedding" || cfg["export_vectors"] != false
                })
                .map(|s| s.to_string())
                .collect();
        }
        match k {
            "document_metadata" => {
                serde_json::from_value::<textflow_compute::MetadataTable>(cfg.clone())
                    .ok()
                    .and_then(|p| p.columns().ok())
                    .unwrap_or_default()
            }
            "table_input" => super::pasted_columns(field(cfg, "table_text")).unwrap_or_default(),
            "result_gate" | "conditional_router" | "manual_review_gate" => {
                let payload = self
                    .g
                    .edges
                    .iter()
                    .any(|e| e.to_node == n.node_id && e.to_port == "payload_in");
                inherited_ports(k, port, payload)
                    .map(|(inlet, _)| self.input(n, inlet, depth).columns)
                    .unwrap_or_default()
            }
            _ if frame::output(k).is_some() || k == "join_results" => {
                let binary = frame::binary(k);
                let columns = self
                    .input(n, if binary { "left_table_in" } else { "table_in" }, depth)
                    .columns;
                if columns.is_empty()
                    || matches!(k, "filter_rows" | "sort_rows" | "unique_rows")
                    || (k == "fill_missing" && cfg["missing_mode"] != "flag")
                {
                    return columns;
                }
                let Ok(left) = Frame::new(columns, vec![]) else {
                    return vec![];
                };
                let right = if binary {
                    Frame::new(self.input(n, "right_table_in", depth).columns, vec![]).ok()
                } else {
                    None
                };
                frame::transform(k, cfg, &left, right.as_ref(), &Default::default())
                    .map(|f| f.columns)
                    .unwrap_or_default()
            }
            _ => vec![],
        }
    }
}

/// Only column-preserving paths may inherit a quantity. Other producers
/// (especially plugins and tables with familiar field names) start afresh.
pub(crate) fn inherited_ports(
    kind: &str,
    port: &str,
    payload: bool,
) -> Option<(&'static str, Option<&'static str>)> {
    Some(match kind {
        "word_cloud" | "ranking_chart" => ("terms_in", None),
        "map_terms" | "heatmap_chart" => ("table_in", None),
        "network_chart" => ("table_in", Some("vertices_in")),
        "result_gate" | "conditional_router" | "manual_review_gate"
            if port.ends_with("summary") =>
        {
            return None;
        }
        "result_gate" if !payload => ("metric_table_in", None),
        "result_gate" | "manual_review_gate" => ("payload_in", None),
        "conditional_router" => ("table_in", None),
        "append_rows" | "join_results" | "select_keys" => ("left_table_in", Some("right_table_in")),
        k if frame::STEPS.iter().any(|s| s.0 == k) && k != "term_set" => ("table_in", None),
        _ => return None,
    })
}
