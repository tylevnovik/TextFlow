use super::{choice, param};
use serde_json::{Value, json};
pub(super) fn spec(kind: &str) -> (&'static str, Vec<Value>) {
    let unit = || {
        choice(
            "unit",
            "每行代表什么",
            &[
                ("document", "文档"),
                ("term", "词项"),
                ("paragraph", "段落"),
                ("sentence", "句子"),
                ("vertex", "网络顶点"),
                ("record", "其他记录"),
            ],
        )
    };
    let id = || {
        param(
            "id_field",
            "对象编号列",
            json!("doc_id"),
            "须在同一范围内唯一。段落或句子建议使用 unit_id。",
        )
    };
    match kind {
        "term_matrix" => (
            "按词项和文档编号汇总次数，构建可复用的稀疏矩阵。只有进入长表的对象参与统计，请先检查上游筛选。",
            vec![
                choice(
                    "axis",
                    "按什么分组",
                    &[
                        ("document", "文档，每列是词项"),
                        ("term", "词项，每列是文档"),
                    ],
                ),
                id(),
                param(
                    "term_field",
                    "词项列",
                    json!("term"),
                    "每条记录对应一个词项。",
                ),
                param(
                    "count_field",
                    "次数列",
                    json!("term_count_in_doc"),
                    "非负整数，相同文档和词项累计相加。",
                ),
                choice(
                    "weighting",
                    "权重",
                    &[
                        ("tfidf", "平滑 TF-IDF"),
                        ("binary", "出现记 1"),
                        ("sqrt", "TF-IDF 开方"),
                        ("tf", "原始次数"),
                    ],
                ),
            ],
        ),
        "vector_matrix" => (
            "选择长向量列或有顺序的数值特征。检查对象编号、模型与维度，按行做 L2 归一化。零行留下原因。",
            vec![
                choice(
                    "vector_format",
                    "向量格式",
                    &[("vector", "单列 JSON 数组"), ("wide", "多列数值特征")],
                ),
                id(),
                unit(),
                param(
                    "vector_field",
                    "向量列",
                    json!("vector"),
                    "来自文本向量时请启用导出向量值。",
                ),
                param(
                    "features",
                    "按顺序列出数值列",
                    json!(""),
                    "用逗号分隔，不含对象编号。特征列顺序会影响空间标识。",
                ),
                param(
                    "model_name",
                    "模型或特征版本",
                    json!(""),
                    "可选。向量行带有 model 时会检查版本是否一致。",
                ),
            ],
        ),
        "matrix_clusters" => (
            "对矩阵的非零向量做球面 K 均值聚类。组号只在本次分组内有效。零向量保留编号，不勉强归类。",
            vec![
                param(
                    "groups",
                    "期望组数",
                    json!(4),
                    "1 到 32。相同方向不会强行分开。",
                ),
                param(
                    "document_iterations",
                    "迭代上限",
                    json!(80),
                    "1 到 1000 轮。",
                ),
                choice(
                    "start_mode",
                    "初始中心",
                    &[
                        ("richest", "从非零项最多的对象开始"),
                        ("seed", "从指定种子抽样"),
                    ],
                ),
                param("seed", "随机种子", json!(42), "固定种子复查初始化差异。"),
            ],
        ),
        "matrix_projection" => (
            "在原矩阵的非零行上独立计算中心化主成分投影。二维坐标用于探索，评价仍使用原矩阵。",
            vec![],
        ),
        "map_members" => (
            "读取已有的分组或人工标签，保留对象编号和组号，不拟合新模型。",
            vec![
                id(),
                unit(),
                param(
                    "group_field",
                    "组号或类别列",
                    json!("cluster_id"),
                    "同一个对象只能归入一个组。",
                ),
                choice(
                    "missing_group",
                    "空组号",
                    &[("reject", "先提示补全"), ("exclude", "保留编号并排除")],
                ),
            ],
        ),
        "group_summary" => (
            "按已归组对象数计算份额，分别列出总对象和有效对象。已有中心距离时列出组内最近的对象。",
            vec![],
        ),
        "compare_members" => (
            "先核对两边对象与排除范围，再按编号对齐。调整兰德指数不依赖组号是否一致。",
            vec![],
        ),
        "matrix_evaluation" => (
            "按对象编号对齐矩阵与固定分组。在原特征空间计算轮廓系数和 Davies–Bouldin 指数，不会重新聚类。",
            vec![
                choice(
                    "alignment",
                    "空间要求",
                    &[
                        ("same", "仅接受在本矩阵上生成的成员"),
                        ("compare", "按相同编号跨空间评价"),
                    ],
                ),
                choice(
                    "evaluation_distance",
                    "距离",
                    &[
                        ("cosine", "余弦距离"),
                        ("euclidean", "欧氏距离"),
                        ("manhattan", "曼哈顿距离"),
                    ],
                ),
                param(
                    "cluster_breakdown",
                    "同时给出每组结果",
                    json!(true),
                    "总体评价仍覆盖全部合格对象。",
                ),
                param(
                    "silhouette_samples",
                    "轮廓抽样数",
                    json!(512),
                    "0 使用完整样本。抽到的每个对象仍与所有合格对象比较。",
                ),
            ],
        ),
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
