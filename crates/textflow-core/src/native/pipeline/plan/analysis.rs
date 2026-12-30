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
            if let Some(n) = self.node("main_path_analysis")
                && n.config
                    .get("main_path_mode")
                    .is_some_and(|v| v != "cooccurrence_backbone")
            {
                return Err(super::super::check::failure(
                    n,
                    "共现词对没有引用方向。请选用共现骨干，或从有方向的边表计算有向路径。".into(),
                ));
            }
            net.main_path_mode = value(
                "main_path_analysis",
                "main_path_mode",
                json!("cooccurrence_backbone"),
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
            let n = self
                .node("technology_indicators")
                .expect("enabled indicator node");
            let year = n.config["indicator_current_year"]
                .as_i64()
                .filter(|y| (1..=9999).contains(y))
                .ok_or_else(|| {
                    super::super::check::failure(
                        n,
                        "请在技术指标中填写固定的基准年份，取值范围为 1 到 9999。".into(),
                    )
                })?;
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
