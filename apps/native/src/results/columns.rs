//! Discover dynamic columns once per loaded table. A later batch of rows
//! can contain fields absent from the preview or selected rows.
use super::*;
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
        visible(self.available(), width, &[])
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
        &["keyword", "doc_id", "scope", "rank", "score"]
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
            "doc_id",
            "rerank_logit",
            "score",
            "title",
            "snippet",
            "similarity",
            "first_rank",
            "lexical_rank",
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
            "positive_score",
            "negative_score",
            "title",
        ]
    } else if has("label_scores") {
        &["doc_id", "label", "score", "title", "label_scores"]
    } else if has("entailment") {
        &[
            "doc_id",
            "stance",
            "claim",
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
        "cooccurrence_count",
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
        "source_rank" => "来源端名次",
        "target_rank" => "目标端名次",
        "query" => "检索内容",
        "lexical_rank" => "词项名次",
        "semantic_rank" => "语义名次",
        "lexical_score" => "BM25 得分",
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

fn heading<'a>(keys: &[String], key: &'a str) -> &'a str {
    if keys.iter().any(|k| k == "mmr_score") && keys.iter().any(|k| k == "max_similarity") {
        match key {
            "term" => return "关键词",
            "score" => return "相关性",
            _ => {}
        }
    }
    column_name(key)
}

fn visible(keys: &[String], width: f32, selected: &[String]) -> grid::Columns {
    keys.iter()
        .filter(|k| selected.is_empty() || selected.contains(k))
        .take(capacity(width))
        .cloned()
        .map(|key| {
            let weight = match key.as_str() {
                "title" | "title_a" | "title_b" | "institution" | "keyword" | "topic_label"
                | "output_summary" | "message" | "doc_id" | "snippet" | "claim" => 2.25,
                "source_title" | "target_title" | "unit_id" | "source_unit_id"
                | "target_unit_id" | "source_doc_id" | "target_doc_id" | "matched_doc_id"
                | "entity" => 1.75,
                "term" | "term_a" | "term_b" | "source_term" | "target_term" | "rule_source" => 1.7,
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
    pub(crate) fn result_columns(&self) -> grid::Columns {
        if self.analysis.comparison.is_some() {
            return self.count_columns();
        }
        visible(
            &self.result_fields(),
            self.panel_width,
            &self.analysis.columns,
        )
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
        let chosen = visible(&keys, self.panel_width, &self.analysis.columns);
        let cap = capacity(self.panel_width);
        let fields = keys
            .iter()
            .map(|k| {
                Item::flag(
                    k,
                    heading(&keys, k),
                    chosen.iter().any(|(key, _, _)| key == k),
                )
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
