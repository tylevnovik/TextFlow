//! A single compact graph is shared across network operators. Edges entering
//! this module are unique pairs from the co-occurrence kernel.
mod communities;
pub(crate) mod external;
mod leiden;
mod links;
mod metrics;
mod paths;

use crate::{Cooccurrence, StageRun, Tables};
use anyhow::{Result, ensure};
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    time::Instant,
};
use textflow_kernels::runtime;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Community {
    GreedyModularity,
    LabelPropagation,
    Leiden,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backbone {
    DirectedCitationOrWeightedBackbone,
    CooccurrenceBackbone,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    pub min_edge_weight: usize,
    pub max_edges: usize,
    pub graph_metrics: bool,
    pub community_method: Option<Community>,
    pub main_path_mode: Option<Backbone>,
    pub link_prediction_top_n: Option<usize>,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            min_edge_weight: 1,
            max_edges: 5000,
            graph_metrics: false,
            community_method: None,
            main_path_mode: None,
            link_prediction_top_n: None,
        }
    }
}

struct Graph<'a> {
    control: crate::RunControl,
    terms: Vec<&'a str>,
    edges: Vec<(usize, usize, f64)>,
    adj: Vec<Vec<(usize, f64)>>,
}
/// Heap priority for finite distances and gains. Keep decimal edge scores
/// throughout; never quantize them to integer counts for graph algorithms.
#[derive(Clone, Copy, Debug)]
struct Real(f64);
impl PartialEq for Real {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Real {}
impl PartialOrd for Real {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Real {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

fn weight(value: f64) -> Value {
    if value.fract() == 0. && value <= usize::MAX as f64 {
        json!(value as usize)
    } else {
        json!(value)
    }
}
fn round(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}
impl<'a> Graph<'a> {
    #[cfg(test)]
    fn from_edges(edges: &[(&'a str, &'a str, usize)]) -> Self {
        Self::from_weights(
            &edges
                .iter()
                .map(|&(a, b, w)| (a, b, w as f64))
                .collect::<Vec<_>>(),
        )
    }
    fn from_weights(edges: &[(&'a str, &'a str, f64)]) -> Self {
        let mut terms = edges
            .iter()
            .flat_map(|&(u, v, _)| [u, v])
            .collect::<Vec<_>>();
        terms.sort_unstable();
        terms.dedup();
        let index = terms
            .iter()
            .enumerate()
            .map(|(i, &term)| (term, i))
            .collect::<HashMap<_, _>>();
        let mut adj = vec![vec![]; terms.len()];
        let edges = edges
            .iter()
            .map(|&(a, b, w)| {
                let (u, v) = (index[a], index[b]);
                adj[u].push((v, w));
                adj[v].push((u, w));
                (u, v, w)
            })
            .collect();
        for row in &mut adj {
            row.sort_unstable_by_key(|edge| edge.0)
        }
        Self {
            terms,
            edges,
            adj,
            control: Default::default(),
        }
    }
    fn new(
        input: &'a [Cooccurrence],
        options: &Network,
        cfg: &crate::AnalysisTuning,
    ) -> (Self, Vec<Value>, usize) {
        let scores = !cfg.binary_edges && cfg.edge_source == crate::tuning::EdgeSource::Score;
        let mut excluded = 0;
        let mut order = IndexSet::<&str>::new();
        let mut edges = std::collections::BinaryHeap::new();
        for (i, pair) in input.iter().enumerate() {
            let weight = pair.cooccurrence_count;
            if weight < options.min_edge_weight
                || weight == 0
                || pair.term_a == pair.term_b
                || pair.term_a.is_empty()
                || pair.term_b.is_empty()
            {
                continue;
            }
            let strength = if scores { pair.score } else { weight as f64 };
            if !strength.is_finite() || strength <= 0. {
                excluded += 1;
                continue;
            }
            let a = order.insert_full(&pair.term_a).0;
            let b = order.insert_full(&pair.term_b).0;
            // Legacy undirected tables emit an edge from its first inserted
            // endpoint. At a weight tie, preserve this traversal order.
            let candidate = (Reverse(Real(strength)), a.min(b), i, a.max(b));
            if edges.len() < options.max_edges {
                edges.push(candidate)
            } else if let Some(mut last) = edges.peek_mut()
                && candidate < *last
            {
                *last = candidate;
            }
        }
        let pairs = edges
            .into_sorted_vec()
            .into_iter()
            .map(|(Reverse(weight), a, _, b)| {
                (
                    *order.get_index(a).unwrap(),
                    *order.get_index(b).unwrap(),
                    if cfg.binary_edges { 1. } else { weight.0 },
                )
            })
            .collect::<Vec<_>>();
        drop(order);
        let graph = Self::from_weights(&pairs);
        // Only retained edges contribute to degree, just as in graph metrics.
        let nodes = graph
            .terms
            .iter()
            .zip(&graph.adj)
            .map(|(&term, neighbors)| json!({"term":term,"degree":neighbors.len()}))
            .collect();
        (graph, nodes, excluded)
    }
}
fn timed(
    name: &'static str,
    g: &Graph<'_>,
    f: impl FnOnce() -> Vec<Value>,
) -> (Vec<Value>, StageRun) {
    let start = Instant::now();
    let rows = if g.control.should_abort_work() {
        Vec::new()
    } else {
        f()
    };
    let info = StageRun::elapsed(start, name, g.terms.len(), rows.len());
    (rows, info)
}

impl Network {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.max_edges > 0 && self.min_edge_weight > 0,
            "边数上限和最低权重须为正数"
        );
        ensure!(
            !matches!(
                self.main_path_mode,
                Some(Backbone::DirectedCitationOrWeightedBackbone)
            ),
            "共现词对没有引用方向。请使用无向共现骨干，或提供有向边表。"
        );
        ensure!(
            self.link_prediction_top_n != Some(0),
            "预测链接数量必须为正数"
        );
        Ok(())
    }
    pub(crate) fn run(
        &self,
        t: &mut Tables,
        steps: &mut BTreeMap<String, StageRun>,
        control: &crate::RunControl,
        cfg: &crate::AnalysisTuning,
    ) {
        let start = Instant::now();
        let (mut graph, nodes, excluded) = Graph::new(&t.cooccurrence_table, self, cfg);
        let source = if cfg.binary_edges {
            "binary"
        } else if cfg.edge_source == crate::tuning::EdgeSource::Score {
            "score"
        } else {
            "count"
        };
        graph.control = control.clone();
        let g = &graph;
        t.extra.insert("graph_node_table", nodes);
        t.extra.insert(
            "graph_edge_table",
            g.edges
                .iter()
                .map(|&(u, v, w)| {
                    let mut edge =
                        json!({"term_a":g.terms[u],"term_b":g.terms[v],"weight":weight(w)});
                    if source == "score" {
                        edge["edge_source"] = source.into();
                    }
                    edge
                })
                .collect(),
        );
        let mut info = StageRun::elapsed(
            start,
            if cfg.binary_edges {
                "按共现次数筛边并生成无权网络"
            } else if source == "score" {
                "按正关联分值构建网络"
            } else {
                "按共现次数构建网络"
            },
            t.cooccurrence_table.len(),
            g.edges.len(),
        );
        let parallel = g.edges.len() >= 256 && runtime::threads() > 1 && control.overlap_branches();
        info.details = json!({"nodes":g.terms.len(),"edges":g.edges.len(),"parallel":parallel,
            "edge_source":source,"cooccurrence_score":cfg.cooccurrence_score,"excluded_nonpositive":excluded,
            "zero_weight_policy":"skip","min_edge_weight":self.min_edge_weight,"max_edges":self.max_edges});
        steps.insert("build_network".into(), info);
        let metrics = || {
            self.graph_metrics.then(|| {
                let (rows, mut info) = timed(
                    if cfg.unweighted_paths {
                        "PageRank · 无权介数 · 接近中心性"
                    } else if cfg.path_distance == crate::tuning::PathDistance::Inverse {
                        "PageRank · 倒数距离介数与接近中心性"
                    } else {
                        "PageRank · 加权介数 · 接近中心性"
                    },
                    g,
                    || metrics::metrics(g, cfg),
                );
                info.details = metrics::audit(g, cfg);
                (rows, info)
            })
        };
        let groups = || {
            self.community_method.map(|method| {
                let mut details = Value::Null;
                let (rows, mut info) = timed(
                    match method {
                        Community::GreedyModularity => "加权贪心模块度",
                        Community::LabelPropagation => "标签传播",
                        Community::Leiden => "Leiden · 加权模块度",
                    },
                    g,
                    || {
                        let mut rows = communities::detect(g, method, cfg, &mut details);
                        if cfg.community_min_size > 1 {
                            rows.retain(|row| {
                                row["community_size"].as_u64().unwrap_or_default()
                                    >= cfg.community_min_size as u64
                            });
                        }
                        rows
                    },
                );
                info.details = details;
                (rows, info)
            })
        };
        let path = || {
            self.main_path_mode.map(|_|{
                let (mut rows,mut info)=timed("共现网络最大生成森林",g,|| paths::path(g,Backbone::CooccurrenceBackbone));
                let total=rows.len();
                if cfg.path_limit>0 { rows.truncate(cfg.path_limit); }
                info.output_count=rows.len();
                info.details=json!({"algorithm":"kruskal_maximum_spanning_forest","directed":false,"total_edges":total,"returned_edges":rows.len(),
                    "interpretation":"无向共现强边，排列顺序没有引证含义"});
                (rows,info)
            })
        };
        let links = || {
            self.link_prediction_top_n.map(|n| {
                timed(
                    match cfg.link_metric {
                        crate::tuning::LinkMetric::Jaccard => {
                            "共同邻居与 Jaccard 系数 · 全局 Top K"
                        }
                        crate::tuning::LinkMetric::Dice => "共同邻居与 Dice 系数 · 全局 Top K",
                        crate::tuning::LinkMetric::Overlap => "共同邻居与重叠系数 · 全局 Top K",
                    },
                    g,
                    || links::predict(g, n, cfg),
                )
            })
        };
        let ((a, b), (c, d)) = if parallel {
            runtime::install(|| {
                rayon::join(|| rayon::join(metrics, groups), || rayon::join(path, links))
            })
        } else {
            ((metrics(), groups()), (path(), links()))
        };
        for (kind, key, data) in [
            ("graph_metrics", "graph_metric_table", a),
            ("community_detection", "community_table", b),
            ("main_path_analysis", "main_path_table", c),
            ("link_prediction", "link_prediction_table", d),
        ] {
            if let Some((rows, info)) = data {
                t.extra.insert(key, rows);
                steps.insert(kind.to_string(), info);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn association_network_skips_nonpositive_scores_and_keeps_precision() {
        let mut t = Tables {
            cooccurrence_table: [
                ("a", "b", 0.75),
                ("b", "c", 0.125),
                ("c", "a", -0.25),
                ("c", "d", 0.),
            ]
            .map(|(a, b, s)| Cooccurrence {
                term_a: a.into(),
                term_b: b.into(),
                score: s,
                cooccurrence_count: 3,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        let cfg = crate::AnalysisTuning {
            edge_source: crate::tuning::EdgeSource::Score,
            ..Default::default()
        };
        let mut ops = BTreeMap::new();
        Network {
            graph_metrics: true,
            community_method: Some(Community::Leiden),
            ..Default::default()
        }
        .run(&mut t, &mut ops, &Default::default(), &cfg);
        let edges = &t.extra["graph_edge_table"];
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[1]["weight"], 0.125);
        assert_eq!(ops["build_network"].details["excluded_nonpositive"], 2);
        assert_eq!(ops["build_network"].details["edge_source"], "score");
        assert_eq!(ops["community_detection"].details["leiden_restarts"], 3);
    }
    #[test]
    fn capped_graph_degrees_match_retained_edges_and_metrics_even_at_a_weight_tie() {
        for binary_edges in [false, true] {
            let mut tables = Tables {
                cooccurrence_table: [
                    ("delta", "omega", 9),
                    ("alpha", "omega", 5),
                    ("beta", "delta", 5),
                    ("delta", "epsilon", 4),
                    ("omega", "zeta", 1),
                ]
                .map(|(a, b, count)| Cooccurrence {
                    term_a: a.into(),
                    term_b: b.into(),
                    cooccurrence_count: count,
                    score: count as f64,
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            };
            let network = Network {
                min_edge_weight: 2,
                max_edges: 2,
                graph_metrics: true,
                ..Default::default()
            };
            let tuning = crate::AnalysisTuning {
                binary_edges,
                ..Default::default()
            };
            network.run(
                &mut tables,
                &mut BTreeMap::new(),
                &Default::default(),
                &tuning,
            );
            // The later tied pair wins because delta was inserted first.
            let edges = &tables.extra["graph_edge_table"];
            assert_eq!(
                edges,
                &[
                    json!({"term_a":"delta","term_b":"omega","weight":if binary_edges {1} else {9}}),
                    json!({"term_a":"delta","term_b":"beta","weight":if binary_edges {1} else {5}}),
                ]
            );
            for key in ["graph_node_table", "graph_metric_table"] {
                let degrees = tables.extra[key]
                    .iter()
                    .map(|row| {
                        (
                            row["term"].as_str().unwrap(),
                            row["degree"].as_u64().unwrap(),
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(degrees, [("beta", 1), ("delta", 2), ("omega", 1)], "{key}");
            }
        }
    }
}
