//! The catalog stays project independent. Resolve suggestions just once when
//! inserting a node or explicitly resetting its controls, never during load.
use super::CatalogEntry;
use crate::model::Corpus;
use serde_json::{Value, json};

impl CatalogEntry {
    pub(super) fn default_config(&self) -> Value {
        Value::Object(
            self.params
                .iter()
                .map(|p| {
                    // A default table name cannot establish left and right roles.
                    let value = if matches!(
                        (self.kind.as_str(), p.param_id.as_str()),
                        ("join_results", "left_artifact" | "right_artifact")
                            | ("result_gate", "metric_artifact")
                    ) {
                        Value::String(String::new())
                    } else {
                        p.default_value.clone()
                    };
                    (p.param_id.clone(), value)
                })
                .collect(),
        )
    }

    /// Use only precomputed, bounded projections. No document scan on the UI thread.
    pub fn initial_config(&self, corpus: &Corpus) -> Value {
        let mut config = self.default_config();
        let kind = self.kind.as_str();
        // Historical workflows with no space field stay on their 2-D
        // diagnostic. Fresh evaluations measure the vectors used for fitting.
        if kind == "cluster_evaluation" && config.get("evaluation_space").is_some() {
            config["evaluation_space"] = json!("tfidf");
            config["evaluation_distance"] = json!("cosine");
        }
        // The historical wire default counts a whole institution field as
        // one group. New nodes use one full count per listed institution.
        for key in ["institution_keyword_counting", "institution_topic_counting"] {
            if config.get(key).is_some() {
                config[key] = json!("full");
            }
        }
        let filter = matches!(kind, "conditional_router" | "filter_by_metadata");
        if !filter && !matches!(kind, "group_compare" | "keyness_analysis") {
            return config;
        }

        let (dimension, top) = corpus.top_sources();
        let mut top = top
            .iter()
            .map(|(s, _)| s.as_str())
            .filter(|s| !s.trim().is_empty());
        let first = top.next();
        let second = top.find(|s| Some(s.trim()) != first.map(str::trim));
        let (field, first, second) = match (first, second, corpus.years()) {
            (Some(a), Some(b), _) => (dimension, a, Some(b)),
            (_, _, [(a, _), (b, _), ..]) => ("year", a.as_str(), Some(b.as_str())),
            (Some(a), _, _) => (dimension, a, None),
            (_, _, [(a, _)]) => ("year", a.as_str(), None),
            _ => return config,
        };
        if filter {
            config["field"] = json!(field);
            // A comma in a journal title is part of the value, not a delimiter.
            config["values"] = json!([first]);
        } else {
            config["group_field"] = json!(field);
            config["baseline_group"] = json!(first.trim());
            if kind == "keyness_analysis"
                && let Some(second) = second
            {
                config["comparison_group"] = json!(second.trim());
            }
        }
        config
    }
}
