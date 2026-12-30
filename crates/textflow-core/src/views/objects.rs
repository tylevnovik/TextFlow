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
    let order = || {
        param(
            "order_field",
            "对象顺序列",
            json!(""),
            "默认按编号升序。可指定每个对象唯一的正整数次序，影响随机起点和并列处理。复现文档顺序选 document_order。段落和句向量选 vector_order。",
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
        "correlate_columns" => (
            "比较同一行上测得的数值。每个系数都保留配对行数。相关不代表因果或显著性。",
            vec![
                param(
                    "numeric_columns",
                    "要比较的数值列",
                    json!(""),
                    "选择 2 至 20 列，每行须代表同一观测对象。先把需比较的数据按对象编号连接到同一张表。",
                ),
                choice(
                    "correlation_method",
                    "相关系数",
                    &[
                        ("ask", "请选择研究口径"),
                        ("pearson", "Pearson · 原值的线性相关"),
                        ("spearman", "Spearman · 成对数据的秩相关"),
                    ],
                ),
                choice(
                    "pair_missing",
                    "有观测缺值时",
                    &[
                        ("reject", "指出行号并停止此分支"),
                        ("pairwise", "逐对排除，仅检查正在比较的两列"),
                        ("listwise", "整行排除，各对使用同一批记录"),
                    ],
                ),
                param(
                    "minimum_pairs",
                    "最低配对数",
                    json!(3),
                    "2 至 100000。少于此数或任一变量恒定时，系数留空并注明原因。",
                ),
            ],
        ),
        "matrix_study" => (
            "按编号配对文档向量和元数据。只计算选中的一张表，沿用已有分组。没有编码或重新拟合。",
            vec![
                choice(
                    "study_metric",
                    "研究指标",
                    &[
                        ("research_novelty", "历年新颖度"),
                        ("research_transfer", "论文与专利关联"),
                        ("research_routes", "技术演化路径"),
                        ("research_convergence", "技术融合线索"),
                        ("research_disciplines", "学科语义距离"),
                        ("research_institutions", "机构方向相似度"),
                        ("research_gaps", "覆盖缺口线索"),
                        ("research_emerging", "新兴主题"),
                        ("research_drift", "年度语义漂移"),
                    ],
                ),
                id(),
                choice(
                    "match_policy",
                    "编号范围",
                    &[
                        ("exact", "两边编号须一致"),
                        ("intersection", "明确取交集，并记录排除数量"),
                    ],
                ),
                param(
                    "year_field",
                    "年份列",
                    json!("year"),
                    "使用 1 至 9999 的整数，同年不推断先后。",
                ),
                param(
                    "title_field",
                    "原文标题列",
                    json!(""),
                    "可选，用于展示候选。",
                ),
                param(
                    "kind_field",
                    "文献类型列",
                    json!("source"),
                    "只匹配完整值。请在运行前核对实际类别。",
                ),
                param(
                    "kind_aliases",
                    "文献类型映射",
                    json!(""),
                    "每行填写 原值=论文、原值=专利 或 原值=其他，优先使用自定义映射。",
                ),
                param(
                    "research_group_field",
                    "已有组号列",
                    json!(""),
                    "仅取正整数组号。融合、覆盖和新兴主题必须提供，其他指标可选。可先按编号连接成员表。",
                ),
                param(
                    "institution_field",
                    "机构列",
                    json!("institution"),
                    "多个标签用分号或竖线分隔，每篇权重合计为 1。",
                ),
                param(
                    "discipline_field",
                    "学科列",
                    json!("discipline"),
                    "多个标签用分号或竖线分隔，每篇权重合计为 1。",
                ),
                param("min_similarity", "最低相似度", json!(0.6), "取值 −1 至 1。"),
                param("top_k", "保留关联数", json!(5), "取值 1 至 128。"),
                param(
                    "prior_limit",
                    "前序候选上限",
                    json!(4096),
                    "每个窗口 1 至 100000 条。",
                ),
            ],
        ),
        "class_scores" => (
            "每行一个对象。读取原始概率，保留类别先后、分差和原判定。外表请用类别名作列名，按明确的列顺序处理并列。",
            vec![
                choice(
                    "score_source",
                    "概率来源",
                    &[
                        ("native", "识别唯一的原分类任务"),
                        ("stance", "立场"),
                        ("sentiment", "情感"),
                        ("label", "零样本分类"),
                        ("columns", "各类别各占一列"),
                    ],
                ),
                param(
                    "id_field",
                    "对象编号列",
                    json!("doc_id"),
                    "选择唯一且非空的编号。",
                ),
                param(
                    "score_columns",
                    "概率列",
                    json!(""),
                    "按顺序输入列名，以逗号分隔。2 至 32 列，每行合计为 1，最高分并列时取第一列。",
                ),
                param(
                    "task_name",
                    "分类问题",
                    json!(""),
                    "写明研究对象和问题，避免混淆同名标签。",
                ),
            ],
        ),
        "class_decision" => (
            "对原分应用两道阈值。最高分或前两名分差低于阈值时保留待确认状态，等于阈值通过。调整此节点不会重新推理。",
            vec![
                param(
                    "min_confidence",
                    "最高分下限",
                    json!(0.5),
                    "0 至 1。先核对各类原分，再决定哪些需要人工查看。",
                ),
                param(
                    "min_margin",
                    "最小领先分差",
                    json!(0.0),
                    "0 至 1。0 表示接受并列时的候选顺序。",
                ),
            ],
        ),
        "apply_review" => (
            "从复核队列选择一批已核定版本。按任务、输入、类别和原始分数核对。输出保留模型原分、机器判断和人工理由。",
            vec![
                param(
                    "review_set",
                    "核定版本",
                    json!(""),
                    "只读本项目中已核定的分类记录。更正不会改变已选择的版本。",
                ),
                choice(
                    "review_policy",
                    "未核定的对象",
                    &[
                        ("require", "缺少核定就停止"),
                        ("only", "只保留已核定对象"),
                        ("keep", "沿用阈值判定并标明来源"),
                    ],
                ),
            ],
        ),
        "class_evaluation" | "class_curve" => {
            let curve = kind == "class_curve";
            let mut params = vec![
                param(
                    "truth_id",
                    "真值表编号列",
                    json!("doc_id"),
                    "按对象编号一一匹配。重复编号会停止。",
                ),
                param(
                    "truth_field",
                    "真实标签列",
                    json!("truth"),
                    "标签须与模型类别一致。请使用独立收集的参考答案。",
                ),
                param(
                    "independent_truth",
                    "已核对标签来自独立标注",
                    json!(false),
                    "用当前预测或改判作真值会高估模型表现，未确认前不评价。",
                ),
                choice(
                    "alignment",
                    "对象不全",
                    &[
                        ("exact", "两边编号必须一致"),
                        ("intersection", "明确只评价交集，报告未匹配数"),
                    ],
                ),
            ];
            if curve {
                params.insert(
                    2,
                    param(
                        "positive_label",
                        "正类名称",
                        json!(""),
                        "请输入完整类别名。其余类别作为负类。",
                    ),
                );
            }
            (
                if curve {
                    "对独立真值和原始概率按降序扫描。相同分数同时进入，每步显示累计计数，回查只列该步新增对象。"
                } else {
                    "计算真实标签和预测判定的交叉表。待确认另列，计入总体分母。对角格另有各类精确率、召回率与 F1。"
                },
                params,
            )
        }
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
                order(),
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
                order(),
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
        "matrix_neighbors" => (
            "在同一份词袋或数值矩阵中按余弦相似度找近邻。排除自身和零向量，同分按对象编号升序。互选或合并时每对只保留一次。",
            vec![
                choice(
                    "neighbor_mode",
                    "怎样列出近邻",
                    &[
                        ("outgoing", "逐个对象列出，有方向"),
                        ("single", "只查一个对象"),
                        ("mutual", "双方互选才保留，无方向"),
                        ("union", "任一方选中就保留，无方向"),
                    ],
                ),
                param(
                    "query_object",
                    "要查询的对象编号",
                    json!(""),
                    "填写一个原始编号，按文本精确匹配。单个查询只计算这一行的近邻。",
                ),
                param(
                    "neighbors",
                    "每个对象的近邻数",
                    json!(5),
                    "1 到 200。先按此上限为每个对象选近邻，再判断是否互选。候选总数最多 10 万条。",
                ),
                param(
                    "min_cosine",
                    "最低余弦相似度",
                    json!(0.01),
                    "从 -1 到 1，包含边界。0 表示方向垂直。若用作网络权重，请设置正数下限。",
                ),
            ],
        ),
        "matrix_clusters" => (
            "按余弦相似度分组。球面 K 均值使用归一化平均中心。K 中心点从组内选出总余弦距离最小的实际对象，交替更新。两种方法都排除零向量。",
            vec![
                choice(
                    "cluster_method",
                    "怎样确定中心",
                    &[
                        ("spherical_kmeans", "球面 K 均值 · 平均方向"),
                        ("cosine_kmedoids", "余弦 K 中心点 · 组内代表"),
                    ],
                ),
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
        "group_institutions" => (
            "按文档编号把已有分组与机构配对，分别列出机构内占比与组内覆盖率。沿用原始组号，不重新分组。",
            vec![
                id(),
                param(
                    "institution_field",
                    "机构列",
                    json!("institution"),
                    "读取每篇文档的机构名称，多个机构可拆开计算。",
                ),
                choice(
                    "match_policy",
                    "编号范围",
                    &[
                        ("exact", "两边编号须一致"),
                        ("intersection", "明确取交集，并记录排除数量"),
                    ],
                ),
                choice(
                    "counting",
                    "一篇含多个机构时",
                    &[
                        ("whole", "保留整格为一个名称"),
                        ("first", "只记第一家"),
                        ("full", "每家各记一篇"),
                        ("fractional", "在各家之间平均分摊"),
                    ],
                ),
                param(
                    "delimiters",
                    "机构分隔符",
                    json!(";；|"),
                    "所填每个字符都是分隔符。先拆开再按别名归并，同一机构在一篇中只算一次。",
                ),
                param(
                    "aliases",
                    "机构别名",
                    json!(""),
                    "每行填写 别名=标准名。按完整名称匹配。",
                ),
                choice(
                    "time_scope",
                    "时间范围",
                    &[("all", "合并全部年份"), ("year", "按年分别统计")],
                ),
                param(
                    "year_field",
                    "年份列",
                    json!("year"),
                    "请使用 1 至 9999 的整数。按年统计时每年的分母分开计算。",
                ),
                choice(
                    "missing_policy",
                    "机构或所需年份缺失",
                    &[
                        ("reject", "停下并检查字段"),
                        ("exclude", "明确排除并记录数量"),
                    ],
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
        "matrix_stability" => (
            "用同一矩阵、方法、组数和迭代上限重新分组。每次换一个种子，比较本次与原分组的一致程度。不会替换原分组。",
            vec![
                param(
                    "stability_runs",
                    "重启次数",
                    json!(5),
                    "1 到 32 次，每次拟合一次。看各次调整兰德指数和实际组数。少量重启不能说明哪种方法最佳。",
                ),
                param(
                    "evaluation_seed",
                    "首个随机种子",
                    json!(42),
                    "从这个非负整数开始，每次加一。只改变首个中心的选择，后续按离现有中心最远的方向初始化。",
                ),
            ],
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
