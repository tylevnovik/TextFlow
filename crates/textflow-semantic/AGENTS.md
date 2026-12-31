# 已生成向量上的分析

- `src/lib.rs` 的 `Document` 和 `Query` 借用调用方的向量、分词及元数据。`analyze` 和 `analyze_with_keywords` 输出结构化结果。模型选择、分段、缓存和子进程由 [Language](../textflow-language/AGENTS.md) 管理。模块可以离线构建、无模型测试。
- 相似度与零向量检查从 `matrix.rs` 开始。检索查 `index.rs`、`rank.rs`，聚类和投影查 `cluster.rs`、`project.rs`，主题和关键词查 `topics.rs`、`keywords.rs`，研究指标查 `research/`。保持文档顺序、并列规则、阈值方向、年份窗口与统计分母。新增参数、表或单位按[数据契约](../../docs/architecture/contracts.md)协作。
- 近邻与查重在 `lib.rs` 取最大有效 K 共享图，`rank.rs::edges` 按各自上限和含等号的阈值合并双向排名。复核同分、行序和单向边可跑 `cargo test --offline --locked -p textflow-semantic --test analysis shared_graph_matches_standalone_tables_at_tied_cutoffs -- --exact`。大语料需另查[索引策略](../../docs/semantic-algorithms.md#近邻索引和检索)，共享图的 K 可能改变自动选择的索引或 HNSW 搜索宽度。
- 大矩阵和临时索引在 `budget.rs` 申请额度。注意借用输入与新分配的差别，核验取消后的释放。保留精确路径以检查近似检索质量。
- 根目录执行 `cargo test --locked -p textflow-semantic` 及 `cargo test --locked -p textflow-compute --test semantic_branches`。在同一份向量上比较算法，再单独测包含推理的端到端成本。改变数值或排序时核对缓存、导出和历史解释。

## 开工前核对

核对 Language 交付的向量、元数据和行序，再追踪结果表中阈值、并列、分母与下游解释。先用固定向量复测。
