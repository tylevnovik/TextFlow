use super::Plan;
use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Network, Options, Technology};

pub(super) const EXTRA: [&str; 7] = [
    "build_network",
    "graph_metrics",
    "community_detection",
    "main_path_analysis",
    "link_prediction",
    "technology_indicators",
    "technology_classification",
];

impl Plan {
    pub(super) fn compile_analysis(&self, o: &mut Options) -> Result<()> {
        self.require(
            "build_network",
            "cooccurrence_table_in",
            &["cooccurrence_analysis"],
        )?;
        for key in [
            "graph_metrics",
            "community_detection",
            "main_path_analysis",
            "link_prediction",
        ] {
            for port in ["graph_node_table_in", "graph_edge_table_in"] {
                self.require(key, port, &["build_network"])?;
            }
        }
        if self.has("build_network") {
            let mut config = self.config("build_network").clone();
            if let Some(map) = config.as_object_mut() {
                for key in textflow_compute::AnalysisTuning::parameters("build_network") {
                    map.remove(*key);
                }
            }
            let mut net: Network = serde_json::from_value(config)?;
            net.graph_metrics = self.has("graph_metrics");
            let value = |node: &str, key: &str, default: Value| {
                self.has(node)
                    .then(|| self.config(node).get(key).cloned().unwrap_or(default))
            };
            net.community_method = value(
                "community_detection",
                "community_method",
                json!("greedy_modularity"),
            )
            .map(serde_json::from_value)
            .transpose()?;
            net.main_path_mode = value(
                "main_path_analysis",
                "main_path_mode",
                json!("directed_citation_or_weighted_backbone"),
            )
            .map(serde_json::from_value)
            .transpose()?;
            net.link_prediction_top_n =
                value("link_prediction", "link_prediction_top_n", json!(200))
                    .map(serde_json::from_value)
                    .transpose()?;
            o.network = Some(net)
        }
        self.require(
            "technology_classification",
            "technology_indicator_table_in",
            &["technology_indicators"],
        )?;
        self.require(
            "technology_indicators",
            "term_year_table_in",
            &["term_year_analysis"],
        )?;
        if self.has("technology_indicators") {
            let metrics = self
                .producer("technology_indicators", "graph_metric_table_in")
                .is_some();
            if metrics {
                self.require(
                    "technology_indicators",
                    "graph_metric_table_in",
                    &["graph_metrics"],
                )?;
            }
            let year = &self.config("technology_indicators")["indicator_current_year"];
            let year = if year.is_null() {
                let now = time::OffsetDateTime::now_utc();
                now.to_offset(time::UtcOffset::local_offset_at(now).unwrap_or(time::UtcOffset::UTC))
                    .year() as i64
            } else {
                serde_json::from_value(year.clone())?
            };
            o.technology = Some(Technology {
                indicator_current_year: year,
                use_graph_metrics: metrics,
                classification: self
                    .node("technology_classification")
                    .map(|n| serde_json::from_value(n.config.clone()))
                    .transpose()?,
            })
        }
        Ok(())
    }
}
