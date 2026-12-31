//! Portable, ordered, bounded table operations. Row references address the
//! *immediate* input slot and physical row, never a label or a display index.
use crate::{Condition, RunControl};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};

mod aggregate;
mod combine;
pub(crate) use combine::join_keys;
pub use combine::{JoinForecast, forecast_join};
mod derive;
mod meaning;
mod standardize;
pub use meaning::Schema;
pub use standardize::scale_contributors;
pub mod object;
#[cfg(test)]
mod tests;

pub const MAX_ROWS: usize = 100_000;
pub const MAX_COLUMNS: usize = 256;
pub const MAX_CELLS: usize = 4_000_000;
pub const MAX_BYTES: usize = 96 << 20;

pub const STEPS: &[(&str, &str, &str)] = &[
    ("select_columns", "选择与改名", "selected_rows"),
    ("convert_column", "转换列类型", "converted_rows"),
    ("fill_missing", "处理缺失值", "filled_rows"),
    ("filter_rows", "筛选数据行", "filtered_rows"),
    ("sort_rows", "排序与截取", "sorted_rows"),
    ("unique_rows", "按键去重", "unique_rows"),
    ("derive_column", "计算新列", "derived_rows"),
    ("standardize_values", "组内标准化", "standardized_rows"),
    ("aggregate_rows", "分组汇总", "grouped_rows"),
    ("append_rows", "纵向追加", "appended_rows"),
    ("pivot_rows", "长表转宽表", "pivoted_rows"),
    ("unpivot_rows", "宽表转长表", "unpivoted_rows"),
    ("select_keys", "按键回选", "matched_rows"),
    ("term_set", "提取词集合", "term_set_rows"),
];

pub fn output(kind: &str) -> Option<&'static str> {
    STEPS
        .iter()
        .find(|v| v.0 == kind)
        .map(|v| v.2)
        .or_else(|| object::operation(kind).map(|op| op.out))
}

pub fn binary(kind: &str) -> bool {
    matches!(kind, "append_rows" | "select_keys" | "join_results")
        || object::operation(kind).is_some_and(|op| op.second.is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin(pub u8, pub usize);

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Frame {
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
    /// No identity is inferred for generated, imported or opaque plugin rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<Vec<Origin>>,
    #[serde(default)]
    pub audit: Value,
    #[serde(skip)]
    retained_bytes: usize,
    #[serde(skip)]
    matrix: Option<Box<object::matrix::Data>>,
}

impl Frame {
    /// Process-local metadata (cancellation, memory budgets) never travels
    /// with a checkpoint. The host authenticates the input key and bytes.
    pub fn write_checkpoint(&self, sink: impl std::io::Write) -> Result<()> {
        serde_json::to_writer(sink, &(self, &self.matrix))?;
        Ok(())
    }

    pub fn read_checkpoint(bytes: &[u8], lengths: &[usize], control: &RunControl) -> Result<Self> {
        let (mut out, matrix): (Self, Option<Box<object::matrix::Data>>) =
            serde_json::from_slice(bytes)?;
        out.check()?;
        for (i, refs) in out.origins.iter().enumerate() {
            check_step(control, i)?;
            ensure!(
                refs.iter()
                    .all(|&Origin(slot, row)| lengths.get(slot as usize).is_some_and(|&n| row < n)),
                "检查点行号已失效"
            );
        }
        if let Some(mut data) = matrix {
            data.restore(&out.rows, &out.audit, control)?;
            out.matrix = Some(data);
        }
        out.retained_bytes = bytes.len();
        Ok(out)
    }

    pub fn new(columns: Vec<String>, rows: Vec<Value>) -> Result<Self> {
        let mut columns = columns;
        let mut seen: BTreeSet<_> = columns.iter().cloned().collect();
        ensure!(seen.len() == columns.len(), "输入列名重复");
        for r in &rows {
            for name in r.as_object().context("每条记录应有列名")?.keys() {
                if !seen.contains(name) {
                    ensure!(
                        seen.len() < MAX_COLUMNS,
                        "表格超过 {MAX_COLUMNS} 列，请先选列"
                    );
                    seen.insert(name.clone());
                    columns.push(name.clone());
                }
            }
        }
        let out = Self {
            columns,
            rows,
            audit: json!({}),
            ..Self::default()
        };
        out.check()?;
        Ok(out)
    }
    pub fn from_rows(rows: Vec<Value>) -> Result<Self> {
        Self::new(vec![], rows)
    }
    pub fn check(&self) -> Result<()> {
        capacity(self.rows.len(), self.columns.len())?;
        ensure!(
            self.columns
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 1024)
                && self.columns.iter().collect::<HashSet<_>>().len() == self.columns.len(),
            "列名为空、过长或重复"
        );
        ensure!(
            self.origins.is_empty() || self.origins.len() == self.rows.len(),
            "来源记录数不符"
        );
        let mut budget = 0;
        for row in &self.rows {
            budget += serde_json::to_vec(row)?.len();
            ensure!(budget <= MAX_BYTES, "单表内容超过 96 MiB，请先选列或筛选行");
        }
        Ok(())
    }
    pub fn require(&self, name: &str) -> Result<()> {
        ensure!(!name.trim().is_empty(), "请选择字段");
        ensure!(
            self.columns.iter().any(|c| c == name),
            "上游表没有列「{name}」，请重新选择字段"
        );
        Ok(())
    }
    pub fn project(
        &self,
        indices: impl IntoIterator<Item = usize>,
        control: &RunControl,
    ) -> Result<Self> {
        let mut out = empty(self.columns.clone());
        for i in indices {
            check_step(control, out.rows.len())?;
            let row = self.rows.get(i).context("选集含失效的行号")?;
            out.push(row.clone(), vec![Origin(0, i)])?;
        }
        Ok(out)
    }
    pub fn push(&mut self, row: Value, origins: Vec<Origin>) -> Result<()> {
        capacity(self.rows.len() + 1, self.columns.len())?;
        self.retained_bytes += serde_json::to_vec(&row)?.len();
        ensure!(
            self.retained_bytes <= MAX_BYTES,
            "展开后数据超过 96 MiB，请先筛选或汇总"
        );
        self.rows.push(row);
        self.origins.push(origins);
        Ok(())
    }
}

fn empty(columns: Vec<String>) -> Frame {
    Frame {
        columns,
        audit: json!({}),
        ..Default::default()
    }
}
pub fn capacity(rows: usize, columns: usize) -> Result<()> {
    ensure!(
        rows <= MAX_ROWS && columns <= MAX_COLUMNS && rows.saturating_mul(columns) <= MAX_CELLS,
        "预计 {rows} 行 × {columns} 列，超过 10 万行、256 列或 400 万单元格，请先选列、筛选或汇总"
    );
    Ok(())
}
fn check_step(control: &RunControl, i: usize) -> Result<()> {
    if i.is_multiple_of(256) {
        control.check()?;
    }
    Ok(())
}
fn text<'a>(cfg: &'a Value, name: &str) -> &'a str {
    cfg[name].as_str().unwrap_or("").trim()
}
fn list(cfg: &Value, key: &str) -> Vec<String> {
    if let Some(a) = cfg[key].as_array() {
        a.iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .collect()
    } else {
        text(cfg, key)
            .split([',', '，', '\n'])
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    }
}
fn names<'a>(input: &Frame, fields: &'a [String]) -> Result<&'a [String]> {
    ensure!(
        fields.iter().collect::<HashSet<_>>().len() == fields.len(),
        "字段不能重复"
    );
    for name in fields {
        input.require(name)?;
    }
    Ok(fields)
}
fn missing(x: &Value) -> bool {
    x.is_null() || x.as_str().is_some_and(|s| s.trim().is_empty())
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse::<f64>().ok())
        .filter(|x| x.is_finite())
}
fn finite(x: f64) -> Result<Value> {
    ensure!(x.is_finite(), "计算结果超出数值范围");
    Ok(json!(x))
}
fn scalar(v: &Value) -> Result<String> {
    ensure!(
        !v.is_array() && !v.is_object(),
        "请使用普通文本、数字或布尔列"
    );
    Ok(v.as_str().map_or_else(|| v.to_string(), str::to_owned))
}
fn cols(row: &Value, names: &[String]) -> Map<String, Value> {
    names.iter().map(|k| (k.clone(), row[k].clone())).collect()
}
fn key<'a>(r: &'a Value, names: &[String]) -> Vec<&'a Value> {
    names.iter().map(|k| &r[k]).collect()
}
fn fresh(columns: &mut Vec<String>, name: &str) -> Result<()> {
    ensure!(!name.is_empty() && name.len() <= 1024, "请填写有效的新列名");
    ensure!(
        !columns.iter().any(|k| k == name),
        "列名「{name}」已存在，需改名"
    );
    columns.push(name.to_owned());
    Ok(())
}

pub fn transform(
    kind: &str,
    cfg: &Value,
    left: &Frame,
    right: Option<&Frame>,
    control: &RunControl,
) -> Result<Frame> {
    control.check()?;
    let rhs = || right.context("请连接右表");
    let mut out = match kind {
        "select_columns" => derive::project(left, cfg, control)?,
        "convert_column" | "fill_missing" | "derive_column" => {
            derive::calculate(kind, left, cfg, control)?
        }
        "standardize_values" => standardize::run(left, cfg, control)?,
        "filter_rows" => filter(left, cfg, control)?,
        "sort_rows" => sort(left, cfg, control)?,
        "unique_rows" | "term_set" => aggregate::unique(left, cfg, kind == "term_set", control)?,
        "aggregate_rows" | "pivot_rows" => {
            aggregate::group(left, cfg, kind == "pivot_rows", control)?
        }
        "unpivot_rows" => aggregate::unpivot(left, cfg, control)?,
        "append_rows" => combine::append(left, rhs()?, cfg, control)?,
        "join_results" => combine::join(left, rhs()?, cfg, control)?,
        "select_keys" => combine::subset(left, rhs()?, cfg, control)?,
        _ => object::operation(kind)
            .with_context(|| format!("未知表格操作 {kind}"))?
            .run(cfg, left, right, control)?,
    };
    out.check()?;
    out.audit["input_count"] = left.rows.len().into();
    if let Some(r) = right {
        out.audit["right_count"] = r.rows.len().into();
    }
    out.audit["output_count"] = out.rows.len().into();
    control.check()?;
    Ok(out)
}

fn filter(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let name = text(cfg, "field");
    input.require(name)?;
    let value = text(cfg, "values_text");
    let op = text(cfg, "operator");
    let null = matches!(op, "missing" | "present");
    ensure!(null || !value.is_empty(), "请输入筛选条件值");
    let c = Condition {
        field: name.to_owned(),
        values_text: value.to_owned(),
        operator: if null {
            crate::Operator::Eq
        } else {
            serde_json::from_value(json!(op)).context("未知筛选方式")?
        },
        ..Default::default()
    };
    if matches!(op, "gt" | "gte" | "lt" | "lte") {
        ensure!(
            value.parse::<f64>().is_ok_and(f64::is_finite),
            "数值筛选需要一个有限数字"
        );
    }
    let test = c.compile()?;
    let mut skipped = 0;
    let mut idx = vec![];
    for (i, r) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let x = &r[name];
        let yes = if missing(x) {
            skipped += 1;
            op == "missing"
        } else {
            op == "present" || (!null && test.matches(x))
        };
        if yes {
            idx.push(i);
        }
    }
    let mut out = input.project(idx, control)?;
    out.audit = json!({"missing_count":skipped,"excluded_count":input.rows.len()-out.rows.len(),"field":name,"operator":op});
    Ok(out)
}

fn sort(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let field = text(cfg, "field");
    input.require(field)?;
    let numeric = match text(cfg, "order_type") {
        "numeric" => true,
        "text" => false,
        _ => bail!("请选择按文本或数值排序"),
    };
    let desc = match text(cfg, "direction") {
        "desc" => true,
        "asc" => false,
        _ => bail!("请选择排序方向"),
    };
    let limit = cfg["limit"]
        .as_u64()
        .filter(|&n| n <= MAX_ROWS as u64)
        .context("截取行数应为 0 至 10 万的整数")? as usize;
    let mut indices: Vec<_> = (0..input.rows.len()).collect();
    let values = input
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            check_step(control, i)?;
            let x = &r[field];
            Ok(if missing(x) {
                None
            } else if numeric {
                Some((
                    number(x).with_context(|| format!("第 {} 行「{field}」不是数值", i + 1))?,
                    String::new(),
                ))
            } else {
                Some((0., scalar(x)?))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    indices.sort_by(|&i, &j| match (&values[i], &values[j]) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Greater,
        (_, None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let ord = a.partial_cmp(b).unwrap_or(Ordering::Equal);
            if desc { ord.reverse() } else { ord }
        }
    });
    if limit > 0 && limit < indices.len() {
        let mut end = limit;
        if cfg["keep_ties"] == true {
            while end < indices.len() && values[indices[end]] == values[indices[end - 1]] {
                end += 1;
            }
        }
        indices.truncate(end);
    }
    let mut out = input.project(indices, control)?;
    out.audit = json!({"field":field,"limit":limit,"missing_count":values.iter().filter(|v|v.is_none()).count(),
        "excluded_count":input.rows.len()-out.rows.len()});
    Ok(out)
}

/// Stable, declared columns of built-in relations. Dynamic extension columns
/// are obtained from the actual run and are never guessed from another branch.
pub fn columns(key: &str) -> &'static [&'static str] {
    match crate::result_base(key) {
        "time_bucket_assignments" => &["doc_id", "title", "year", "time_bucket"],
        "split_assignments" => &["doc_id", "title", "split_name"],
        "frequency_table" => &[
            "term",
            "tf",
            "df",
            "first_year",
            "last_year",
            "ratio",
            "word_length",
            "avg_per_doc",
            "retained_tokens",
            "documents_in_scope",
            "coverage_ratio",
        ],
        "semantic_sentiment" => &[
            "doc_id",
            "title",
            "sentiment",
            "positive_score",
            "negative_score",
            "input_digest",
            "model_id",
            "model_label",
            "model_score",
            "score_margin",
            "withheld_reason",
        ],
        "semantic_zero_shot" => &[
            "doc_id",
            "title",
            "label",
            "score",
            "label_scores",
            "input_digest",
            "model_id",
            "model_label",
            "model_score",
            "score_margin",
            "withheld_reason",
        ],
        "semantic_stance" => &[
            "doc_id",
            "title",
            "claim",
            "stance",
            "entailment",
            "neutral",
            "contradiction",
            "input_digest",
            "model_id",
            "model_label",
            "model_score",
            "score_margin",
            "withheld_reason",
        ],
        "semantic_embedding" => &[
            "doc_id",
            "title",
            "year",
            "unit_id",
            "document_order",
            "vector_order",
            "input_source",
            "input_digest",
            "unit",
            "unit_index",
            "start_byte",
            "end_byte",
            "snippet",
            "model",
            "dimensions",
            "windows",
            "token_estimate",
            "vector",
        ],
        "term_document_table" => &[
            "term",
            "doc_id",
            "title",
            "year",
            "source",
            "term_count_in_doc",
            "document_order",
        ],
        "term_year_table" => &["term", "year", "tf_in_year", "df_in_year", "ratio_in_year"],
        "cooccurrence_table" => &[
            "term_a",
            "term_b",
            "cooccurrence_count",
            "document_support",
            "count_unit",
            "score",
            "score_method",
            "unit_support_a",
            "unit_support_b",
            "total_units",
        ],
        "similarity_table" => &[
            "doc_id_a",
            "doc_id_b",
            "title_a",
            "title_b",
            "year_a",
            "year_b",
            "institution_a",
            "institution_b",
            "similarity",
            "similarity_method",
        ],
        "selected_feature_terms" => &["term", "score", "selected", "source", "rank"],
        "keyword_result" | "document_keyword_rows" | "project_keyword_rows" => &[
            "scope",
            "doc_id",
            "keyword",
            "score",
            "rank",
            "source_fields",
            "document_count",
        ],
        "institution_keyword_cooccurrence" => &[
            "institution",
            "keyword",
            "cooccurrence_count",
            "contribution",
            "counting",
            "year",
            "score",
        ],
        "clustering_result" => &[
            "doc_id",
            "cluster_id",
            "x",
            "y",
            "title",
            "year",
            "source",
            "institution",
            "topic_label",
            "distance_to_centroid",
        ],
        "keyword_cluster_result" => &[
            "term",
            "cluster_id",
            "distance_to_centroid",
            "is_label_term",
            "topic_label",
        ],
        "document_group_summary" => &[
            "cluster_id",
            "topic_label",
            "group_algorithm",
            "document_count",
            "average_cosine",
            "top_terms",
        ],
        "institution_group_summary" => &[
            "topic_id",
            "topic_label",
            "basis",
            "group_algorithm",
            "document_count",
            "with_institution",
            "without_institution",
            "counting",
            "by_year",
            "minimum_documents",
            "published_cells",
            "excluded_cells",
            "total_credit",
            "published_credit",
            "top_terms",
        ],
        "topic_summary_table" => &[
            "topic_id",
            "topic_label",
            "topic_algorithm",
            "document_count",
            "average_topic_score",
            "top_terms",
        ],
        "institution_topic_cooccurrence" => &[
            "institution",
            "topic_id",
            "topic_label",
            "cooccurrence_count",
            "contribution",
            "counting",
            "representative_terms",
            "year",
        ],
        "audit_table" => &[
            "doc_id",
            "position",
            "source_term",
            "target_term",
            "rule_type",
            "rule_key",
            "rule_entry_id",
            "occurrences",
            "action",
        ],
        "filtered_documents" => &["doc_id", "year", "filtered_tokens", "phrase_hits"],
        "focused_documents" => &["doc_id", "title", "filtered_tokens"],
        "text_documents" => &[
            "doc_id",
            "title",
            "year",
            "institution",
            "source",
            "text_stage",
            "text",
            "metadata",
        ],
        "weighted_terms" => &[
            "term",
            "weight",
            "source_count",
            "first_row",
            "term_group",
            "group_order",
        ],
        "term_cloud" => &[
            "term",
            "weight",
            "source_count",
            "first_row",
            "term_group",
            "group_order",
            "palette",
            "view_title",
            "view_spec",
            "layout_status",
            "cloud_layout",
        ],
        "term_ranking" => &[
            "term",
            "weight",
            "source_count",
            "first_row",
            "term_group",
            "group_order",
            "palette",
            "view_title",
            "view_spec",
            "layout_status",
        ],
        "term_set_rows" => &["term", "source_count"],
        "graph_edge_table" => &["term_a", "term_b", "weight"],
        "graph_node_table" => &["term", "degree"],
        "main_path_table" => &[
            "term_a",
            "term_b",
            "edge_weight",
            "position",
            "path_length",
            "main_path_mode",
        ],
        "technology_indicator_table" => &[
            "term",
            "first_year",
            "last_year",
            "total_tf",
            "total_df",
            "recent_tf",
            "baseline_tf",
            "growth_rate",
            "annualized_ratio",
            "novelty_score",
            "disruption_score",
            "maturity_score",
            "betweenness",
            "pagerank",
            "graph_status",
            "network_contribution",
            "reference_year",
        ],
        key if key.starts_with("research_") => {
            crate::semantic::semantic::research::Metric::find(key)
                .map_or(&[], |metric| metric.columns())
        }
        other => object::OPS
            .iter()
            .find(|d| d.out == other)
            .map_or(&[], |d| d.columns),
    }
}
