//! Research objects use one canonical, restartable table projection. A typed
//! socket carries the domain guarantees. A generic table may inspect that
//! projection but can only regain its role by passing the relevant constructor.
use super::{Frame, RunControl};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug)]
pub struct Operation {
    pub kind: &'static str,
    pub title: &'static str,
    pub out: &'static str,
    pub role: &'static str,
    pub input: (&'static str, &'static str),
    pub second: Option<(&'static str, &'static str)>,
    pub columns: &'static [&'static str],
}
pub const OPS: &[Operation] = &[
    Operation {
        kind: "edge_graph",
        title: "边表构建网络",
        out: "relation_edges",
        role: "RelationGraph",
        input: ("AnyTable", "边表"),
        second: None,
        columns: &["source", "target", "weight", "directed", "observations"],
    },
    Operation {
        kind: "graph_position",
        title: "节点位置指标",
        out: "relation_positions",
        role: "ViewRows",
        input: ("RelationGraph", "网络"),
        second: None,
        columns: &[
            "term",
            "degree",
            "in_degree",
            "out_degree",
            "pagerank",
            "betweenness",
            "closeness",
            "path_distance",
        ],
    },
    Operation {
        kind: "graph_backbone",
        title: "提取图骨干",
        out: "relation_backbone",
        role: "ViewRows",
        input: ("RelationGraph", "网络"),
        second: None,
        columns: &[
            "term",
            "term_a",
            "term_b",
            "edge_weight",
            "pagerank",
            "position",
            "path_length",
            "main_path_mode",
        ],
    },
    Operation {
        kind: "graph_partition",
        title: "网络分组",
        out: "relation_groups",
        role: "Membership",
        input: ("RelationGraph", "网络"),
        second: None,
        columns: &[
            "object_id",
            "group_id",
            "group_size",
            "modularity",
            "stability_ari",
        ],
    },
];
pub fn operation(kind: &str) -> Option<&'static Operation> {
    OPS.iter().find(|d| d.kind == kind)
}
pub fn role(name: &str) -> bool {
    OPS.iter().any(|o| o.role == name)
}
impl Operation {
    pub fn labels(&self) -> Vec<String> {
        self.columns.iter().map(|s| s.to_string()).collect()
    }
    pub fn check(&self, c: &Value, left: &Frame, _right: Option<&Frame>) -> Result<()> {
        match self.kind {
            "edge_graph" => {
                let get = |k: &str| super::text(c, k);
                left.require(get("from_field"))?;
                left.require(get("to_field"))?;
                ensure!(
                    get("from_field") != get("to_field"),
                    "请分别指定起点和终点列"
                );
                if !get("weight_field").is_empty() {
                    left.require(get("weight_field"))?;
                }
                ensure!(
                    matches!(get("direction"), "undirected" | "directed"),
                    "请说明每条边是有方向的记录，还是无向关系。"
                );
                ensure!(
                    matches!(get("duplicate_mode"), "sum" | "max" | "reject"),
                    "请选择重复边处理方式"
                );
                ensure!(
                    matches!(get("loop_mode"), "drop" | "reject"),
                    "请选择自环处理方式"
                );
            }
            "graph_backbone" => ensure!(
                matches!(super::text(c, "cycle_mode"), "reject" | "pagerank"),
                "请确认有向环处理方式"
            ),
            "graph_partition" => ensure!(
                matches!(
                    super::text(c, "community_method"),
                    "leiden" | "greedy_modularity" | "label_propagation"
                ),
                "请选择网络分组方法"
            ),
            _ => {}
        }
        Ok(())
    }
    pub(super) fn run(
        &self,
        c: &Value,
        left: &Frame,
        right: Option<&Frame>,
        control: &RunControl,
    ) -> Result<Frame> {
        self.check(c, left, right)?;
        let mut result = match self.kind {
            "edge_graph" | "graph_position" | "graph_backbone" | "graph_partition" => {
                crate::network::external::run(self, c, left, control)?
            }
            _ => anyhow::bail!("缺少计算方法 {}", self.kind),
        };
        result.audit["object_type"] = json!(self.role);
        result.audit["format"] = json!(1);
        control.check()?;
        Ok(result)
    }
}
