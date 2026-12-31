use super::*;
use crate::forms::FieldRole;
use textflow_core::result_base;
mod classification;
pub(crate) use classification::classification_pending;
mod columns;
mod compare;
pub(crate) use compare::CompareSide;
mod concordance;
mod export;
mod method;
pub use columns::Complete;
pub(crate) use columns::frequency_note;
mod quick;
pub(crate) use quick::{QuickRepeat, QuickSession};
mod retrieval;
#[derive(Default)]
pub struct Analysis {
    pub key: String,
    pub chart: bool,
    compact_chart: bool,
    pub plot: charts::Plot,
    pub brush: charts::Brush,
    pub flip: bool,
    pub network_order: charts::NetworkOrder,
    pub network_limit: Option<usize>,
    pub full: Option<columns::Complete>,
    pub loading: Option<Task<()>>,
    pub quick: Option<Value>,
    pub columns: Vec<String>,
    pub all_frequencies: bool,
    pub evidence: Option<concordance::Reader>,
    pub comparison: Option<compare::View>,
}

fn frequency_limit(run: Option<&Value>, loaded: usize, total: usize) -> Option<usize> {
    let n = usize::try_from(run?["execution_plan"]["frequency_top_n"].as_u64()?).ok()?;
    (n > 0 && n < total && total == loaded).then_some(n)
}

impl Analysis {
    pub fn frequency_limit(&self, pr: &Project, loaded: usize) -> Option<usize> {
        if result_base(&self.key) != "frequency_table" || self.quick.is_some() {
            return None;
        }
        let total = *pr.result_counts.get(&self.key)?;
        if self.key == "frequency_table" {
            return frequency_limit(pr.latest(), loaded, total);
        }
        let n = usize::try_from(
            pr.latest()?["execution_plan"]["analysis_outputs"][&self.key]["top_n"].as_u64()?,
        )
        .ok()?;
        (n > 0 && n < total && total == loaded).then_some(n)
    }
    pub fn sync(&mut self, ws: &Workspace, op: Op) {
        self.brush = Default::default();
        self.evidence = None;
        self.comparison = None;
        if self.quick.is_some() {
            *self = Self::default()
        }
        self.loading = None;
        self.full = None;
        if let Some(pr) = &ws.current_project {
            let keys = method::keys(pr);
            if !keys.contains(&self.key.as_str())
                || matches!(op, Op::RunWorkflow | Op::RunExperimentMatrix)
            {
                self.key = keys.first().copied().unwrap_or("").to_owned();
                self.chart = true;
                self.compact_chart = false;
                self.all_frequencies = false;
                self.columns.clear();
            }
        }
    }
}
pub fn status(s: &str) -> &str {
    match s {
        "open" => "待复核",
        "resolved" => "已解决",
        "running" => "运行中",
        "completed" | "success" => "已完成",
        "partial" => "部分完成",
        "blocked" => "上游未完成",
        "awaiting_confirmation" => "等待确认",
        "failed" | "error" => "失败",
        "skipped" => "已跳过",
        "warning" => "需注意",
        "ready" => "就绪",
        "cancelled" => "已取消",
        "pending" => "待处理",
        _ => s,
    }
}
pub fn column_name(s: &str) -> &str {
    match s {
        "id" => "编号",
        "share_percent" => "占比（%）",
        "left_count" => "左表",
        "right_count" => "右表",
        "count_delta" => "差值",
        "count_change" => "变化",
        "title" => "标题",
        "title_a" => "标题 A",
        "title_b" => "标题 B",
        "doc_id_a" => "文档编号 A",
        "series" => "系列",
        "lower" => "下界",
        "upper" => "上界",
        "raw_value" => "原值",
        "mark_reason" => "计算情况",
        "missing" => "补值",
        "task" => "分类任务",
        "model_id" => "模型",
        "claim" => "待判断观点",
        "input_digest" => "输入摘要",
        "score_id" => "分数标识",
        "probabilities" => "类别概率",
        "original_decision" => "原判定",
        "original_pending" => "原先待确认",
        "decision" => "当前判定",
        "scope_reason" => "去留原因",
        "retained_doc_id" => "保留的文档编号",
        "retained_input" => "保留输入节点",
        "retained_input_order" => "保留输入顺序",
        "removed_input" => "排除输入节点",
        "removed_input_order" => "排除输入顺序",
        "criterion" => "条件序号",
        "machine_decision" => "阈值判定",
        "pending" => "待确认",
        "decision_source" => "判定来源",
        "human_label" => "人工核定",
        "review_time" => "核定时间",
        "review_run" => "核定运行",
        "review_reason" => "核定理由",
        "actual" => "真实标签",
        "predicted" => "预测标签",
        "count" => "数量",
        "support" => "实际数量",
        "predicted_count" => "预测数量",
        "row_share" => "行内占比",
        "precision" => "精确率",
        "recall" => "召回率",
        "f1" => "F1",
        "coverage" => "判定覆盖率",
        "accuracy" => "总体准确率",
        "accuracy_decided" => "已判准确率",
        "evaluated" => "评价对象数",
        "positive_label" => "正类",
        "tp" => "真阳性",
        "fp" => "假阳性",
        "tn" => "真阴性",
        "fn" => "假阴性",
        "fpr" => "假阳性率",
        "tpr" => "真阳性率",
        "added" => "新纳入",
        "roc_auc" => "ROC 曲线下面积",
        "average_precision" => "平均精确率",
        "positives" => "正类数",
        "negatives" => "负类数",
        "view_spec" => "图表规格",
        "layout_status" => "原图排版",
        "doc_id_b" => "文档编号 B",
        "year_a" => "年份 A",
        "year_b" => "年份 B",
        "institution_a" => "机构 A",
        "institution_b" => "机构 B",
        "similarity" => "相似度",
        "similarity_method" => "相似度算法",
        "topic_score" => "主题得分",
        "topic_score_share" => "主主题权重占比",
        "topic_margin" => "前两名占比差",
        "second_topic_id" => "次主题编号",
        "second_topic_label" => "次主题",
        "example_role" => "样本类型",
        "topic_year_count" => "本年本主题篇数",
        "topic_year_share" => "本年主题占比",
        "year_assigned_documents" => "本年已归类篇数",
        "topic_year_counts" => "各年篇数",
        "topic_coherence_npmi" => "一致性 NPMI",
        "topic_exclusivity" => "主题独有词比例",
        "topic_diversity" => "整体词项多样性",
        "topic_stability" => "稳定性",
        "topic_stability_runs" => "实际复算次数",
        "topic_matched_runs" => "匹配次数",
        "topic_pair_count" => "有效词对数",
        "topic_term_count" => "评估代表词数",
        "label_locked" => "名称已锁定",
        "label_source" => "命名方式",
        "original_topic_label" => "模型原名",
        "label_similarity" => "锁定词重合度",
        "in_topic_quality" => "纳入主题评估",
        "group_algorithm" => "分组方法",
        "basis" => "分组来源",
        "average_cosine" => "与组中心的平均余弦",
        "with_institution" => "有机构的篇数",
        "without_institution" => "没有机构的篇数",
        "by_year" => "分年统计",
        "minimum_documents" => "单元最低篇数",
        "published_cells" => "保留单元数",
        "excluded_cells" => "被排除的单元数",
        "total_credit" => "筛选前计入篇数",
        "published_credit" => "筛选后计入篇数",
        "topic_algorithm" => "主题算法",
        "top_terms" => "代表词",
        "document_count" => "文档数",
        "term_count" => "词频",
        "group_field" => "分组字段",
        "group_value" => "分组值",
        "baseline_group" => "基准组",
        "comparison_group" => "比较组",
        "normalized_frequency" => "相对频率",
        "baseline_normalized_frequency" => "基准组频率",
        "comparison_normalized_frequency" => "比较组频率",
        "baseline_term_count" => "基准组词频",
        "baseline_total_terms" => "基准组总词数",
        "comparison_term_count" => "比较组词频",
        "baseline_document_count" => "基准组文档数",
        "comparison_document_count" => "比较组文档数",
        "ratio_vs_baseline" | "relative_ratio" => "与基准组之比",
        "comparison_total_terms" => "比较组总词数",
        "group_total_documents" => "组内总篇数",
        "baseline_total_documents" => "基准组总篇数",
        "comparison_total_documents" => "比较组总篇数",
        "count_unit" => "计数单位",
        "comparison_reason" => "比较状态",
        "ratio_status" => "状态码",
        "smoothed_ratio" => "平滑比值",
        "smoothing" => "平滑方法",
        "smoothing_alpha" => "平滑参数 α",
        "comparison_per_10000" => "比较组每万",
        "baseline_per_10000" => "基准组每万",
        "difference_per_10000" => "每万差值",
        "test_count" => "检验词数",
        "p_value" => "原始 p 值",
        "adjusted_p_value" => "校正后 p 值",
        "p_adjustment" => "多重检验校正",
        "expected_min" => "最小期望频数",
        "test_note" => "检验提示",
        "llr" => "对数似然比 G²",
        "total_terms" => "总词数",
        "silhouette_score" => "轮廓系数",
        "requested_k" => "请求 K",
        "evaluation_space" => "评估空间",
        "evaluation_distance" => "评估距离",
        "evaluation_dimensions" => "评估维数",
        "document_weight" => "文档权重",
        "sample_count" => "抽样篇数",
        "sampled_clusters" => "抽到的组数",
        "weakest_doc_id" => "最低分文档",
        "weakest_silhouette" => "最低轮廓值",
        "nearest_cluster_id" => "最低分文档的邻组",
        "stability_ari" => "平均 ARI",
        "stability_min_ari" => "最低 ARI",
        "stability_runs" => "复算次数",
        "evaluation_seed" => "起始种子",
        "db_component" => "本组 DB 分量",
        "within_cluster_spread" => "组内平均距离",
        "evaluation_note" => "评估说明",
        "converged" => "已收敛",
        "iterations" => "迭代轮数",
        "davies_bouldin_score" => "DB 指数",
        "cluster_count" => "分组数",
        "cluster_size" => "组内数量",
        "cluster_share" => "组内占比",
        "row_type" => "统计层级",
        "centroid_x" => "中心 X",
        "centroid_y" => "中心 Y",
        "time_bucket" => "时间段",
        "split_name" => "子集",
        "metric" => "指标",
        "metric_field" => "指标字段",
        "source_kind" => "条件来源",
        "values" => "条件值",
        "matched_count" => "匹配",
        "unmatched_count" => "未匹配",
        "corpus_input_count" => "输入文档",
        "table_input_count" => "输入行数",
        "passed" => "已放行",
        "waiting" => "待复核",
        "required_status" => "放行条件",
        "threshold" => "阈值",
        "observed_value" => "观测值",
        "input_count" => "输入数量",
        "operator" => "判断条件",
        "candidate_row_count" => "候选行数",
        "selected_term_count" => "入选词数",
        "tokens_before" => "聚焦前词数",
        "tokens_after" => "聚焦后词数",
        "token_retention_ratio" => "词项保留率",
        "selected_terms_preview" => "入选词预览",
        "term_source" => "词项来源",
        "term_field" => "词项字段",
        "max_terms" => "最多词项",
        "on_empty" => "无匹配时",
        "average_topic_score" => "主题平均得分",
        "source_count" => "合并行数",
        "first_row" => "首个来源行",
        "row_variable" => "行变量",
        "column_variable" => "列变量",
        "coefficient" => "相关系数",
        "paired_n" => "配对数",
        "excluded_n" => "排除数",
        "total_n" => "来源行数",
        "pair_status" => "计算情况",
        "correlation_method" => "相关方法",
        "pair_missing" => "缺值规则",
        "minimum_pairs" => "最低配对数",
        "term_group" => "词项类别",
        "group_order" => "类别序号",
        "view_title" => "图名",
        "panel" => "位置",
        "panel_title" => "面板图名",
        "layout_columns" => "每行图数",
        "panel_axes" => "共用坐标轴",
        "common_legend" => "共用图例",
        "comparison_basis" => "比较依据",
        "page_width_mm" => "整图宽度（毫米）",
        "scale_summary" => "刻度和图例",
        "series_slot" => "系列编号",
        "point_order" => "系列内次序",
        "caption" => "图注",
        "section" => "小节标题",
        "section_note" => "本节说明",
        "source_key" => "来源表",
        "source_rows" => "来源行数",
        "source_sha256" => "来源内容摘要",
        "method" => "方法",
        "palette" => "配色",
        "weight" => "权重",
        "community_id" => "社群编号",
        "community_size" => "社群规模",
        "degree" => "节点度数",
        "pagerank" => "PageRank",
        "betweenness" => "中介中心性",
        "closeness" => "接近中心性",
        "edge_weight" => "连边权重",
        "path_length" => "路径长度",
        "main_path_mode" => "网络骨干算法",
        "object_id" => "对象编号",
        "unit" => "对象单位",
        "space_id" => "空间标识",
        "nonzero" => "非零项数",
        "weighting" => "权重口径",
        "dimensions" => "维度",
        "vector" => "向量",
        "exclusion" => "排除原因",
        "input_norm" => "归一化前长度",
        "credited_documents" => "计入篇数",
        "institution_credit" => "机构计入总篇数",
        "institution_share" => "机构内占比",
        "group_documents" => "组内有效文档数",
        "group_coverage" => "组内覆盖率",
        "group_id" => "组号",
        "group_size" => "组内数量",
        "adjusted_rand" => "调整兰德指数",
        "closest_object" => "最接近中心的对象",
        "assigned" => "已归组",
        "observations" => "来源记录数",
        "directed" => "有向",
        "in_degree" => "入度",
        "out_degree" => "出度",
        "mean_distance" => "平均距离",
        "graph_status" => "网络指标来源",
        "reference_year" => "基准年份",
        "network_contribution" => "网络贡献",
        "total_tf" => "总词频",
        "total_df" => "总文档频次",
        "baseline_tf" => "基期词频",
        "recent_tf" => "近期词频",
        "growth_rate" => "总量增长倍数",
        "annualized_ratio" => "年均次数比",
        "novelty_score" => "新颖性",
        "disruption_score" => "颠覆性",
        "maturity_score" => "成熟度",
        "technology_class" => "技术类别",
        "confidence" => "置信度",
        "primary_reason" => "主要依据",
        "field" => "字段",
        "before" | "old_value" => "原值",
        "after" | "new_value" => "新值",
        "cache_key" => "缓存标识",
        "error" => "错误原因",
        "fusion_group" => "融合组",
        "algorithm" => "计算方法",
        "name" => "名称",
        "kind" => "类型",
        "term" => "词项",
        "tf" => "词频",
        "df" => "文档频次",
        "ratio" => "占比",
        "retained_tokens" => "保留词次总数",
        "documents_in_scope" => "统计文档总数",
        "coverage_ratio" => "文档覆盖率",
        "first_year" => "首次出现",
        "last_year" => "最后出现",
        "word_length" => "词长",
        "avg_per_doc" => "篇均频次",
        "term_a" => "词项 A",
        "term_b" => "词项 B",
        "cooccurrence_count" => "共现次数",
        "document_support" => "覆盖篇数",
        "unit_support_a" => "词 A 出现单位数",
        "unit_support_b" => "词 B 出现单位数",
        "total_units" => "总单位数",
        "score_method" => "分值算法",
        "contribution" => "贡献篇数",
        "counting" => "机构计数",
        "path_distance" => "路径距离",
        "edge_source" => "边权来源",
        "modularity" => "模块度",
        "rank" => "排名",
        "score" => "得分",
        "max_similarity" => "最大相似度",
        "mmr_score" => "MMR 选择分",
        "term_count_in_doc" => "文档内频次",
        "tf_in_year" => "年度词频",
        "df_in_year" => "年度文档数",
        "ratio_in_year" => "年度占比",
        "scope" => "范围",
        "keyword" => "关键词",
        "source_fields" => "候选来源",
        "cluster_id" => "分组",
        "topic_id" => "主题编号",
        "topic_label" => "主题",
        "distance_to_centroid" => "中心距离",
        "is_label_term" => "代表词",
        "representative_terms" => "代表词项",
        "selected" => "选用",
        "year" => "年份",
        "source" => "来源",
        "doc_id" => "文档编号",
        "source_profile" => "来源类型",
        "raw_text" => "原始正文",
        "clean_text" => "清洗后正文",
        "normalized_text" => "标准化正文",
        "tokens" => "词项",
        "phrase_hits" => "命中短语",
        "filtered_tokens" => "保留词项",
        "institution" => "机构",
        "author" => "作者",
        "country_or_region" => "国家或地区",
        "category_or_tag" => "类别或标签",
        "keyword_field" => "关键词字段",
        "status" => "状态",
        "raw_hash" => "原文指纹",
        "extra_metadata" => "补充信息",
        "language" => "语言",
        "target" => "目标",
        "notes" => "备注",
        "last_hits" => "上次审计命中",
        "occurrences" => "出现次数",
        "rule_entry_id" => "词条编号",
        "hits" => "词表原始计数",
        "enabled" => "启用",
        "tags" => "标签",
        "position" => "词序（从 0 起）",
        "source_term" => "原词",
        "target_term" => "目标词",
        "rule_type" => "规则类型",
        "rule_source" => "规则来源",
        "rule_key" => "规则键",
        "action" => "动作",
        "review_id" => "任务编号",
        "review_type" => "复核类型",
        "description" => "说明",
        "payload" => "建议",
        "target_ref" => "对象",
        "resolution" => "处理结果",
        "experiment_id" => "实验编号",
        "variant_matrix" => "实验方案",
        "workflow_id" => "流程编号",
        "workflow_name" => "工作流",
        "project_id" => "项目编号",
        "run_id" => "运行编号",
        "updated_at" => "更新时间",
        "created_at" => "创建时间",
        "started_at" => "开始时间",
        "ended_at" => "结束时间",
        "duration_ms" => "耗时 (ms)",
        "cache_hit" => "使用缓存",
        "node_id" => "节点编号",
        "node_type" => "节点类型",
        "label" => "名称",
        "output_summary" => "输出摘要",
        "processed_document_count" => "处理文档",
        "run_mode" => "运行模式",
        "level" => "级别",
        "message" => "信息",
        "step" => "步骤",
        "timestamp" => "时间",
        "row_count" => "行数",
        "path" => "路径",
        "artifact_id" => "产物编号",
        "preview_rows" => "预览行数",
        _ => columns::semantic_name(s),
    }
}
pub mod charts;

pub(super) fn search_number(value: f64) -> String {
    if value != 0. && value.abs() < 0.0001 {
        format!("{value:.3e}")
    } else {
        format!("{value:.5}")
    }
}

pub fn result_name(key: &str) -> &str {
    if result_base(key) == "document_changes" {
        return "文档去留记录";
    }
    if let Some(step) = textflow_core::views::TableTransform::from_output(result_base(key)) {
        return step.spec().title;
    }
    match key {
        "filtered_documents" => "逐篇分词",
        "text_documents" => "逐篇文本",
        "focused_documents" => "逐篇聚焦词项",
        "source_rows" => "输入数据表",
        "weighted_terms" => "词项与权重",
        "term_cloud" => "词云图",
        "report_panels" => "报告面板",
        "class_scores" => "分类原分",
        "class_decisions" => "分类判定",
        "reviewed_decisions" => "人工核定对照",
        "classification_cells" => "分类混淆矩阵",
        "correlation_table" => "变量相关分析",
        "classification_curve" => "分类阈值扫描",
        "curve_plot" => "分类评价曲线",
        "trend_plot" => "年度趋势图",
        "scatter_plot" => "散点与投影图",
        "heatmap_plot" => "矩阵热图",
        "value_plot" => "分组条柱图",
        "distribution_plot" => "数值分布图",
        "network_plot" => "关系网络图",
        "flow_plot" => "两阶段流向图",
        "term_ranking" => "排行图",
        "frequency_table" => "词频统计",
        "term_document_table" => "词项与文档",
        "term_year_table" => "词项与年份",
        "cooccurrence_table" => "词项共现",
        "similarity_table" => "相似文档",
        "document_group_summary" => "文档组概览",
        "institution_group_summary" => "机构分组口径",
        "topic_summary_table" => "主题概览",
        "topic_term_table" => "主题与词项",
        "document_topic_table" => "文档与主题",
        "selected_feature_terms" => "特征词筛选",
        "focus_term_summary" => "关注词汇总",
        "keyword_result" => "关键词提取",
        "document_keyword_rows" => "逐篇关键词",
        "project_keyword_rows" => "项目关键词",
        "keyword_cluster_result" => "关键词聚类",
        "institution_keyword_cooccurrence" => "机构与关键词",
        "institution_topic_cooccurrence" => "机构与主题",
        "clustering_result" => "文档聚类",
        "graph_node_table" => "网络节点",
        "graph_edge_table" => "网络连边",
        "graph_metric_table" => "网络指标",
        "community_table" => "社群划分",
        "main_path_table" => "共现骨干",
        "relation_edges" => "网络边",
        "relation_positions" => "网络位置",
        "relation_groups" => "顶点分组",
        "relation_backbone" => "图骨干",
        "term_space" => "词袋矩阵",
        "vector_space" => "向量矩阵",
        "matrix_members" => "向量分组",
        "matrix_coordinates" => "主成分坐标",
        "provided_members" => "固定成员",
        "matrix_metrics" => "原空间评价",
        "matrix_study" => "矩阵研究指标",
        "institution_members" => "机构分组统计表",
        "group_summary" => "分组规模",
        "group_agreement" => "分组比较",
        "link_prediction_table" => "关联预测",
        "technology_indicator_table" => "技术指标",
        "technology_classification_table" => "技术分类",
        "audit_table" => "规则命中记录",
        "metadata_audit_table" => "元数据更改记录",
        "time_bucket_assignments" => "时间分桶",
        "document_fields" => "文档字段表",
        "split_assignments" => "语料子集",
        "group_compare_table" => "分组比较",
        "keyness_table" => "关键性分析",
        "cluster_evaluation_table" => "聚类评估",
        "conditional_route_summary" => "分流摘要",
        "matched_table" => "匹配记录",
        "unmatched_table" => "未匹配记录",
        "joined_table" => "连接结果",
        "result_gate_summary" => "阈值判定",
        "passed_table" => "通过阈值",
        "blocked_table" => "未通过阈值",
        "review_gate_summary" => "复核判定",
        "approved_payload" => "复核已放行",
        "blocked_payload" => "复核待放行",
        "wasm_table" => "插件结果",
        _ => textflow_core::semantic::title(key).unwrap_or(key),
    }
}

/// Carry the real group number in the first column even on compact screens.
/// A requested K can be larger than the number of distinct document vectors.
pub(super) fn evaluation_row(table: &str, row: &Value) -> Option<String> {
    if result_base(table) != "cluster_evaluation_table" {
        return None;
    }
    let label = match row["row_type"].as_str()? {
        "cluster" => return Some(format!("组 {}", row["cluster_id"].as_u64()?)),
        "overall" => "当前",
        "candidate" => "候选",
        _ => return None,
    };
    let requested = row["requested_k"].as_u64()?;
    let actual = row["cluster_count"].as_u64()?;
    Some(if actual == requested {
        format!("{label} K={actual}")
    } else {
        format!("{label} {requested}→{actual} 组")
    })
}

/// Use the table-specific dictionary for every string cell. Keeping a second
/// list of keys in the grid once hid translations for several newer tables.
pub(super) fn metric_value(table: &str, key: &str, row: &Value) -> String {
    if key == "row_type"
        && let Some(group) = evaluation_row(table, row)
    {
        return group;
    }
    metric_label(table, key, field(row, key)).map_or_else(|| display(&row[key]), str::to_owned)
}

/// Presentation only. The row inspector, clipboard and file exports keep the
/// stable schema; unrelated reports may reuse the same column names.
pub(super) fn metric_label(table: &str, field: &str, value: &str) -> Option<&'static str> {
    let base = match result_base(table) {
        "document_keyword_rows" | "project_keyword_rows" => "keyword_result",
        other => other,
    };
    match (base, field, value) {
        ("document_topic_table", "example_role", "representative") => Some("代表"),
        ("document_topic_table", "example_role", "boundary") => Some("边界"),
        ("document_topic_table", "example_role", "representative_boundary") => Some("代表及边界"),
        ("institution_group_summary", "basis", "keyword_members") => Some("已有词簇"),
        ("institution_group_summary", "basis", "document_members") => Some("文档聚类"),
        ("institution_group_summary", "basis", "refit") => Some("单独拟合主题"),
        ("topic_summary_table", "label_source", "anchor") => Some("按词锁定"),
        ("topic_summary_table", "label_source", "renamed") => Some("按编号命名"),
        ("topic_summary_table", "label_source", "automatic") => Some("自动命名"),
        ("cluster_evaluation_table", "row_type", "overall") => Some("当前分组"),
        ("cluster_evaluation_table", "row_type", "cluster") => Some("组内明细"),
        ("cluster_evaluation_table", "row_type", "candidate") => Some("候选方案"),
        ("cluster_evaluation_table", "evaluation_space", "tfidf") => Some("原聚类向量"),
        ("cluster_evaluation_table", "evaluation_space", "projection") => Some("二维投影"),
        ("cluster_evaluation_table", "evaluation_distance", "cosine") => Some("余弦"),
        ("cluster_evaluation_table", "evaluation_distance", "euclidean") => Some("欧氏"),
        ("cluster_evaluation_table", "evaluation_distance", "manhattan") => Some("曼哈顿"),
        ("cluster_evaluation_table", "document_weight", "tfidf") => Some("TF-IDF"),
        ("cluster_evaluation_table", "document_weight", "binary") => Some("出现与否"),
        ("cluster_evaluation_table", "document_weight", "sqrt") => Some("TF-IDF 平方根"),
        ("cooccurrence_table", "count_unit", "window") => Some("滑动窗口"),
        ("cooccurrence_table", "count_unit", "sentence") => Some("句子"),
        ("cooccurrence_table", "count_unit", "document") => Some("文档"),
        ("cooccurrence_table", "score_method", "log_count") => Some("对数压缩"),
        ("cooccurrence_table", "score_method", "count") => Some("次数"),
        ("cooccurrence_table", "score_method", "share") => Some("占比"),
        ("cooccurrence_table", "score_method", "pmi") => Some("PMI"),
        ("cooccurrence_table", "score_method", "npmi") => Some("NPMI"),
        ("cooccurrence_table", "score_method", "llr") => Some("LLR"),
        ("graph_edge_table", "edge_source", "count") => Some("共现次数"),
        ("graph_edge_table", "edge_source", "score") => Some("正分值"),
        ("graph_edge_table", "edge_source", "binary") => Some("无权"),
        ("graph_metric_table", "path_distance", "raw") => Some("原始边权"),
        ("graph_metric_table", "path_distance", "steps") => Some("边数"),
        ("graph_metric_table", "path_distance", "inverse") => Some("边权倒数"),
        (
            "institution_keyword_cooccurrence"
            | "institution_topic_cooccurrence"
            | "institution_members",
            "counting",
            mode,
        ) => match mode {
            "whole" => Some("保留整格"),
            "first" => Some("首家"),
            "full" => Some("每家各一"),
            "fractional" => Some("均分"),
            _ => None,
        },
        ("semantic_search" | "semantic_rerank", "search_method", "bm25_rrf") => {
            Some("排名融合（RRF）")
        }
        ("semantic_search" | "semantic_rerank", "search_method", "cosine") => Some("余弦相似度"),
        ("keyword_result", "scope", "doc") => Some("单篇"),
        ("keyword_result", "scope", "project") => Some("全项目"),
        ("keyword_result", "source_fields", "title") => Some("标题"),
        ("keyword_result", "source_fields", "filtered_tokens") => Some("正文"),
        ("keyword_result", "source_fields", "keyword_field") => Some("导入关键词"),
        ("keyword_result", "source_fields", "title+filtered_tokens") => Some("标题、正文"),
        ("keyword_result", "source_fields", "title+keyword_field") => Some("标题、导入关键词"),
        ("keyword_result", "source_fields", "filtered_tokens+keyword_field") => {
            Some("正文、导入关键词")
        }
        ("keyword_result", "source_fields", "title+filtered_tokens+keyword_field") => {
            Some("标题、正文、导入关键词")
        }
        ("similarity_table", "similarity_method", "cosine") => Some("TF-IDF 余弦"),
        ("similarity_table", "similarity_method", "jaccard") => Some("Jaccard"),
        ("similarity_table", "similarity_method", "dice") => Some("Sørensen–Dice"),
        ("group_compare_table" | "keyness_table", "count_unit", "token") => Some("词次"),
        ("group_compare_table" | "keyness_table", "count_unit", "document") => Some("文档有无"),
        ("group_compare_table" | "keyness_table", "smoothing", "none") => Some("不平滑"),
        ("group_compare_table" | "keyness_table", "smoothing", "jeffreys") => Some("Jeffreys"),
        ("group_compare_table" | "keyness_table", "smoothing", "laplace") => Some("Laplace"),
        ("keyness_table", "p_adjustment", "bh") => Some("BH 校正"),
        ("keyness_table", "p_adjustment", "bonferroni") => Some("Bonferroni 校正"),
        ("keyness_table", "p_adjustment", "none") => Some("不校正"),
        _ => None,
    }
}

fn lexical_label(method: &str) -> Option<&'static str> {
    // Quick Statistics stores the executed stage's display label. Saved
    // runs normally have the wire value as well, including for Auto.
    Some(match method {
        "tfidf" | "TF-IDF" | "平滑 TF-IDF" | "自动 · 平滑 TF-IDF" => "TF-IDF",
        "yake" | "YAKE" | "自动 · YAKE" => "YAKE",
        "textrank" | "text_rank" | "TextRank" => "TextRank",
        "positionrank" | "position_rank" | "PositionRank" => "PositionRank",
        "topicrank" | "topic_rank" | "TopicRank" => "TopicRank",
        "multipartiterank" | "multipartite_rank" | "MultipartiteRank" => "MultipartiteRank",
        "rake" | "RAKE" => "RAKE",
        "c_value" | "cvalue" | "C-Value" => "C-Value",
        "nc_value" | "ncvalue" | "NC-Value" => "NC-Value",
        _ => return None,
    })
}

/// Resolve the operation that published this table. The unsuffixed stage
/// belongs to the primary output only, never to a missing secondary branch.
fn keyword_method(trace: &Value, key: &str) -> Option<&'static str> {
    let key = if matches!(
        result_base(key),
        "document_keyword_rows" | "project_keyword_rows"
    ) {
        trace["analysis_outputs"][key]["source"].as_str()?
    } else {
        key
    };
    let base = result_base(key);
    let stage = match base {
        "keyword_result" => "keyword_extraction",
        "semantic_keywords" => "semantic_keywords",
        _ => return None,
    };
    let ops = &trace["operations"];
    let bound = trace["analysis_outputs"][key]["node_id"]
        .as_str()
        .and_then(|id| ops.get(format!("@{id}")));
    let Some(op) = bound.or_else(|| ops.get(stage).filter(|_| key == base)) else {
        return if key == "keyword_result" {
            lexical_label(field(trace, "keyword_label"))
        } else {
            None
        };
    };
    let details = &op["details"];
    if base == "keyword_result" {
        return lexical_label(field(details, "keyword_method"))
            .or_else(|| lexical_label(field(op, "method")));
    }
    let owner = match details["shared_with"].as_str() {
        Some(id) => &ops.get(id)?["details"],
        None => details,
    };
    let audit = &owner["analysis"]["keywords"];
    Some(match (field(audit, "method"), audit["mmr"] == true) {
        ("embedrank", true) => "EmbedRank + MMR",
        ("embedrank", false) => "EmbedRank",
        ("keybert" | "document_phrase_cosine", true) => "KeyBERT + MMR",
        ("keybert" | "document_phrase_cosine", false) => "KeyBERT",
        _ => return None,
    })
}

fn keyword_branch(trace: &Value, key: &str, route: Option<&str>) -> Option<String> {
    let base = result_base(key);
    let outputs = &trace["analysis_outputs"];
    if !matches!(
        base,
        "keyword_result" | "document_keyword_rows" | "project_keyword_rows" | "semantic_keywords"
    ) || (key == base && outputs.get(format!("{base}__2")).is_none())
    {
        return None;
    }
    let info = outputs.get(key)?;
    let title = result_name(base);
    let label = field(info, "label").trim();
    let ordinal = info["ordinal"].as_u64().unwrap_or(1);
    let caption = if textflow_core::is_default_branch_label(base, label, ordinal) {
        keyword_method(trace, key)
    } else {
        Some(label)
    };
    let mut name = format!("{title} {ordinal}");
    if let Some(caption) = caption {
        name.push_str(" · ");
        name.push_str(caption);
    }
    if let Some(route) = route.filter(|r| !r.is_empty() && Some(*r) != caption) {
        name.push_str(" · ");
        name.push_str(&clip(route, 14));
    }
    Some(name)
}

// A chart is identified by its saved title and instance, even if the
// draft has since been edited. Keep a stable ordinal for repeated labels.
fn figure_title(key: &str, run: &Value, preview: &Value) -> Option<String> {
    if !charts::mapped(key) {
        return None;
    }
    let base = result_base(key);
    let caption = rows(preview)
        .first()
        .map(|r| field(r, "view_title").trim())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            rows(&run["artifacts"])
                .iter()
                .find(|a| a["result_key"] == key)
                .map(|a| field(a, "sheet_label").trim())
        })?;
    if caption.is_empty() {
        return None;
    }
    let kind = result_name(base);
    let slot = key.strip_prefix(base)?.strip_prefix("__");
    let label = match slot {
        Some(n) => format!("图 {n} · {caption}"),
        None => caption.to_owned(),
    };
    Some(if caption == kind {
        label
    } else {
        format!("{label} · {kind}")
    })
}

fn picker_title(key: &str, title: String, wide: bool) -> String {
    let base = result_base(key);
    if (!matches!(
        base,
        "keyword_result" | "document_keyword_rows" | "project_keyword_rows" | "semantic_keywords"
    ) && !textflow_core::retrieval::is_search(key)
        && !charts::mapped(key))
        || title == result_name(base)
    {
        return title;
    }
    // Keep the complete name for Find and other views. In the picker, allow
    // room for an ASCII method and curb long user labels or route names.
    let mut remaining = if wide { 44 } else { 32 };
    for (i, c) in title.char_indices() {
        remaining -= if c.is_ascii() { 1 } else { 2 };
        if remaining < 0 {
            return format!("{}…", title[..i].trim_end_matches([' ', '·']));
        }
    }
    title
}

impl Studio {
    pub(crate) fn phrase_title(&self, term: &str) -> Option<&str> {
        if !term.contains('_') {
            return None;
        }
        let summary = if let Some(meta) = &self.analysis.quick {
            meta
        } else {
            &self.project()?.latest()?["execution_plan"]
        };
        summary["phrase_labels"].get(term)?.as_str()
    }
    pub(super) fn result_title(&self, key: &str) -> String {
        let base = result_base(key);
        let title = result_name(base);
        if self.analysis.quick.is_some() {
            return title.to_owned();
        }
        let Some(project) = self.project() else {
            return title.to_owned();
        };
        let Some(run) = project.latest() else {
            return title.to_owned();
        };
        if let Some(name) = figure_title(key, run, &project.results[key]) {
            return name;
        }
        let trace = &run["execution_plan"];
        let map = &trace["analysis_outputs"];
        let info = &map[key];
        let title = if base == "wasm_table" && !field(info, "label").is_empty() {
            field(info, "label")
        } else {
            title
        };
        let route = info["route"]
            .as_u64()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| trace["route_names"][i as usize].as_str());
        if let Some(name) = keyword_branch(trace, key, route) {
            return name;
        }
        if let Some(name) = retrieval::branch(trace, key, &project.results[key]) {
            return name;
        }
        if let Some(name) = route {
            let index = info["ordinal"].as_u64().unwrap_or(1);
            let suffix = if let Some(w) = info["window"].as_u64() {
                format!(" · 窗口 {w}")
            } else {
                String::new()
            };
            return format!("{title} {index} · {}{suffix}", clip(name, 14));
        }
        if info.is_null() || (base == key && map.get(format!("{base}__2")).is_none()) {
            return title.to_owned();
        }
        let n = info["ordinal"].as_u64().unwrap_or(1);
        let label = field(info, "label");
        if let Some(window) = info["window"].as_u64() {
            return format!("{title} {n} · 窗口 {window}");
        }
        if let Some(top) = info["top_n"].as_u64() {
            return format!("{title} {n} · 前 {top} 项");
        }
        if label.is_empty() || title == label {
            format!("{title} {n}")
        } else {
            format!("{title} {n} · {label}")
        }
    }
    pub(super) fn result_choices(&self) -> Vec<&str> {
        if let Some(meta) = &self.analysis.quick {
            quick::quick_keys(meta)
        } else {
            self.project().map_or_else(Vec::new, method::keys)
        }
    }
    // Chart and grid share the same viewport whether the assistant is open or closed.
    fn chart_space(&self) -> f32 {
        self.height
            - if self.is_classification() { 36. } else { 0. }
            - if let Some(meta) = self.analysis.quick.as_ref() {
                if Self::quick_has_diagnostic(meta) {
                    88.
                } else {
                    44.
                }
            } else {
                0.
            }
    }
    pub(crate) fn chart_alone(&self) -> bool {
        // Leave room for four fully visible records when sharing space
        // with a chart. Short windows switch between the two views.
        self.chart_space() < 534.
    }
    pub(crate) fn showing_chart(&self) -> bool {
        if self.chart_alone() {
            self.analysis.compact_chart
        } else {
            self.analysis.chart
        }
    }
    pub(crate) fn reveal_result_grid(&mut self) {
        if self.chart_alone() {
            self.analysis.compact_chart = false;
        }
    }
    /// Scroll the current table to a source record without changing filters,
    /// the displayed table, the chart toggle, or the user's selection.
    pub(crate) fn reveal_result_row(&self, record: usize) -> bool {
        self.page == Page::Results
            && self.analysis.evidence.is_none()
            && self.analysis.comparison.is_none()
            && !(self.chart_alone()
                && self.showing_chart()
                && charts::supported(&self.analysis.key))
            && self.grid.reveal_record(record)
    }
    pub(crate) fn toggle_chart(&mut self) {
        if self.chart_alone() {
            self.analysis.compact_chart = !self.analysis.compact_chart
        } else {
            self.analysis.chart = !self.analysis.chart
        }
    }
    pub fn choose_result(&mut self, key: String, w: &mut Window, cx: &mut Context<Self>) {
        if charts::mapped(&key) {
            self.orb_yield_to_figure(w, cx);
        }
        self.analysis = Analysis {
            key,
            chart: true,
            quick: self.analysis.quick.take(),
            ..Default::default()
        };
        if self.page != Page::Results {
            self.go(Page::Results, w, cx);
            return;
        }
        self.grid.reset();
        self.clear_query(w, cx);
        w.focus(&self.focus, cx);
        self.prefetch_result(w, cx);
        cx.notify();
    }

    /// Selection cancels the previous task. This is a background read, never
    /// a busy/modal action. An error leaves the explicit loading path intact.
    pub fn prefetch_result(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.live_engine().is_none()
            || self.page != Page::Results
            || self.busy.is_some()
            || self.analysis.full.is_some()
            || self.analysis.comparison.is_some()
            || self.analysis.loading.is_some()
        {
            return;
        }
        let Some(pr) = self.project() else { return };
        let key = self.analysis.key.clone();
        let (op, expected, payload) = if let Some(meta) = &self.analysis.quick {
            (
                Op::LoadQuickTable,
                meta["result_counts"][&key].as_u64().unwrap_or_default() as usize,
                json!({"project_id":pr.id,"key":key,"input_sha256":meta["input_sha256"]}),
            )
        } else {
            (
                Op::LoadResult,
                pr.result_counts.get(&key).copied().unwrap_or_default(),
                json!({"project_id":pr.id,"key":key,"prefetch":true}),
            )
        };
        if expected <= self.record_count() || expected > 12_000 || !charts::supported(&key) {
            return;
        }
        self.analysis.loading = Some(cx.spawn_in(w, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(45))
                .await;
            let rx = this
                .update(cx, |s, _| s.live_engine()?.submit(op, payload).ok())
                .ok()
                .flatten();
            let mut loaded = None;
            if let Some(rx) = rx {
                while let Ok(event) = rx.recv().await {
                    if let Event::Complete(res) = event {
                        if let Ok(mut response) = res
                            && response.value["key"] == key
                            && rows(&response.value["rows"]).len() == expected
                        {
                            loaded = Some(response.value["rows"].take());
                        }
                        break;
                    }
                }
            }
            let _ = this.update(cx, |s, cx| {
                if s.page == Page::Results
                    && s.analysis.key == key
                    && (op == Op::LoadQuickTable) == s.analysis.quick.is_some()
                {
                    s.analysis.loading = None;
                    if loaded.is_some() {
                        s.analysis.full = loaded.map(Into::into);
                        s.rebuild_grid(cx);
                    }
                    cx.notify();
                }
            });
        }));
    }

    pub fn results(&self, p: Palette, cx: &Context<Self>) -> Div {
        if let Some(reader) = &self.analysis.evidence {
            return self.evidence_view(reader, p, cx);
        }
        if let Some(view) = &self.analysis.comparison {
            return self.counts_body(view, p, cx);
        }
        let Some(pr) = self.project() else {
            return div();
        };
        let quick = self.analysis.quick.as_ref();
        let keys = self.result_choices();
        if keys.is_empty() {
            return col()
                .flex_1()
                .justify_center()
                .items_center()
                .gap(px(8.))
                .child(div().child(blank(
                    Icon::ChartNoAxesCombined,
                    "尚无分析结果",
                    "运行工作流后，在这里查看图表、检索每条记录或导出报告。",
                    p,
                )))
                .child(
                    button("open-workflow", Icon::Workflow, "查看工作流", false, cx)
                        .map(|b| self.orb_region(b.relative(), "results-workflow"))
                        .on_click(cx.listener(|s, _, w, cx| s.go(Page::Workflow, w, cx))),
                );
        }
        let key = &self.analysis.key;
        let wide = self.panel_width > 815.;
        let loaded = self.record_count();
        let total = quick
            .map_or_else(
                || pr.result_counts.get(key).copied(),
                |meta| meta["result_counts"][key].as_u64().map(|n| n as usize),
            )
            .unwrap_or(loaded);
        let subset = loaded < total;
        let limit = self.analysis.frequency_limit(pr, loaded);
        let chart = charts::supported(key);
        let method = quick
            .or_else(|| pr.latest().map(|r| &r["execution_plan"]))
            .and_then(|trace| method::for_table(trace, key));
        let options = keys
            .into_iter()
            .map(|k| {
                Choice::new(
                    picker_title(k, self.result_title(k), wide),
                    k == key,
                    k.to_owned(),
                )
            })
            .collect();
        let selector = Picker::new(
            "result-picker",
            "结果表",
            options,
            cx.listener(|s, key: &String, w, cx| s.choose_result(key.clone(), w, cx)),
        );
        let toolbar_gap = px(if wide { 11. } else { 6. });
        let actions = row()
            .gap(toolbar_gap)
            .flex_shrink_0()
            .when(subset && self.analysis.loading.is_some(), |d| {
                d.child(tiny(format!("读取 {} 行", count(total)), p))
            })
            .when(subset && self.analysis.loading.is_none(), |d| {
                d.child(
                    link("load-all", format!("加载全部 {}", count(total)), p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Some(meta) = &s.analysis.quick {
                                s.send(
                                Op::LoadQuickTable,
                                json!({"key":s.analysis.key,"input_sha256":meta["input_sha256"]}),
                                w,
                                cx,
                            )
                            } else {
                                s.send(Op::LoadResult, json!({"key":s.analysis.key}), w, cx)
                            }
                        })),
                )
            })
            .when(self.can_reuse_result(), |d| {
                d.child(overview::tutorial::probe(
                    "promote-chart",
                    mini(
                        "promote-chart",
                        Icon::ChartNoAxesCombined,
                        "复用结果 · 制图、筛词或回选文档",
                        p,
                    )
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.reuse_result(w, cx))),
                ))
            })
            .when(self.has_panel(), |d| d.child(self.panel_button(p, cx)))
            .when(self.can_profile(), |d| d.child(self.profile_button(p, cx)))
            .when(self.can_trace(), |d| d.child(self.trace_button(p, cx)))
            .when(self.evidence_target().is_some(), |d| {
                let reader = if wide {
                    link("read-evidence", "查语境", p)
                        .guided(self, p)
                        .child(icon(Icon::BookOpen, 15., brand(p)))
                } else {
                    mini("read-evidence", Icon::BookOpen, "查语境  Ctrl+E", p).guided(self, p)
                };
                d.child(
                    row()
                        .flex_shrink_0()
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("read-evidence", &_bounds, _cx)
                        })
                        .child(reader.on_click(cx.listener(|s, _, w, cx| s.open_evidence(w, cx)))),
                )
            })
            .when(wide && self.grid.items.selected.is_some(), |d| {
                d.child(
                    mini("copy-result", Icon::Copy, "复制选中行和列名  Ctrl+C", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, _, cx| s.copy_result(false, cx))),
                )
            })
            .when(
                self.height <= 620. && quick.is_none() && self.grid.items.selected.is_some(),
                |d| {
                    d.child(
                        mini("review-result", Icon::ClipboardCheck, "提交复核", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.new_review(w, cx))),
                    )
                },
            )
            .child(
                mini("columns", Icon::Columns3, "选择显示列", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.choose_columns(w, cx))),
            )
            .when(chart, |d| {
                d.child(overview::tutorial::probe(
                    "chart-switch",
                    tool(
                        "chart-switch",
                        Icon::ChartColumn,
                        if self.chart_alone() {
                            if self.showing_chart() {
                                "返回结果表"
                            } else {
                                "切换到图表"
                            }
                        } else {
                            "显示或收起图表"
                        },
                        self.showing_chart(),
                        cx,
                    )
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.toggle_chart();
                        // A chart-only view hands navigation back to the grid,
                        // just like selecting a bar. In split view the toggle
                        // stays focused so the user can hide or show it again.
                        if s.chart_alone() && !s.showing_chart() {
                            w.focus(&s.focus, cx);
                        }
                        cx.notify()
                    })),
                ))
            })
            .child(
                mini("row-details", Icon::Info, "查看完整记录", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.activate_row(w, cx))),
            );
        // Keep enough room for the search field and the selection count.
        // Wrap the actions together when a long table name leaves too little
        // space. Brushing a chart must not change the height of this bar.
        let bar = row()
            .flex_wrap()
            .justify_end()
            .gap(toolbar_gap)
            .flex_shrink_0()
            .child(self.coach_frame(
                "result-picker",
                overview::tutorial::probe("result-picker", selector),
                p,
            ))
            .child(self.search_row(p).min_w(px(196.)))
            .child(actions);
        let mut body = col()
            .flex_1()
            .min_h_0()
            .p(px(if wide { 19. } else { 13. }))
            .gap(px(if self.height < 540. { 7. } else { 12. }))
            .when_some(quick, |body, meta| {
                body.child(self.quick_banner(meta, p, cx))
                    .children(self.quick_diagnostic(meta, p, cx))
            })
            .child(self.orb_region(bar.relative(), "results-toolbar"));
        let has_method = method.is_some();
        if let Some(method) = method {
            body = body.child(method.render(p, cx));
        }
        if self.is_classification() {
            body = body.child(self.classification_bar(subset, p, cx));
        }
        let search = textflow_core::retrieval::is_search(&self.analysis.key);
        if search {
            body = body.child(self.retrieval_banner(p, cx));
        }
        let indices = &self.grid.items.visible;
        if subset {
            body = body.child(
                row()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .child(icon(Icon::Info, 14., p.blue))
                    .child(tiny(
                        format!(
                            "正在预览前 {} 行。筛选和图表仅覆盖已加载的数据，导出使用完整结果。",
                            count(loaded)
                        ),
                        p,
                    )),
            );
        }
        if let Some(n) = limit {
            let (hint, action) = if self.analysis.all_frequencies {
                (
                    format!("{} 行中展示 {} 行", count(total), count(indices.len())),
                    format!("只看前 {} 项", count(n)),
                )
            } else {
                (
                    if indices.len() == n {
                        format!("{} 行中展示前 {} 行", count(total), count(n))
                    } else {
                        format!(
                            "{} 行中展示 {} 行 · 在前 {} 行内筛选",
                            count(total),
                            count(indices.len()),
                            count(n)
                        )
                    },
                    format!("显示全部 {} 项", count(total)),
                )
            };
            body =
                body.child(
                    row()
                        .flex_shrink_0()
                        .gap(px(7.))
                        .child(icon(Icon::Info, 14., p.blue))
                        .child(tiny(hint, p))
                        .child(link("toggle-top", action, p).guided(self, p).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.analysis.all_frequencies = !s.analysis.all_frequencies;
                                s.rebuild_grid(cx);
                                cx.notify()
                            }),
                        )),
                );
        }
        if total == 0
            && quick.is_none()
            && pr.latest().is_some_and(|run| {
                rows(&run["target_scope"]["outputs"])
                    .iter()
                    .any(|o| o["result_key"] == *key)
            })
        {
            return body.child(blank(
                Icon::ChartNoAxesCombined,
                "此输出有 0 行",
                "局部运行已完成。可在运行记录核对上游数量和筛选条件，或返回画布查看其他输出。",
                p,
            ));
        }
        if chart && self.showing_chart() && !indices.is_empty() {
            let reserve = if subset || limit.is_some() { 28. } else { 0. }
                + if search { 36. } else { 0. }
                + if has_method { 38. } else { 0. };
            let h = if self.chart_alone() {
                (self.chart_space() - if wide { 203. } else { 174. } - reserve).clamp(148., 320.)
            } else if charts::mapped(key) {
                (self.chart_space() * 0.54 - reserve).clamp(180., 540.)
            } else {
                (self.chart_space() * 0.295 - reserve).clamp(148., 320.)
            };
            let chart = self.coach_frame("select-chart", self.chart(h, p, cx), p);
            if self.chart_alone() {
                return body.child(self.orb_region(chart.relative(), "results-view"));
            }
            body = body.child(chart);
        }
        let columns = self.result_columns();
        body =
            body.child(self.orb_region(self.grid_view(columns, p, cx).relative(), "results-view"));
        if self.height > 620. && quick.is_none() {
            let stamp = pr
                .latest()
                .map_or_else(String::new, |r| timestamp(field(r, "started_at")));
            body = body.child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(tiny(
                        if wide {
                            "单击列名排序   ·   双击行查看所有字段   ·   Ctrl+C 复制"
                        } else {
                            "Ctrl+C 复制选中行"
                        },
                        p,
                    ))
                    .child(gap())
                    .when(self.grid.items.selected.is_some(), |d| {
                        d.child(
                            link("review-result", "提交复核", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.new_review(w, cx))),
                        )
                    })
                    .child(
                        link("source-run", format!("运行于 {stamp}"), p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.history.tab = 0;
                                s.history.index = s
                                    .project()
                                    .map_or(0, |pr| pr.run_history.len().saturating_sub(1));
                                s.go(Page::History, w, cx)
                            })),
                    ),
            )
        }
        body
    }

    pub fn export_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.export_run(false, w, cx);
    }
    pub fn export_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.export_run(true, w, cx);
    }
    fn export_run(&mut self, history: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project() else {
            return;
        };
        let Some(run) = (if history {
            project.run_history.get(self.history.index)
        } else {
            project.latest()
        }) else {
            return;
        };
        let files = rows(&project.results["report_files"]);
        let active = if history && self.history.tab == 4 {
            rows(&run["artifacts"])
                .iter()
                .find(|a| a["artifact_id"] == self.history.artifact_id && a["kind"] == "table")
                .map_or("", |a| field(a, "result_key"))
        } else if !history && self.page == Page::Results && self.analysis.quick.is_none() {
            &self.analysis.key
        } else {
            ""
        };
        let filtered = self.export_view_filtered();
        self.show(
            Self::export_options(
                run,
                files,
                history,
                active,
                filtered,
                self.result_subsets(
                    active,
                    rows(&run["artifacts"])
                        .iter()
                        .find(|a| a["kind"] == "table" && a["result_key"] == active)
                        .and_then(|a| a["row_count"].as_u64())
                        .unwrap_or_default(),
                ),
            ),
            w,
            cx,
        )
    }

    pub fn export_detail(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(export) = &self.export else { return };
        let dir = PathBuf::from(field(export, "export_dir"));
        let names = rows(&export["files"])
            .iter()
            .filter_map(|f| std::path::Path::new(field(f, "path")).file_name()?.to_str())
            .collect::<Vec<_>>();
        let mut fields = vec![
            Item::fact(
                FieldRole::ExportDirectory,
                "文件夹",
                dir.display().to_string(),
            ),
            Item::note(
                "已导出",
                if names.is_empty() {
                    "没有找到所选格式的输出文件。".to_owned()
                } else {
                    names.join("\n")
                },
            ),
        ];
        if names.iter().any(|n| n.ends_with(".html")) {
            fields.insert(
                0,
                Item::note(
                    "怎样查看结果",
                    if names
                        .iter()
                        .any(|n| n.ends_with(".csv") || n.ends_with(".xlsx"))
                    {
                        "HTML 展示图表和摘要。CSV 和 Excel 保留各自所列数据表的全部行。"
                    } else {
                        "HTML 默认每表预览前 12 行。要查看整张表，请在对应结果页选择「仅当前表」导出 CSV 或 Excel。"
                    },
                ),
            );
        }
        if !rows(&export["missing_formats"]).is_empty() {
            fields.insert(
                0,
                Item::fact(
                    FieldRole::MissingFormats,
                    "本次运行未生成",
                    format!(
                        "{}。{}",
                        display(&export["missing_formats"]),
                        if export["from_snapshot"] == true || export.get("quick_scope").is_some() {
                            "本次运行没有可绘制的相应数据。"
                        } else {
                            "下次导出可选自动补齐，或检查工作流输出节点。"
                        }
                    ),
                ),
            );
        }
        if let Some(scope) = export::receipt(export, self.export_view_filtered()) {
            fields.insert(0, scope);
        }
        let receipt = Form::new(format!("导出完成 · {} 个文件", names.len()), fields)
            .with_role(forms::FormRole::receipt(export))
            .dismiss_label("关闭");
        self.show(
            receipt.commit("打开文件夹", move |_, _, _, cx| {
                anyhow::ensure!(dir.is_dir(), "导出目录已经移动");
                cx.open_with_system(&dir);
                Ok(())
            }),
            w,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mapped_result_choice_distinguishes_instances_and_keeps_saved_titles() {
        let run = serde_json::json!({"artifacts":[{"result_key":"trend_plot","sheet_label":"原来标题"},{"result_key":"trend_plot__2","sheet_label":"各主题当年占比"}]});
        let title = super::figure_title(
            "trend_plot",
            &run,
            &serde_json::json!([{"view_title":"各主题年度篇数"}]),
        )
        .unwrap();
        assert!(title.starts_with("各主题年度篇数 · "));
        let second = super::figure_title("trend_plot__2", &run, &serde_json::Value::Null).unwrap();
        assert!(second.starts_with("图 2 · 各主题当年占比 · "));
        assert!(super::figure_title("frequency_table", &run, &serde_json::Value::Null).is_none());
    }
    use super::{Studio, result_name};
    use serde_json::json;

    #[test]
    fn an_export_role_does_not_depend_on_the_name_or_the_number_of_files() {
        use crate::forms::FormRole;
        let run = json!({"workflow_name":"词频","run_id":"r1"});
        let mut current = Studio::export_options(&run, &[], false, "", false, Default::default());
        let history = Studio::export_options(&run, &[], true, "", false, Default::default());
        let quick = Studio::quick_export_options(
            &json!({"result_counts":{"frequency_table":5},"input_sha256":"test"}),
            "frequency_table",
            false,
            Default::default(),
        );
        current.title.clone_from(&history.title);
        current.confirm = "另存";
        assert!(current.has_role(FormRole::RunExport));
        assert!(history.has_role(FormRole::HistoryExport));
        assert!(quick.has_role(FormRole::QuickExport));
        assert!(!current.role().is_receipt());
    }

    #[test]
    fn current_export_offers_all_formats_but_only_defaults_to_available_files_and_excel() {
        let run = json!({"workflow_name":"词频","run_id":"r1"});
        for (files, checked) in [
            (vec![json!("output.csv")], vec!["xlsx", "csv"]),
            (vec![json!("fig.svg")], vec!["xlsx", "svg"]),
            (
                vec![json!("report.html"), json!("chart.png")],
                vec!["xlsx", "png", "html"],
            ),
        ] {
            let form = Studio::export_options(&run, &files, false, "", false, Default::default());
            assert_eq!(form.title, "导出本次运行");
            assert_eq!(form.confirm, "开始导出");
            assert_eq!(
                form.fields
                    .iter()
                    .map(|f| f.key.as_str())
                    .collect::<Vec<_>>(),
                [
                    "scope",
                    "xlsx",
                    "csv",
                    "png",
                    "html",
                    "svg",
                    "from_snapshot",
                    "include_audit",
                    ""
                ]
            );
            for f in form.fields {
                assert_eq!(f.value == "true", checked.contains(&f.key.as_str()));
            }
        }
    }

    #[test]
    fn archive_and_missing_files_rebuild_with_vectors_and_audit_opt_in() {
        let run = json!({"workflow_name":"词频","run_id":"r1"});
        for form in [
            Studio::export_options(
                &run,
                &[json!("output.csv")],
                true,
                "",
                false,
                Default::default(),
            ),
            Studio::export_options(&run, &[], false, "", false, Default::default()),
        ] {
            assert_eq!(
                form.fields
                    .iter()
                    .filter(|f| !f.key.is_empty())
                    .map(|f| (f.key.as_str(), f.value.as_str()))
                    .collect::<Vec<_>>(),
                [
                    ("xlsx", "true"),
                    ("csv", "true"),
                    ("png", "true"),
                    ("html", "true"),
                    ("svg", "false"),
                    ("include_audit", "false"),
                ]
            );
        }
    }

    #[test]
    fn branch_labels_prefer_custom_titles_then_the_published_method() {
        let mut trace = json!({
            "analysis_outputs":{
                "keyword_result":{"node_id":"first","ordinal":1,"label":"关键词提取"},
                "keyword_result__2":{"node_id":"second","ordinal":2,"label":"  "}
            },
            "operations":{
                "keyword_extraction":{"details":{"keyword_method":"tfidf"}},
                "@first":{"details":{"requested_keyword_method":"auto","keyword_method":"yake"}},
                "@second":{"details":{"keyword_method":"nc_value"}}
            }
        });
        assert_eq!(
            super::keyword_branch(&trace, "keyword_result", None).unwrap(),
            "关键词提取 1 · YAKE"
        );
        let key = "keyword_result__2";
        assert_eq!(
            super::keyword_branch(&trace, key, Some("严格过滤")).unwrap(),
            "关键词提取 2 · NC-Value · 严格过滤"
        );
        trace["analysis_outputs"][key]["label"] = json!("关键词提取 · 2");
        assert_eq!(
            super::keyword_branch(&trace, key, None).unwrap(),
            "关键词提取 2 · NC-Value"
        );
        trace["analysis_outputs"][key]["label"] = json!("材料术语");
        assert_eq!(
            super::keyword_branch(&trace, key, None).unwrap(),
            "关键词提取 2 · 材料术语"
        );
        assert_eq!(super::keyword_method(&trace, key), Some("NC-Value"));
        trace["analysis_outputs"][key]["node_id"] = json!("absent");
        assert_eq!(super::keyword_method(&trace, key), None);
        trace["analysis_outputs"][key]["label"] = json!("关键词提取 · 2");
        assert_eq!(
            super::keyword_branch(&trace, key, None).unwrap(),
            "关键词提取 2"
        );
        assert_eq!(
            super::keyword_method(&trace, "keyword_cluster_result"),
            None
        );
    }

    #[test]
    fn compact_picker_keeps_the_method_and_limits_long_captions() {
        let key = "semantic_keywords__2";
        let mut trace = json!({
            "analysis_outputs":{(key):{"ordinal":2,"node_id":"words","label":"语义关键词"}},
            "operations":{
                "@words":{"details":{"shared_with":"@vectors"}},
                "@vectors":{"details":{"analysis":{"keywords":{"method":"embedrank","mmr":true}}}}
            }
        });
        let caption = super::keyword_branch(&trace, key, Some("文本预处理第二路")).unwrap();
        assert_eq!(caption, "语义关键词 2 · EmbedRank + MMR · 文本预处理第二路");
        trace["analysis_outputs"][key]["label"] = json!("语义关键词 · 2");
        assert_eq!(
            super::keyword_branch(&trace, key, None).unwrap(),
            "语义关键词 2 · EmbedRank + MMR"
        );
        trace["analysis_outputs"][key]["label"] = json!("筛选 · 2");
        assert_eq!(
            super::keyword_branch(&trace, key, None).unwrap(),
            "语义关键词 2 · 筛选 · 2"
        );
        assert_eq!(
            super::picker_title(key, caption, false),
            "语义关键词 2 · EmbedRank + MMR…"
        );
        let longest = "关键词提取 2 · MultipartiteRank";
        assert_eq!(
            super::picker_title("keyword_result__2", longest.into(), false),
            longest
        );
        assert_eq!(
            super::picker_title("frequency_table", "词频统计".into(), false),
            "词频统计"
        );
    }
    #[test]
    fn frequency_view_never_implies_the_preview_is_complete() {
        let run = json!({"execution_plan":{"frequency_top_n":15}});
        assert_eq!(super::frequency_limit(Some(&run), 50, 780), None);
        assert_eq!(super::frequency_limit(Some(&run), 780, 780), Some(15));
        assert_eq!(super::frequency_limit(Some(&run), 13, 13), None);
        assert_eq!(super::frequency_limit(None, 780, 780), None);
    }
    #[test]
    fn result_codes_are_translated_only_for_known_outputs() {
        use super::{evaluation_row, metric_label};
        let row = serde_json::json!({"row_type":"candidate","requested_k":8,"cluster_count":3});
        assert_eq!(
            evaluation_row("cluster_evaluation_table__2", &row).as_deref(),
            Some("候选 8→3 组")
        );
        assert!(evaluation_row("wasm_table", &row).is_none());
        assert_eq!(
            evaluation_row(
                "cluster_evaluation_table",
                &serde_json::json!({"row_type":"cluster","cluster_id":0})
            )
            .as_deref(),
            Some("组 0")
        );
        assert_eq!(metric_label("keyword_result", "scope", "doc"), Some("单篇"));
        assert_eq!(
            metric_label("keyword_result__2", "scope", "project"),
            Some("全项目")
        );
        assert_eq!(
            metric_label("similarity_table__3", "similarity_method", "dice"),
            Some("Sørensen–Dice")
        );
        assert_eq!(metric_label("keyword_result", "scope", "other"), None);
        assert_eq!(metric_label("wasm_table", "scope", "doc"), None);
    }
    #[test]
    fn the_grid_uses_new_metric_names_without_rewriting_raw_values() {
        let row = json!({"example_role":"representative_boundary","source_fields":"title+filtered_tokens",
            "smoothing":"none","p_adjustment":"bh","path_distance":"inverse"});
        assert_eq!(
            super::metric_value("document_topic_table__2", "example_role", &row),
            "代表及边界"
        );
        assert_eq!(
            super::metric_value("keyword_result", "source_fields", &row),
            "标题、正文"
        );
        assert_eq!(
            super::metric_value("keyness_table", "smoothing", &row),
            "不平滑"
        );
        assert_eq!(
            super::metric_value("keyness_table", "p_adjustment", &row),
            "BH 校正"
        );
        assert_eq!(
            super::metric_value("graph_metric_table", "path_distance", &row),
            "边权倒数"
        );
        assert_eq!(
            super::metric_value("wasm_table", "example_role", &row),
            "representative_boundary"
        );
        assert_eq!(row["example_role"], "representative_boundary");
    }
    #[test]
    fn builtins_are_localized_and_custom_keys_are_preserved() {
        for k in textflow_core::model::RESULT_ORDER {
            assert_ne!(result_name(k), *k);
        }
        assert_eq!(result_name("my_plugin"), "my_plugin");
    }
}
