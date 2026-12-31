//! Research objects use one canonical, restartable table projection. A typed
//! socket carries the domain guarantees. A generic table may inspect that
//! projection but can only regain its role by passing the relevant constructor.
use super::{Frame, RunControl};
mod association;
mod classification;
pub(super) mod matrix;
mod visual;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
pub use visual::{BarBounds, repaint};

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
        kind: "correlate_columns",
        title: "变量相关分析",
        out: "correlation_table",
        role: "CorrelationTable",
        input: ("AnyTable", "数值观测表"),
        second: None,
        columns: association::COLUMNS,
    },
    Operation {
        kind: "class_scores",
        title: "读取分类原分",
        out: "class_scores",
        role: "ClassificationScores",
        input: ("AnyTable", "分类结果或概率表"),
        second: None,
        columns: classification::SCORES,
    },
    Operation {
        kind: "class_decision",
        title: "按阈值判定",
        out: "class_decisions",
        role: "ClassificationDecision",
        input: ("ClassificationScores", "各类分数"),
        second: None,
        columns: classification::DECISIONS,
    },
    Operation {
        kind: "apply_review",
        title: "应用人工核定",
        out: "reviewed_decisions",
        role: "ClassificationDecision",
        input: ("ClassificationDecision", "原始阈值判定"),
        second: None,
        columns: classification::DECISIONS,
    },
    Operation {
        kind: "class_evaluation",
        title: "分类混淆矩阵",
        out: "classification_cells",
        role: "ConfusionCells",
        input: ("ClassificationDecision", "预测判定"),
        second: Some(("AnyTable", "独立真值表")),
        columns: classification::CELLS,
    },
    Operation {
        kind: "class_curve",
        title: "分类阈值扫描",
        out: "classification_curve",
        role: "ClassCurve",
        input: ("ClassificationScores", "原始分数"),
        second: Some(("AnyTable", "独立真值表")),
        columns: classification::CURVE,
    },
    Operation {
        kind: "curve_chart",
        title: "分类评价曲线",
        out: "curve_plot",
        role: "Figure",
        input: ("ClassCurve", "分类阈值扫描"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "trend_chart",
        title: "年度趋势图",
        out: "trend_plot",
        role: "Figure",
        input: ("AnyTable", "年和数值"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "scatter_chart",
        title: "散点与投影图",
        out: "scatter_plot",
        role: "Figure",
        input: ("AnyTable", "横纵坐标"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "heatmap_chart",
        title: "矩阵热图",
        out: "heatmap_plot",
        role: "Figure",
        input: ("AnyTable", "行键、列键和数值"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "value_chart",
        title: "分组条柱图",
        out: "value_plot",
        role: "Figure",
        input: ("AnyTable", "类别和数值"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "distribution_chart",
        title: "数值分布图",
        out: "distribution_plot",
        role: "Figure",
        input: ("AnyTable", "连续数值"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "network_chart",
        title: "关系网络图",
        out: "network_plot",
        role: "Figure",
        input: ("RelationGraph", "网络"),
        second: None,
        columns: textflow_files::figure::scene::network::FIELDS,
    },
    Operation {
        kind: "flow_chart",
        title: "两阶段流向图",
        out: "flow_plot",
        role: "Figure",
        input: ("AnyTable", "流入和流出量"),
        second: None,
        columns: textflow_files::figure::scene::FIELDS,
    },
    Operation {
        kind: "term_matrix",
        title: "构建词袋矩阵",
        out: "term_space",
        role: "FeatureMatrix",
        input: ("AnyTable", "词项与文档长表"),
        second: None,
        columns: matrix::MATRIX,
    },
    Operation {
        kind: "vector_matrix",
        title: "映射数值向量",
        out: "vector_space",
        role: "FeatureMatrix",
        input: ("AnyTable", "向量或数值列"),
        second: None,
        columns: matrix::MATRIX,
    },
    Operation {
        kind: "matrix_neighbors",
        title: "查找矩阵近邻",
        out: "neighbor_pairs",
        role: "NeighborPairs",
        input: ("FeatureMatrix", "原始矩阵"),
        second: None,
        columns: &[
            "source",
            "target",
            "similarity",
            "neighbor_rank",
            "reverse_rank",
            "direction",
            "unit",
            "space_id",
        ],
    },
    Operation {
        kind: "matrix_clusters",
        title: "向量分组",
        out: "matrix_members",
        role: "Membership",
        input: ("FeatureMatrix", "原始矩阵"),
        second: None,
        columns: matrix::MEMBERS,
    },
    Operation {
        kind: "matrix_projection",
        title: "独立二维投影",
        out: "matrix_coordinates",
        role: "Projection2D",
        input: ("FeatureMatrix", "原始矩阵"),
        second: None,
        columns: &["object_id", "x", "y", "unit", "space_id", "exclusion"],
    },
    Operation {
        kind: "map_members",
        title: "映射固定成员",
        out: "provided_members",
        role: "Membership",
        input: ("AnyTable", "给定的归属表"),
        second: None,
        columns: matrix::MEMBERS,
    },
    Operation {
        kind: "group_institutions",
        title: "按机构统计文档分组",
        out: "institution_members",
        role: "ViewRows",
        input: ("Membership", "文档成员"),
        second: Some(("AnyTable", "文档字段表")),
        columns: &[
            "institution",
            "year",
            "group_id",
            "counting",
            "document_count",
            "credited_documents",
            "institution_credit",
            "institution_share",
            "group_documents",
            "group_coverage",
        ],
    },
    Operation {
        kind: "group_summary",
        title: "汇总分组规模",
        out: "group_summary",
        role: "ViewRows",
        input: ("Membership", "分组成员"),
        second: None,
        columns: &[
            "group_id",
            "group_size",
            "share",
            "assigned",
            "total",
            "closest_object",
            "mean_distance",
            "distance_basis",
        ],
    },
    Operation {
        kind: "compare_members",
        title: "比较两份分组",
        out: "group_agreement",
        role: "ViewRows",
        input: ("Membership", "第一份成员"),
        second: Some(("Membership", "第二份成员")),
        columns: &[
            "objects",
            "left_groups",
            "right_groups",
            "adjusted_rand",
            "excluded",
        ],
    },
    Operation {
        kind: "matrix_evaluation",
        title: "原空间评价",
        out: "matrix_metrics",
        role: "QualityMetrics",
        input: ("FeatureMatrix", "评价矩阵"),
        second: Some(("Membership", "分组成员")),
        columns: matrix::METRICS,
    },
    Operation {
        kind: "matrix_stability",
        title: "检验分组稳定性",
        out: "partition_trials",
        role: "ViewRows",
        input: ("FeatureMatrix", "原始矩阵"),
        second: Some(("Membership", "向量分组的成员表")),
        columns: &[
            "trial",
            "seed",
            "first_row",
            "first_object",
            "ari",
            "objects",
            "requested_k",
            "reference_groups",
            "cluster_count",
            "iterations",
            "converged",
            "algorithm",
            "space_id",
        ],
    },
    Operation {
        kind: "matrix_study",
        title: "按矩阵研究",
        out: "matrix_study",
        role: "ViewRows",
        input: ("FeatureMatrix", "文档矩阵"),
        second: Some(("AnyTable", "文档元数据")),
        columns: &[],
    },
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
    pub fn output_columns(&self, c: &Value) -> &'static [&'static str] {
        if self.kind == "matrix_study" {
            return matrix::study::metric(c).map_or(&[], |m| m.columns());
        }
        self.columns
    }
    pub fn labels(&self) -> Vec<String> {
        self.columns.iter().map(|s| s.to_string()).collect()
    }
    pub fn check(&self, c: &Value, left: &Frame, right: Option<&Frame>) -> Result<()> {
        match self.kind {
            "correlate_columns" => association::check(c, left)?,
            "group_institutions" => {
                matrix::affiliations::check(c, left, right)?;
            }
            "matrix_study" => {
                matrix::study::check(c, left, right)?;
            }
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
            "class_scores" | "class_decision" | "apply_review" | "class_evaluation"
            | "class_curve" => classification::check(self, c, left, right)?,
            _ if self.role == "Figure" => visual::check(self, c, left, right)?,
            _ => matrix::check(self.kind, c, left)?,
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
            "correlate_columns" => association::run(self, c, left, control)?,
            "edge_graph" | "graph_position" | "graph_backbone" | "graph_partition" => {
                crate::network::external::run(self, c, left, control)?
            }
            "class_scores" | "class_decision" | "apply_review" | "class_evaluation"
            | "class_curve" => classification::run(self, c, left, right, control)?,
            _ if self.role == "Figure" => visual::run(self, c, left, right, control)?,
            _ => matrix::run(self, c, left, right, control)?,
        };
        result.audit["object_type"] = json!(self.role);
        result.audit["format"] = json!(1);
        control.check()?;
        Ok(result)
    }
}
