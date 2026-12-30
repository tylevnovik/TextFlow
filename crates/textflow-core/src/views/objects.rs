use super::{choice, param};
use serde_json::{Value, json};
pub(super) fn spec(kind: &str) -> (&'static str, Vec<Value>) {
    match kind {
        "edge_graph" => (
            "把每一行映射成一条边。无向边反转后属于同一对。有向边从起点指向终点，方向必须有数据依据。",
            vec![
                choice(
                    "direction",
                    "边的含义",
                    &[
                        ("ask", "请明确选择"),
                        ("undirected", "无向关系，例如共现"),
                        ("directed", "有向记录，起点指向终点"),
                    ],
                ),
                param(
                    "from_field",
                    "起点列",
                    json!("source"),
                    "文献编号、词项等稳定标识。",
                ),
                param("to_field", "终点列", json!("target"), "整数或非空文本。"),
                param(
                    "weight_field",
                    "权重列",
                    json!(""),
                    "留空表示每条边权重为 1。指定列时要求有限正数。",
                ),
                choice(
                    "duplicate_mode",
                    "重复边",
                    &[
                        ("sum", "累加权重"),
                        ("max", "取最大权重"),
                        ("reject", "发现重复就停止"),
                    ],
                ),
                choice(
                    "loop_mode",
                    "起点与终点相同",
                    &[("reject", "提示检查原始数据"), ("drop", "排除并计数")],
                ),
            ],
        ),
        "graph_position" => (
            "有向图报告入度、出度和加权 PageRank。无向图另报告中介与接近中心性。保留不适用的空值。",
            vec![],
        ),
        "graph_backbone" => (
            "无向网络取最大生成森林。有向无环图取权重总和最大的路径。遇环时可明确改为排名。",
            vec![choice(
                "cycle_mode",
                "有向图中存在环",
                &[
                    ("reject", "停止并提示检查"),
                    ("pagerank", "明确改用 PageRank 排名"),
                ],
            )],
        ),
        "graph_partition" => (
            "按无向网络的连接关系划分顶点。可用成员表回选、汇总和比较各组。",
            vec![choice(
                "community_method",
                "分组算法",
                &[
                    ("leiden", "Leiden"),
                    ("greedy_modularity", "贪心模块度"),
                    ("label_propagation", "标签传播"),
                ],
            )],
        ),
        _ => unreachable!("unregistered object operation"),
    }
}
