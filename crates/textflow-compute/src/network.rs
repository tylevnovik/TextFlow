//! A single compact graph is shared across network operators. Edges entering
//! this module are unique pairs from the co-occurrence kernel.
mod communities;
mod links;
mod metrics;
mod paths;

use crate::{Cooccurrence, StageRun, Tables};
use anyhow::{Result, ensure};
use indexmap::IndexMap;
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
    edges: Vec<(usize, usize, usize)>,
    adj: Vec<Vec<(usize, usize)>>,
}
fn round(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}
impl<'a> Graph<'a> {
    fn from_edges(edges: &[(&'a str, &'a str, usize)]) -> Self {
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
    fn new(input: &'a [Cooccurrence], options: &Network) -> (Self, Vec<Value>) {
        let mut degrees = IndexMap::<&str, usize>::new();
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
            let mut enter = |name: &'a str| {
                let slot = degrees.entry(name);
                let index = slot.index();
                *slot.or_default() += 1;
                index
            };
            let (a, b) = (enter(&pair.term_a), enter(&pair.term_b));
            // Legacy undirected tables emit an edge from its first inserted
            // endpoint. At a weight tie, preserve this traversal order.
            let candidate = (Reverse(weight), a.min(b), i, a.max(b));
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
                    *degrees.get_index(a).unwrap().0,
                    *degrees.get_index(b).unwrap().0,
                    weight,
                )
            })
            .collect::<Vec<_>>();
        let graph = Self::from_edges(&pairs);
        let nodes = graph
            .terms
            .iter()
            .map(|&term| json!({"term":term,"degree":degrees[term]}))
            .collect();
        (graph, nodes)
    }
}
fn timed(
    name: &'static str,
    g: &Graph<'_>,
    f: impl FnOnce() -> Vec<Value>,
) -> (Vec<Value>, StageRun) {
    let start = Instant::now();
    let rows = f();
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
    ) {
        let start = Instant::now();
        let (mut graph, nodes) = Graph::new(&t.cooccurrence_table, self);
        graph.control = control.clone();
        let g = &graph;
        t.extra.insert("graph_node_table", nodes);
        t.extra.insert(
            "graph_edge_table",
            g.edges
                .iter()
                .map(|&(u, v, w)| json!({"term_a":g.terms[u],"term_b":g.terms[v],"weight":w}))
                .collect(),
        );
        let mut info = StageRun::elapsed(
            start,
            "按共现权重构建网络",
            t.cooccurrence_table.len(),
            g.edges.len(),
        );
        let parallel = g.edges.len() >= 256 && runtime::threads() > 1;
        info.details = json!({"nodes":g.terms.len(),"edges":g.edges.len(),"parallel":parallel});
        steps.insert("build_network".into(), info);
        let metrics = || {
            self.graph_metrics.then(|| {
                timed("PageRank · 加权介数 · 接近中心性", g, || {
                    metrics::metrics(g)
                })
            })
        };
        let groups = || {
            self.community_method.map(|method| {
                timed(
                    match method {
                        Community::GreedyModularity => "加权贪心模块度",
                        Community::LabelPropagation => "标签传播",
                    },
                    g,
                    || communities::detect(g, method),
                )
            })
        };
        let path = || {
            self.main_path_mode.map(|mode| {
                timed(
                    match mode {
                        Backbone::DirectedCitationOrWeightedBackbone => {
                            "按词对方向求加权最长路径 · 有环时用 PageRank"
                        }
                        Backbone::CooccurrenceBackbone => "共现网络最大生成森林",
                    },
                    g,
                    || paths::path(g, mode),
                )
            })
        };
        let links = || {
            self.link_prediction_top_n.map(|n| {
                timed("共同邻居与 Jaccard 系数 · 全局 Top K", g, || {
                    links::predict(g, n)
                })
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
