//! Table routing, joins, opt-in Wasm transforms and approval gates.
//! Review status and plugin digests are pinned in the request before execution.
mod framed;
mod join;
mod predicate;
use crate::{StageRun, Tables};
use anyhow::{Result, ensure};
use predicate::field;
pub use predicate::{Condition, Operator};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Metric {
    metric_artifact: String,
    metric_name: String,
    metric_name_field: String,
    metric_field: String,
    operator: Operator,
    threshold: Value,
}
impl Default for Metric {
    fn default() -> Self {
        Self {
            metric_artifact: "cluster_evaluation_table".into(),
            metric_name: "silhouette_score".into(),
            metric_name_field: "metric".into(),
            metric_field: "value".into(),
            operator: Operator::Gte,
            threshold: json!(0.5),
        }
    }
}
impl Metric {
    fn observed(&self, rows: &[Value]) -> Value {
        let key = self.metric_name.trim();
        let value_field = self.metric_field.trim();
        let overall = rows.iter().find(|r| r["row_type"] == "overall");
        if let Some(summary) = overall
            && summary.get("silhouette_score").is_some()
        {
            // An evaluation is always wide. A customized long-table mapping
            // (e.g. row_type = candidate) must not accidentally switch its K.
            return field(summary, if key.is_empty() { value_field } else { key }).clone();
        }
        if !key.is_empty() {
            // Long tables identify the row by name. In a wide table the
            // requested name *is* the column, even if "value" also exists.
            if let Some(row) = rows
                .iter()
                .find(|r| field(r, self.metric_name_field.trim()) == key)
            {
                let value = field(row, value_field);
                return if value.is_null() {
                    field(row, key).clone()
                } else {
                    value.clone()
                };
            }
            // A wide summary is authoritative, including *missing* fields.
            // Falling back to another row would gate the whole payload on
            // the first candidate K, singleton, or per-cluster statistic.
            if let Some(row) = overall {
                return field(row, key).clone();
            }
            for row in rows {
                let value = field(row, key);
                if row.get(key).is_some() || !value.is_null() {
                    return value.clone();
                }
            }
        }
        // Legacy workflows may supply a value field alone.
        overall
            .or_else(|| rows.first())
            .map_or(Value::Null, |row| field(row, value_field).clone())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Review {
    #[serde(alias = "task_id")]
    pub review_id: String,
    required_status: String,
    on_missing: String,
    /// Persist only the status, never private reviewer comments.
    pub status: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", content = "config", rename_all = "snake_case")]
pub enum Transform {
    WasmTable(textflow_wasm::Step),
    ConditionalRouter(Condition),
    ResultGate(Metric),
    ManualReviewGate(Review),
    JoinResults(join::Join),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableStep {
    pub inputs: BTreeMap<String, String>,
    pub action: Transform,
}

/// The host can isolate the exact step in its already verified graph.
/// Standalone Compute remains strict and reports the original failure.
#[derive(Debug)]
pub struct TableFailure {
    pub index: usize,
    detail: String,
}
impl std::fmt::Display for TableFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "表格步骤 {} · {}", self.index + 1, self.detail)
    }
}
pub(super) fn execute_steps(
    options: &crate::Options,
    tables: &mut Tables,
    operations: &mut BTreeMap<String, StageRun>,
    control: &crate::RunControl,
) -> Result<()> {
    for (index, step) in options.table_steps.iter().enumerate() {
        control.check()?;
        if let Err(e) = step.run(tables, operations, options.preview_stages, control) {
            control.check_memory_now()?;
            let detail = e.to_string();
            return Err(e.context(TableFailure { index, detail }));
        }
    }
    Ok(())
}

impl TableStep {
    /// Resolve named fallbacks in one place for the compiler, inspector and executor.
    /// An explicit input always wins, even when the table has no rows.
    pub fn input_key<'a>(&'a self, port: &str) -> Option<&'a str> {
        self.inputs
            .get(port)
            .map(String::as_str)
            .or_else(|| match (&self.action, port) {
                (Transform::JoinResults(c), "left_table_in") => Some(c.left_artifact.as_str()),
                (Transform::JoinResults(c), "right_table_in") => Some(c.right_artifact.as_str()),
                (Transform::ResultGate(c), "metric_table_in") => Some(c.metric_artifact.as_str()),
                (Transform::ResultGate(_), "payload_in") => self.input_key("metric_table_in"),
                _ => None,
            })
            .filter(|key| !key.trim().is_empty())
    }

    pub(crate) fn run(
        &self,
        t: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
        preview: bool,
        control: &crate::RunControl,
    ) -> Result<()> {
        let timer = Instant::now();
        let read = |port: &str| -> Result<Vec<Value>> {
            let key = self
                .input_key(port)
                .ok_or_else(|| anyhow::anyhow!("缺少表格端口 {port} 的输入"))?;
            Ok(t.view(key, usize::MAX)?.1)
        };
        let (key, method, input, count, sample, summary) = match &self.action {
            Transform::WasmTable(config) => return self.run_wasm(config, t, ops, preview),
            Transform::JoinResults(config) => {
                let left = read("left_table_in")?;
                let right = read("right_table_in")?;
                let (left_len, right_len) = (left.len(), right.len());
                let frame = config.combine(left, right, control)?;
                let joined = frame.rows;
                let mut audit = frame.audit;
                audit["left_rows"] = left_len.into();
                audit["right_rows"] = right_len.into();
                audit["join_type"] = json!(config.join_type);
                let output = joined.len();
                let samples = if preview {
                    joined.iter().take(5).cloned().collect()
                } else {
                    vec![]
                };
                t.extra.insert("joined_table", joined);
                (
                    "join_results",
                    "多键哈希连接",
                    left_len + right_len,
                    output,
                    samples,
                    audit,
                )
            }
            Transform::ConditionalRouter(cfg) => {
                let rows = read("table_in")?;
                let test = cfg.compile()?;
                let (yes, no): (Vec<_>, Vec<_>) = rows
                    .into_iter()
                    .partition(|row| test.matches(field(row, cfg.field.trim())));
                let (hit, miss) = (yes.len(), no.len());
                let summary = cfg.summary(&test, hit, miss, false);
                t.extra.insert("matched_table", yes);
                t.extra.insert("unmatched_table", no);
                t.extra
                    .insert("conditional_route_summary", vec![summary.clone()]);
                (
                    "conditional_router",
                    "按表格字段分流",
                    hit + miss,
                    hit,
                    vec![summary.clone()],
                    summary,
                )
            }
            Transform::ResultGate(cfg) => {
                let metrics = read("metric_table_in")?;
                let payload = self
                    .inputs
                    .contains_key("payload_in")
                    .then(|| read("payload_in"))
                    .transpose()?;
                let n = payload.as_ref().unwrap_or(&metrics).len();
                let (pass, summary) = cfg.decide(&metrics, n);
                let rows = payload.unwrap_or(metrics);
                let (yes, no) = if pass { (rows, vec![]) } else { (vec![], rows) };
                t.extra.insert("passed_table", yes);
                t.extra.insert("blocked_table", no);
                t.extra.insert("result_gate_summary", vec![summary.clone()]);
                (
                    "result_gate",
                    "按指标阈值判定",
                    n,
                    if pass { n } else { 0 },
                    vec![summary.clone()],
                    summary,
                )
            }
            Transform::ManualReviewGate(cfg) => {
                let rows = read("payload_in")?;
                let n = rows.len();
                let (pass, summary) = cfg.decide(n)?;
                let (yes, no) = if pass { (rows, vec![]) } else { (vec![], rows) };
                t.extra.insert("approved_payload", yes);
                t.extra.insert("blocked_payload", no);
                t.extra.insert("review_gate_summary", vec![summary.clone()]);
                (
                    "manual_review_gate",
                    "按复核任务快照判定",
                    n,
                    if pass { n } else { 0 },
                    vec![summary.clone()],
                    summary,
                )
            }
        };
        ensure!(!ops.contains_key(key), "重复的表格处理步骤 {key}");
        let mut op = StageRun::elapsed(timer, method, input, count);
        if preview {
            op.samples = sample;
        }
        op.details = summary;
        ops.insert(key.to_string(), op);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn gate(rows: Vec<Value>, config: Value, observed: Value, pass: bool) -> Result<()> {
        let step: TableStep = serde_json::from_value(json!({
            "inputs":{"metric_table_in":"metrics","payload_in":"records"},
            "action":{"step":"result_gate","config":config}
        }))?;
        let mut table = Tables::default();
        table.extra.insert("metrics", rows);
        table.extra.insert(
            "records",
            vec![json!({"doc_id":"one"}), json!({"doc_id":"two"})],
        );
        let mut ops = BTreeMap::new();
        step.run(&mut table, &mut ops, true, &crate::RunControl::default())?;
        let summary = &table.extra["result_gate_summary"][0];
        assert_eq!(summary["observed_value"], observed, "{config}");
        assert_eq!(summary["passed"], pass, "{config}");
        assert_eq!(ops["result_gate"].details, *summary);
        for (port, filled) in [("passed_table", pass), ("blocked_table", !pass)] {
            if filled {
                assert_eq!(table.extra[port], table.extra["records"]);
            } else {
                assert!(table.extra[port].is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn gate_prioritizes_named_long_rows_then_wide_overall_then_legacy_value_fields() -> Result<()> {
        let wide = json!({"row_type":"overall","score":0.1,"value":0.9});
        let cluster = json!({"row_type":"cluster","score":0.95,"value":0.8});
        let long = json!({"metric":"score","value":0.7,"score":0.3});
        let cfg = json!({"metric_name":"score"});
        gate(vec![wide.clone(), long], cfg.clone(), json!(0.7), true)?;
        gate(vec![cluster, wide.clone()], cfg.clone(), json!(0.1), false)?;
        gate(
            vec![json!({"score":null,"value":0.9})],
            cfg,
            Value::Null,
            false,
        )?;
        gate(
            vec![json!({"value":0.2}), wide],
            json!({"metric_name":""}),
            json!(0.9),
            true,
        )?;
        gate(vec![json!({"value":0.3})], json!({}), json!(0.3), false)?;
        Ok(())
    }

    #[test]
    fn gate_never_borrows_a_group_or_candidate_metric_from_a_wide_table() -> Result<()> {
        let wide =
            json!({"row_type":"overall","silhouette_score":null,"iterations":2,"value":0.95});
        let group = json!({"row_type":"cluster","cluster_share":0.8,"silhouette_score":1.0});
        let other = json!({"row_type":"candidate","stability_ari":1.0,"iterations":7});
        let rows = vec![group, other, wide];
        for name in ["cluster_share", "silhouette_score", "stability_ari"] {
            gate(
                rows.clone(),
                json!({"metric_name":name}),
                Value::Null,
                false,
            )?;
        }
        gate(
            rows.clone(),
            json!({"metric_name":"iterations","threshold":3}),
            json!(2),
            false,
        )?;
        gate(
            rows,
            json!({"metric_name":"candidate","metric_name_field":"row_type","metric_field":"iterations","threshold":3}),
            Value::Null,
            false,
        )?;
        Ok(())
    }

    #[test]
    fn numeric_gate_equality_compares_measurements_without_rewriting_text_ids() -> Result<()> {
        for (value, threshold, equal, different) in [
            (json!(0.0), json!(0), true, false),
            (json!(2), json!(2.0), true, false),
            (json!(" 0.500 "), json!(0.5), true, false),
            (json!(1.01), json!(1), false, true),
            (
                json!(9_007_199_254_740_993u64),
                json!(9_007_199_254_740_992u64),
                false,
                true,
            ),
            (json!("001"), json!("1"), false, true),
            (json!("missing"), json!(0), false, false),
            (Value::Null, json!(0), false, false),
        ] {
            for (operator, expected) in [("eq", equal), ("neq", different)] {
                gate(
                    vec![json!({"metric":"test","value":value})],
                    json!({"metric_name":"test","operator":operator,"threshold":threshold}),
                    value.clone(),
                    expected,
                )?;
            }
        }
        let condition: Condition =
            serde_json::from_value(json!({"field":"id","operator":"eq","values":[1]}))?;
        let predicate = condition.compile()?;
        assert!(!predicate.matches(&json!("001")));
        assert!(predicate.matches(&json!("1")));
        Ok(())
    }

    #[test]
    fn empty_payload_never_replaced_by_metric_rows_and_snapshot_is_stable() -> Result<()> {
        let mut table = Tables::default();
        table.extra.insert(
            "metrics",
            vec![json!({"row_type":"overall","silhouette_score":0.65})],
        );
        table.extra.insert(
            "records",
            vec![
                json!({"doc_id":"a","m":{"value":"2"}}),
                json!({"doc_id":"b","m":{"value":null}}),
            ],
        );
        let steps: Vec<TableStep> = serde_json::from_value(json!([
            {"inputs":{"table_in":"records"},"action":{"step":"conditional_router","config":{"source_kind":"table_field","field":"m.value","operator":"gt","values_text":"4"}}},
            {"inputs":{"metric_table_in":"metrics","payload_in":"matched_table"},"action":{"step":"result_gate","config":{}}},
            {"inputs":{"payload_in":"unmatched_table"},"action":{"step":"manual_review_gate","config":{"review_id":"p1","status":"open"}}}
        ]))?;
        let mut ops = BTreeMap::new();
        for step in &steps {
            step.run(&mut table, &mut ops, true, &crate::RunControl::default())?;
        }
        assert_eq!(table.extra["result_gate_summary"][0]["passed"], true);
        assert!(table.extra["passed_table"].is_empty());
        assert!(table.extra["approved_payload"].is_empty());
        assert_eq!(table.extra["blocked_payload"].len(), 2);
        assert_eq!(table.extra["review_gate_summary"][0]["waiting"], true);
        let step: TableStep = serde_json::from_value(
            json!({"inputs":{"payload_in":"records"},"action":{"step":"manual_review_gate","config":{"review_id":"p1","status":"resolved"}}}),
        )?;
        step.run(
            &mut table,
            &mut BTreeMap::new(),
            true,
            &crate::RunControl::default(),
        )?;
        assert_eq!(table.extra["approved_payload"], table.extra["records"]);
        Ok(())
    }
}
