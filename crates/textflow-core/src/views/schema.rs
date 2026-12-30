//! Derive field suggestions from an individual wire. Walk only its upstream
//! graph and use empty frames, so opening a form never scans a user's corpus.
use crate::{
    model::field,
    workflow::{Node, Workflow},
};
use std::collections::HashMap;
use textflow_compute::frame::{self, Frame};

pub fn input_columns(
    g: &Workflow,
    id: &str,
    slot: usize,
    history: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    let Some(n) = g.node(id) else { return vec![] };
    let port = match (n.node_type.as_str(), slot) {
        ("result_gate", 0) => "metric_table_in",
        ("result_gate", _) | ("manual_review_gate", _) => "payload_in",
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
    cache: HashMap<(String, String), Vec<String>>,
    history: &'a dyn Fn(&str) -> Vec<String>,
}
impl Resolver<'_> {
    fn input(&mut self, n: &Node, inlet: &str, depth: usize) -> Vec<String> {
        if depth > 128 {
            return vec![];
        }
        let g = self.g;
        let Some(e) = g
            .edges
            .iter()
            .find(|e| e.to_node == n.node_id && e.to_port == inlet)
        else {
            return vec![];
        };
        let Some(s) = g.node(&e.from_node).filter(|n| !n.bypassed()) else {
            return vec![];
        };
        let key = (s.node_id.clone(), e.from_port.clone());
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        self.cache.insert(key.clone(), vec![]);
        let fields = self.output(s, &e.from_port, depth + 1);
        self.cache.insert(key, fields.clone());
        fields
    }
    fn output(&mut self, n: &Node, port: &str, depth: usize) -> Vec<String> {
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
        let known = frame::columns(match port {
            "time_bucket_table" => "time_bucket_assignments",
            "split_assignment_table" => "split_assignments",
            "keyword_table" => "keyword_result",
            "keyword_cluster_table" => "keyword_cluster_result",
            "document_cluster_table" => "clustering_result",
            "feature_term_table" => "selected_feature_terms",
            "institution_keyword_table" => "institution_keyword_cooccurrence",
            "institution_topic_table" => "institution_topic_cooccurrence",
            other => other,
        });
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
            "table_input" => {
                let id = field(cfg, "artifact_id");
                if !id.is_empty() {
                    return (self.history)(id);
                }
                super::pasted_columns(field(cfg, "table_text")).unwrap_or_default()
            }
            "result_gate" | "conditional_router" | "manual_review_gate"
                if !port.ends_with("summary") =>
            {
                let inlet = match k {
                    "conditional_router" => "table_in",
                    "result_gate"
                        if !self
                            .g
                            .edges
                            .iter()
                            .any(|e| e.to_node == n.node_id && e.to_port == "payload_in") =>
                    {
                        "metric_table_in"
                    }
                    _ => "payload_in",
                };
                self.input(n, inlet, depth)
            }
            _ if frame::output(k).is_some() || k == "join_results" => {
                let binary = frame::binary(k);
                let columns =
                    self.input(n, if binary { "left_table_in" } else { "table_in" }, depth);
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
                    Frame::new(self.input(n, "right_table_in", depth), vec![]).ok()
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
