//! Discover dynamic columns once per loaded table. A later batch of rows
//! can contain fields absent from the preview or selected rows.
use super::*;
use textflow_core::views::metrics;

fn aliasable(key: &str) -> bool {
    let base = textflow_core::result_base(key);
    matches!(
        base,
        "source_rows"
            | "joined_table"
            | "matched_table"
            | "unmatched_table"
            | "passed_table"
            | "blocked_table"
            | "approved_payload"
            | "blocked_payload"
            | "wasm_table"
    ) || base.starts_with("wasm_table__")
        || textflow_core::views::TABLE_STEPS
            .iter()
            .any(|s| s.2 == base && s.0 != "term_set")
}
fn variable_title<'a>(name: &'a str, measures: &metrics::Measures) -> &'a str {
    measures.get(name).map_or(name, |m| m.meaning().label)
}

use std::{
    borrow::Cow,
    collections::HashSet,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Default)]
pub struct Complete(Arc<Inner>);

#[derive(Default)]
struct Inner {
    data: Value,
    packed: Option<Arc<table::Packed>>,
    fields: OnceLock<Vec<String>>,
}

impl From<Value> for Complete {
    fn from(data: Value) -> Self {
        Self(Arc::new(Inner {
            data,
            packed: None,
            fields: Default::default(),
        }))
    }
}

impl Complete {
    pub fn from_packed(packed: Arc<table::Packed>) -> Self {
        let names = prioritize(packed.names().map(String::from).collect());
        Self(Arc::new(Inner {
            data: Value::Null,
            packed: Some(packed),
            fields: OnceLock::from(names),
        }))
    }
    pub fn packed(&self) -> Option<&table::Packed> {
        self.0.packed.as_deref()
    }
    pub fn default_columns(&self, width: f32) -> grid::Columns {
        let mut columns = visible(self.available(), width, &[]);
        if self.available().iter().any(|k| k == "semantic_rank") {
            let packed = self.packed().and_then(|p| p.row(0));
            let first = packed.as_ref().unwrap_or(&self.data()[0]);
            search_headings(
                &mut columns,
                textflow_core::retrieval::Score::of(first, &Value::Null),
            );
        }
        columns
    }
    pub fn data(&self) -> &Value {
        &self.0.data
    }
    pub fn index(&self) {
        self.0.fields.get_or_init(|| field_names(rows(self.data())));
    }
    fn available(&self) -> &[String] {
        self.0.fields.get().map_or(&[], Vec::as_slice)
    }
}

fn field_names(records: &[Value]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    for object in records.iter().filter_map(Value::as_object) {
        for k in object.keys() {
            if seen.insert(k) {
                keys.push(k.clone());
            }
        }
    }
    prioritize(keys)
}
// Preview, packed and dynamic tables share the same ordering. Only match
// new schemas by distinguishing names so existing analytic tables stay put.
fn semantic_priority(keys: &[String]) -> &'static [&'static str] {
    let has = |key: &str| keys.iter().any(|k| k == key);
    if has("scope") && has("doc_id") && has("keyword") && has("rank") {
        // A learner needs to distinguish document hits from aggregate keywords
        // before opening a concordance, even in the three-column layout.
        &[
            "keyword",
            "doc_id",
            "scope",
            "source_fields",
            "rank",
            "score",
            "document_count",
        ]
    } else if has("tf") && has("df") && has("ratio") && has("term") {
        &[
            "term",
            "tf",
            "df",
            "ratio",
            "coverage_ratio",
            "retained_tokens",
            "documents_in_scope",
            "first_year",
            "last_year",
            "word_length",
            "avg_per_doc",
        ]
    } else if has("topic_coherence_npmi") {
        &[
            "topic_label",
            "document_count",
            "topic_coherence_npmi",
            "topic_stability",
            "topic_id",
            "top_terms",
            "topic_exclusivity",
            "topic_diversity",
            "topic_year_counts",
            "label_source",
        ]
    } else if has("topic_score_share") {
        &[
            "topic_label",
            "doc_id",
            "example_role",
            "topic_margin",
            "title",
            "topic_score_share",
            "second_topic_label",
            "year",
            "topic_year_count",
            "topic_year_share",
            "topic_score",
        ]
    } else if has("in_topic_quality") {
        &[
            "topic_label",
            "term",
            "rank",
            "weight",
            "topic_id",
            "in_topic_quality",
        ]
    } else if has("source_unit_id") {
        &[
            "source_unit_id",
            "target_unit_id",
            "similarity",
            "source_title",
            "target_title",
            "source_rank",
            "target_rank",
        ]
    } else if has("neighbor_rank") && has("reverse_rank") {
        &[
            "source",
            "target",
            "similarity",
            "neighbor_rank",
            "reverse_rank",
            "direction",
            "unit",
            "space_id",
        ]
    } else if has("reference_groups") && has("ari") {
        &[
            "trial",
            "ari",
            "seed",
            "objects",
            "requested_k",
            "reference_groups",
            "cluster_count",
            "iterations",
            "converged",
            "algorithm",
            "space_id",
        ]
    } else if has("medoid_id") {
        &[
            "object_id",
            "group_id",
            "group_size",
            "medoid_id",
            "distance_to_medoid",
            "distance_to_centroid",
            "unit",
            "exclusion",
            "space_id",
        ]
    } else if has("source_mass") {
        &[
            "source",
            "target",
            "similarity",
            "distance",
            "topic_overlap",
            "weighted_distance_contribution",
            "source_documents",
            "target_documents",
        ]
    } else if has("drift") {
        &[
            "source_year",
            "target_year",
            "drift",
            "topic_id",
            "year_gap",
            "source_documents",
            "target_documents",
        ]
    } else if has("source_doc_id") && has("target_doc_id") && has("similarity") {
        &[
            "source_doc_id",
            "target_doc_id",
            "similarity",
            "source_title",
            "target_title",
            "year_gap",
            "source_rank",
            "target_rank",
            "rank",
        ]
    } else if has("evaluation_space") && has("silhouette_score") {
        &[
            "row_type",
            "silhouette_score",
            "davies_bouldin_score",
            "stability_ari",
            "sample_count",
            "evaluation_note",
            "cluster_size",
            "weakest_doc_id",
            "weakest_silhouette",
            "requested_k",
            "cluster_count",
            "cluster_id",
            "sampled_clusters",
            "evaluation_space",
            "evaluation_distance",
            "document_weight",
            "evaluation_dimensions",
            "nearest_cluster_id",
            "cluster_share",
            "within_cluster_spread",
            "db_component",
            "stability_runs",
            "stability_min_ari",
        ]
    } else if has("bridge_similarity") {
        &[
            "doc_id",
            "source_doc_a",
            "source_doc_b",
            "bridge_similarity",
            "source_distance",
            "topic_a",
            "topic_b",
        ]
    } else if has("novelty") {
        &[
            "doc_id",
            "year",
            "novelty",
            "matched_doc_id",
            "matched_year",
            "prior_count",
            "horizon_capped",
            "status",
            "title",
        ]
    } else if has("change_pp") {
        &[
            "topic_id",
            "year",
            "change_pp",
            "share",
            "prior_share",
            "new_topic",
            "documents",
            "prior_documents",
        ]
    } else if has("gap_pp") {
        &[
            "topic_id",
            "papers",
            "patents",
            "gap_pp",
            "paper_share",
            "patent_share",
            "expected_patents",
        ]
    } else if has("semantic_rank") {
        &[
            "rank",
            "unit_id",
            "rerank_logit",
            "score",
            "title",
            "first_rank",
            "semantic_rank",
            "similarity",
            "lexical_rank",
            "lexical_score",
            "doc_id",
            "snippet",
            "query",
            "score_label",
            "fallback_reason",
            "semantic_contribution",
            "lexical_contribution",
        ]
    } else if has("dimensions") && has("unit_id") {
        &[
            "unit_id",
            "snippet",
            "dimensions",
            "model",
            "token_estimate",
            "windows",
            "title",
        ]
    } else if has("method") && has("x") && has("y") {
        &[
            "unit_id",
            "doc_id",
            "title",
            "cluster_id",
            "topic_id",
            "x",
            "y",
            "method",
        ]
    } else if has("representative") && has("size") {
        &[
            "unit_id",
            "doc_id",
            "topic_id",
            "cluster_id",
            "label",
            "similarity",
            "representative",
            "size",
            "title",
        ]
    } else if has("term") && has("mmr_score") && has("max_similarity") {
        &[
            "term",
            "score",
            "mmr_score",
            "rank",
            "doc_id",
            "max_similarity",
            "tf",
            "unit_id",
            "title",
        ]
    } else if has("term")
        && has("rank")
        && has("tf")
        && has("score")
        && ((has("topic_id") && has("label")) || (has("doc_id") && has("title")))
    {
        &[
            "term", "score", "topic_id", "unit_id", "doc_id", "rank", "tf", "label", "title",
        ]
    } else if has("entity_type") {
        &[
            "entity",
            "entity_type",
            "score",
            "doc_id",
            "title",
            "start_byte",
            "end_byte",
        ]
    } else if has("sentiment") {
        &[
            "doc_id",
            "sentiment",
            "model_score",
            "score_margin",
            "model_label",
            "input_note",
            "positive_score",
            "negative_score",
            "title",
        ]
    } else if has("label_scores") {
        &[
            "doc_id",
            "label",
            "model_score",
            "score_margin",
            "model_label",
            "input_note",
            "score",
            "title",
            "label_scores",
        ]
    } else if has("entailment") {
        &[
            "doc_id",
            "stance",
            "model_score",
            "score_margin",
            "model_label",
            "claim",
            "input_note",
            "entailment",
            "neutral",
            "contradiction",
            "title",
        ]
    } else {
        &[]
    }
}
fn prioritize(mut keys: Vec<String>) -> Vec<String> {
    // Keep the explanation adjacent to the term even at the three-column
    // compact width. The original schema remains untouched for old reports.
    let order: &[&str] = if keys.iter().any(|k| k == "comparison_reason") {
        if keys.iter().any(|k| k == "llr") {
            &[
                "term",
                "comparison_reason",
                "llr",
                "difference_per_10000",
                "adjusted_p_value",
                "comparison_per_10000",
                "baseline_per_10000",
                "relative_ratio",
                "smoothed_ratio",
                "comparison_group",
                "baseline_group",
                "comparison_term_count",
                "baseline_term_count",
                "comparison_total_terms",
                "baseline_total_terms",
                "comparison_document_count",
                "baseline_document_count",
                "comparison_total_documents",
                "baseline_total_documents",
                "test_note",
                "p_value",
                "p_adjustment",
            ]
        } else {
            &[
                "term",
                "group_value",
                "comparison_reason",
                "difference_per_10000",
                "comparison_per_10000",
                "baseline_per_10000",
                "ratio_vs_baseline",
                "smoothed_ratio",
                "baseline_group",
                "term_count",
                "baseline_term_count",
                "total_terms",
                "baseline_total_terms",
                "document_count",
                "baseline_document_count",
                "group_total_documents",
                "baseline_total_documents",
            ]
        }
    } else if keys.iter().any(|k| k == "annualized_ratio") {
        &[
            "term",
            "growth_rate",
            "annualized_ratio",
            "recent_tf",
            "baseline_tf",
            "novelty_score",
            "disruption_score",
            "maturity_score",
            "total_tf",
            "total_df",
            "first_year",
            "last_year",
        ]
    } else {
        &[]
    };
    if !order.is_empty() {
        keys.sort_by_key(|field| order.iter().position(|k| k == field).unwrap_or(usize::MAX));
        return keys;
    }
    let custom = semantic_priority(&keys);
    if !custom.is_empty() {
        keys.sort_by_key(|k| custom.iter().position(|s| s == k).unwrap_or(usize::MAX));
        return keys;
    }
    let priority = [
        "term",
        "keyword",
        "term_a",
        "term_b",
        "group_value",
        "comparison_group",
        "baseline_group",
        "llr",
        "relative_ratio",
        "term_count",
        "normalized_frequency",
        "baseline_normalized_frequency",
        "split_name",
        "time_bucket",
        "silhouette_score",
        "davies_bouldin_score",
        "metric",
        "observed_value",
        "threshold",
        "passed",
        "title_a",
        "title_b",
        "similarity",
        "title",
        "institution",
        "source_term",
        "target_term",
        "topic_label",
        "document_count",
        "topic_score",
        "average_topic_score",
        "weight",
        "cluster_id",
        "year",
        "tf",
        "df",
        "contribution",
        "cooccurrence_count",
        "count_unit",
        "document_support",
        "counting",
        "scope",
        "score",
        "rule_type",
        "action",
        "rank",
        "selected",
        "term_count_in_doc",
        "tf_in_year",
        "df_in_year",
        "ratio",
        "first_year",
        "last_year",
        "doc_id",
        "word_length",
    ];
    keys.sort_by_key(|k| priority.iter().position(|a| a == k).unwrap_or(100));

    keys
}

/// This is also the fallback for the row inspector and copy command.
pub(super) fn semantic_name(s: &str) -> &str {
    match s {
        "unit_id" => "单元编号",
        "unit" => "粒度",
        "unit_index" => "单元序号",
        "snippet" => "片段",
        "model" => "模型",
        "vector" => "向量",
        "dimensions" => "维数",
        "windows" => "窗口数",
        "token_estimate" => "估计词元数",
        "match_start_byte" => "重排片段起点（字节）",
        "match_end_byte" => "重排片段终点（字节）",
        "start_byte" => "起始字节",
        "end_byte" => "结束字节",
        "method" => "方法",
        "x" => "坐标 X",
        "y" => "坐标 Y",
        "representative" => "代表样本",
        "size" => "组内数量",
        "source_title" => "来源标题",
        "target_title" => "目标标题",
        "source_doc_id" => "来源文档",
        "target_doc_id" => "目标文档",
        "source_unit_id" => "来源单元",
        "target_unit_id" => "目标单元",
        "document_order" => "语料内次序",
        "vector_order" => "向量单元次序",
        "first_object" => "初始对象",
        "medoid_id" => "代表对象编号",
        "distance_to_medoid" => "距代表对象",
        "distance_basis" => "距离基准",
        "reference_groups" => "原分组数",
        "trial" => "重启序号",
        "ari" => "调整兰德指数",
        "neighbor_rank" => "正向近邻名次",
        "reverse_rank" => "反向近邻名次",
        "source_rank" => "来源端名次",
        "target_rank" => "目标端名次",
        "query" => "检索内容",
        "lexical_rank" => "BM25 名次",
        "semantic_rank" => "语义名次",
        "lexical_score" => "BM25 得分",
        "search_method" => "实际检索方法",
        "score_label" => "初排分含义",
        "fallback_reason" => "回退说明",
        "hybrid_requested" => "请求混合检索",
        "lexical_matches" => "BM25 命中数",
        "bm25_k1" => "BM25 k1",
        "bm25_b" => "BM25 b",
        "rrf_constant" => "融合常数",
        "semantic_weight" => "语义权重",
        "lexical_weight" => "词项权重",
        "semantic_contribution" => "语义贡献",
        "lexical_contribution" => "词项贡献",
        "first_rank" => "原排名",
        "rerank_logit" => "重排原分",
        "sentiment" => "情感",
        "positive_score" => "正向得分",
        "negative_score" => "负向得分",
        "claim" => "命题",
        "stance" => "立场",
        "entailment" => "支持得分",
        "neutral" => "未表明得分",
        "contradiction" => "反对得分",
        "entity" => "实体",
        "entity_type" => "实体类别",
        "label_scores" => "各标签得分",
        "model_score" => "最高分",
        "score_margin" => "前两名分差",
        "model_label" => "模型首选",
        "withheld_reason" => "待确认依据",
        "min_confidence" => "最低置信度",
        "min_margin" => "最低分差",
        "window_evidence" => "分窗记录",
        "input_note" => "实际输入",
        "input_source" => "输入来源",
        "classification_unit" => "分窗方式",
        "input_chars" => "输入字数",
        "input_digest" => "输入指纹",
        "prior_count" => "前序篇数",
        "earliest_year" => "最早年份",
        "matched_doc_id" => "最相似文档",
        "matched_year" => "匹配年份",
        "novelty" => "新颖度",
        "horizon_capped" => "前序集截断",
        "source_year" => "来源年份",
        "target_year" => "目标年份",
        "source_topic_id" => "来源组",
        "target_topic_id" => "目标组",
        "year_gap" => "相隔年数",
        "source_doc_a" => "早期专利 A",
        "source_doc_b" => "早期专利 B",
        "source_year_a" => "来源年份 A",
        "source_year_b" => "来源年份 B",
        "topic_a" => "方向 A",
        "topic_b" => "方向 B",
        "similarity_a" => "相似度 A",
        "similarity_b" => "相似度 B",
        "bridge_similarity" => "较低相似度",
        "source_distance" => "来源间距离",
        "source_documents" => "来源篇数",
        "target_documents" => "目标篇数",
        "source_mass" => "来源权重",
        "target_mass" => "目标权重",
        "distance" => "余弦距离",
        "weighted_distance_contribution" => "加权距离贡献",
        "topic_overlap" => "方向重叠率",
        "documents" => "当年篇数",
        "total_documents" => "当年总数",
        "prior_documents" => "前期篇数",
        "prior_total" => "前期总数",
        "share" => "当年占比",
        "prior_share" => "前期占比",
        "baseline_from" => "基准起始年",
        "baseline_to" => "基准结束年",
        "new_topic" => "首次出现",
        "change_pp" => "增量（百分点）",
        "paper_share" => "论文占比",
        "patent_share" => "专利占比",
        "expected_patents" => "参照专利数",
        "paper_doc_id" => "代表论文",
        "patent_doc_id" => "代表专利",
        "papers" => "论文数",
        "patents" => "专利数",
        "total_papers" => "论文总数",
        "total_patents" => "专利总数",
        "gap_pp" => "差额（百分点）",
        "drift" => "语义漂移",
        _ => s,
    }
}

fn capacity(width: f32) -> usize {
    ((width - 98.) / 117.).clamp(3., 9.) as usize
}

pub(crate) fn frequency_note(row: &Value, key: &str) -> Option<Item> {
    if !matches!(key, "ratio" | "coverage_ratio") {
        return None;
    }
    let (tf, df, rate) = (row["tf"].as_u64()?, row["df"].as_u64()?, row[key].as_f64()?);
    let (name, n, d, unit) = if key == "ratio" {
        (
            "保留词次占比",
            tf,
            textflow_core::model::retained_tokens(tf, rate, row["retained_tokens"].as_u64()),
            "次",
        )
    } else {
        (
            "文档覆盖率",
            df,
            row["documents_in_scope"]
                .as_u64()
                .filter(|&total| total > 0 && df <= total),
            "篇",
        )
    };
    let fraction = d.map_or_else(|| "分母未知".to_owned(), |d| format!("{n}/{d} {unit}"));
    Some(Item::note(
        name,
        format!(
            "{fraction} · {:.2}%\n原值 {}",
            rate * 100.,
            string(&row[key])
        ),
    ))
}

fn heading<'a>(keys: &[String], key: &'a str) -> &'a str {
    if key == "row_type" && keys.iter().any(|k| k == "evaluation_space") {
        return "方案 / 分组";
    }
    if matches!(key, "ratio_vs_baseline" | "relative_ratio")
        && keys.iter().any(|k| k == "ratio_status")
    {
        return "原始比值";
    }
    if keys.iter().any(|k| k == "semantic_rank") {
        match key {
            "score" => return "初排分",
            "similarity" => return "原始余弦",
            _ => {}
        }
    }
    if key == "ratio" && keys.iter().any(|k| k == "tf") && keys.iter().any(|k| k == "df") {
        return "保留词次占比";
    }
    if keys.iter().any(|k| k == "mmr_score") && keys.iter().any(|k| k == "max_similarity") {
        match key {
            "term" => return "关键词",
            "score" => return "相关性",
            _ => {}
        }
    }
    column_name(key)
}

fn search_headings(columns: &mut grid::Columns, score: textflow_core::retrieval::Score) {
    for (key, name, weight) in columns {
        if key == "score" {
            *name = retrieval::label(score).into();
            *weight = 1.4;
        }
    }
}

fn visible(keys: &[String], width: f32, selected: &[String]) -> grid::Columns {
    keys.iter()
        .filter(|k| selected.is_empty() || selected.contains(k))
        .take(capacity(width))
        .cloned()
        .map(|key| {
            let weight = match key.as_str() {
                "comparison_reason" | "test_note" | "evaluation_note" | "title" | "title_a"
                | "title_b" | "institution" | "keyword" | "topic_label" | "output_summary"
                | "message" | "doc_id" | "snippet" | "claim" => 2.25,
                "source_title" | "target_title" | "unit_id" | "source_unit_id"
                | "target_unit_id" | "source_doc_id" | "target_doc_id" | "matched_doc_id"
                | "entity" => 1.75,
                "term" | "term_a" | "term_b" | "source_term" | "target_term" | "rule_source" => 1.7,
                "ratio" | "retained_tokens" | "documents_in_scope" => 1.25,
                "row_type" if keys.iter().any(|k| k == "evaluation_space") => 1.5,
                "tf" | "rank" | "selected" | "year" | "cluster_id" | "topic_id" | "unit_index"
                | "first_rank" | "x" | "y" => 0.78,
                _ => 1.06,
            };
            let name = heading(keys, &key).to_owned();
            (key, name, weight)
        })
        .collect()
}

impl Studio {
    fn result_fields(&self) -> Cow<'_, [String]> {
        match &self.analysis.full {
            Some(table) => Cow::Borrowed(table.available()),
            None => Cow::Owned(field_names(self.data())),
        }
    }
    fn figure_fields(&self) -> &'static [(&'static str, &'static str)] {
        if self.record_count() == 0 {
            return &[];
        }
        match result_base(&self.analysis.key) {
            "class_scores" => &[
                ("doc_id", "对象编号"),
                ("model_label", "最高分类别"),
                ("model_score", "最高分"),
                ("score_margin", "分差"),
                ("original_decision", "原判定"),
                ("task", "任务"),
            ],
            "class_decisions" | "reviewed_decisions" => &[
                ("doc_id", "对象编号"),
                ("decision", "当前判定"),
                ("machine_decision", "阈值判定"),
                ("human_label", "人工核定"),
                ("model_label", "最高分类别"),
                ("model_score", "最高分"),
                ("score_margin", "分差"),
                ("original_decision", "原判定"),
                ("review_reason", "核定理由"),
            ],
            "classification_cells" => &[
                ("actual", "真实标签"),
                ("predicted", "预测判定"),
                ("count", "对象数"),
                ("row_share", "行内占比"),
                ("support", "实际数"),
                ("precision", "精确率"),
                ("recall", "召回率"),
                ("f1", "F1"),
            ],
            "classification_curve" => &[
                ("threshold", "正类阈值"),
                ("recall", "召回率"),
                ("precision", "精确率"),
                ("fpr", "假阳性率"),
                ("tp", "真阳性"),
                ("fp", "假阳性"),
                ("tn", "真阴性"),
                ("fn", "假阴性"),
                ("added", "本步新增"),
            ],
            _ => textflow_core::figure::scene::table_fields(
                &self.analysis.key,
                self.cell(0, "view_spec"),
            ),
        }
    }
    fn active_measures(&self, keys: &[String]) -> metrics::Measures {
        let key = &self.analysis.key;
        self.ws
            .current_project
            .as_ref()
            .filter(|_| self.analysis.quick.is_none())
            .and_then(|p| p.latest())
            .and_then(|r| {
                rows(&r["artifacts"])
                    .iter()
                    .find(|a| a["result_key"] == *key && a["kind"] == "table")
            })
            .map(metrics::archived)
            .unwrap_or_else(|| metrics::known(key, keys))
    }
    pub(crate) fn result_columns(&self) -> grid::Columns {
        if self.analysis.comparison.is_some() {
            return self.count_columns();
        }
        let fields = self.figure_fields();
        let keys = self.result_fields();
        let defaults;
        let order = if self.analysis.columns.is_empty() && !fields.is_empty() {
            defaults = fields
                .iter()
                .filter(|(k, _)| keys.iter().any(|name| name == k))
                .map(|(k, _)| (*k).to_owned())
                .collect::<Vec<_>>();
            &defaults
        } else {
            keys.as_ref()
        };
        let mut columns = visible(order, self.panel_width, &self.analysis.columns);
        if aliasable(&self.analysis.key) {
            let measures = self.active_measures(&keys);
            for (key, name, _) in &mut columns {
                *name = variable_title(key, &measures).to_owned();
            }
            return columns;
        }
        for (key, name, _) in &mut columns {
            if let Some((_, label)) = fields.iter().find(|(k, _)| k == key) {
                *name = (*label).to_owned();
            }
        }
        if textflow_core::retrieval::is_search(&self.analysis.key) {
            search_headings(&mut columns, self.retrieval_score());
        }
        columns
    }
    pub fn copy_result(&mut self, exact: bool, cx: &mut Context<Self>) {
        if self.page != Page::Results {
            return;
        }
        let Some(record) = self.selected() else {
            return;
        };
        let value = if exact {
            record.to_string()
        } else {
            let columns = self.result_columns();
            table::clipboard_row(
                &record,
                columns
                    .iter()
                    .map(|(k, label, _)| (k.as_str(), label.as_str())),
            )
        };
        self.copy(value, cx)
    }
    pub(crate) fn choose_columns(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.grid.job.is_some() {
            self.notice.attention("正在整理字段，请稍候");
            cx.notify();
            return;
        }
        let keys = self.result_fields().into_owned();
        if keys.is_empty() {
            self.notice.attention("当前结果没有可显示的字段");
            cx.notify();
            return;
        }
        let chosen = self.result_columns();
        let measures = self.active_measures(&keys);
        let variable = aliasable(&self.analysis.key);
        let plotted = self.figure_fields();
        let search = textflow_core::retrieval::is_search(&self.analysis.key);
        let cap = capacity(self.panel_width);
        let fields = keys
            .iter()
            .map(|k| {
                let item = Item::flag(
                    k,
                    if variable {
                        variable_title(k, &measures)
                    } else if k == "score" && search {
                        retrieval::label(self.retrieval_score())
                    } else {
                        plotted
                            .iter()
                            .find(|(key, _)| key == k)
                            .map_or_else(|| heading(&keys, k), |(_, label)| *label)
                    },
                    chosen.iter().any(|(key, _, _)| key == k),
                );
                if let Some(metric) = measures.get(k) {
                    item.hint(format!("{k} · {}", metric.explanation()))
                } else {
                    item
                }
            })
            .collect();
        self.show(
            Form::new("显示列", fields)
                .detail(format!(
                    "当前窗口最多显示 {cap} 列。全部关闭可恢复默认列，双击行可查看完整记录。"
                ))
                .commit("应用", move |s, v, _, _| {
                    let selected = keys
                        .iter()
                        .filter(|k| v[*k] == true)
                        .cloned()
                        .collect::<Vec<_>>();
                    anyhow::ensure!(selected.len() <= cap, "最多可选择 {cap} 列");
                    s.analysis.columns = selected;
                    Ok(())
                }),
            w,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Complete, visible};
    use serde_json::{Value, json};

    #[test]
    fn compact_evaluations_keep_the_partition_and_both_separation_metrics() {
        let keys = super::field_names(&[json!({"row_type":"overall","evaluation_space":"tfidf",
            "silhouette_score":0.4,"davies_bouldin_score":1.9,"requested_k":7,
            "cluster_count":4,"cluster_id":null,"sample_count":8,"stability_ari":0.92})]);
        let columns = visible(&keys, 480., &[]);
        assert_eq!(
            columns.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
            ["row_type", "silhouette_score", "davies_bouldin_score"]
        );
        assert_eq!(columns[0].1, "方案 / 分组");
    }

    #[test]
    fn narrow_comparisons_keep_missing_values_explained_and_growth_measures_distinct() {
        for (row, expected) in [
            (
                json!({"term":"a","comparison_reason":"仅比较组出现","llr":1.23,"relative_ratio":null,"baseline_group":"A","comparison_group":"B"}),
                ["term", "comparison_reason", "llr"],
            ),
            (
                json!({"term":"a","comparison_reason":"无基准数据","group_value":"B","ratio_vs_baseline":null,"term_count":3}),
                ["term", "group_value", "comparison_reason"],
            ),
            (
                json!({"term":"a","growth_rate":1.5,"annualized_ratio":2.5,"total_tf":7}),
                ["term", "growth_rate", "annualized_ratio"],
            ),
        ] {
            let keys = super::field_names(&[row]);
            let columns = visible(&keys, 512., &[]);
            assert_eq!(
                columns.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn narrow_stance_tables_show_the_predicted_score_even_for_opposition() {
        let keys = super::field_names(&[json!({"doc_id":"N","stance":"反对","claim":"取消收费",
            "entailment":0.365,"contradiction":0.610,"model_score":0.610,"score_margin":0.245})]);
        let cols = visible(&keys, 460., &[]);
        assert_eq!(
            cols.iter().map(|col| col.0.as_str()).collect::<Vec<_>>(),
            ["doc_id", "stance", "model_score"]
        );
    }

    #[test]
    fn narrow_search_labels_the_initial_score_and_history_keeps_the_method() {
        let records = json!([{"rank":1,"unit_id":"D1","doc_id":"D1","semantic_rank":4,
            "search_method":"bm25_rrf","score":0.02,"similarity":0.61,"lexical_rank":1}]);
        let table = Complete::from(records);
        table.index();
        let columns = table.default_columns(475.);
        assert_eq!(columns[2].1, "排名融合分");
        assert_eq!(columns[1].0, "unit_id");
        assert_eq!(super::heading(table.available(), "similarity"), "原始余弦");
    }

    #[test]
    fn narrow_keywords_keep_the_document_and_scope_visible() {
        let keys = super::field_names(&[
            json!({"keyword":"雨水花园","scope":"doc","doc_id":"R01","score":0.23,"rank":7}),
            json!({"keyword":"雨水花园","scope":"corpus","score":0.41,"rank":2}),
        ]);
        let columns = visible(&keys, 512., &[]);
        assert_eq!(
            columns.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
            ["keyword", "doc_id", "scope"]
        );
        assert_eq!(columns[1].1, "文档编号");
        assert_eq!(visible(&keys, 637., &[])[3].0, "rank");
    }

    #[test]
    fn compact_semantic_columns_show_evidence_before_raw_vectors() {
        let rows =
            [json!({"vector":"[]","doc_id":"P","unit_id":"P#2","dimensions":512,"snippet":"段落"})];
        let keys = super::field_names(&rows);
        assert_eq!(&keys[..3], &["unit_id", "snippet", "dimensions"]);
        let rows = [
            json!({"source_title":"甲","target_title":"乙","similarity":0.75,"source_unit_id":"d#1","target_unit_id":"d#2"}),
        ];
        let keys = super::field_names(&rows);
        let columns = super::visible(&keys, 482., &[]);
        assert_eq!(columns[0].0, "source_unit_id");
        assert_eq!(columns[1].0, "target_unit_id");
        assert_eq!(columns[2].0, "similarity");
        assert_eq!(super::semantic_name("bridge_similarity"), "较低相似度");
        assert_eq!(super::semantic_name("plugin_field"), "plugin_field");
    }
    #[test]
    fn compact_mmr_columns_keep_both_scores_and_honor_a_manual_subset() {
        let rows = [
            json!({"term":"城市交通","score":0.8,"mmr_score":0.3,"max_similarity":0.4,
            "rank":2,"tf":4,"doc_id":"A","unit_id":"A#1","title":"项目"}),
        ];
        let keys = super::field_names(&rows);
        let columns = visible(&keys, 482., &[]);
        assert_eq!(columns[0].0, "term");
        assert_eq!(columns[1].1, "相关性");
        assert_eq!(columns[2].0, "mmr_score");
        assert_eq!(
            visible(&keys, 482., &["max_similarity".into()])[0].1,
            "最大相似度"
        );
    }

    #[test]
    fn frequency_shares_have_distinct_headings_and_keep_exact_values() {
        let row = json!({"term":"轨道交通","tf":17,"df":13,"ratio":17./282.,"documents_in_scope":18,
            "coverage_ratio":13./18.,"retained_tokens":282});
        let keys = super::field_names(std::slice::from_ref(&row));
        let columns = visible(&keys, 980., &[]);
        assert_eq!(columns[3].1, "保留词次占比");
        assert_eq!(columns[4].1, "文档覆盖率");
        let share = super::frequency_note(&row, "ratio").unwrap();
        assert!(share.value.contains("17/282 次 · 6.03%"));
        assert!(share.value.contains(&row["ratio"].to_string()));
        assert!(
            super::frequency_note(&row, "coverage_ratio")
                .unwrap()
                .value
                .contains("13/18 篇")
        );
        assert!(super::frequency_note(&json!({"ratio":0.5}), "ratio").is_none());
    }
    #[test]
    fn late_columns_survive_background_indexing_and_subset() {
        let mut rows = vec![json!({"term":"a","tf":1,"doc_id":"d","rank":1,"extra":true}); 5120];
        rows.push(json!({"term":"b","备注":"late"}));
        let table = Complete::from(Value::Array(rows));
        let worker = table.clone();
        std::thread::spawn(move || worker.index()).join().unwrap();
        assert_eq!(table.available().len(), 6);
        assert_eq!(visible(table.available(), 610., &[]).len(), 4);
        assert_eq!(
            visible(table.available(), 610., &["备注".into()])[0].0,
            "备注"
        );
    }
}
