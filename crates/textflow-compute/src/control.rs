//! Table routing, joins, opt-in Wasm transforms and approval gates.
//! Review status and plugin digests are pinned in the request before execution.
mod join;
mod predicate;
use crate::{StageRun, Tables};
use anyhow::{Result, ensure};
pub use predicate::{Condition, Operator};
use predicate::{Predicate, field};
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
        let target = if key.is_empty() {
            None
        } else {
            rows.iter()
                .find(|r| field(r, &self.metric_name_field) == key)
                .or_else(|| rows.iter().find(|r| r.get(key).is_some()))
        };
        let Some(row) = target
            .or_else(|| rows.iter().find(|r| r["row_type"] == "overall"))
            .or_else(|| rows.first())
        else {
            return Value::Null;
        };
        let v = field(row, self.metric_field.trim());
        if v.is_null() && !key.is_empty() {
            field(row, key).clone()
        } else {
            v.clone()
        }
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

impl TableStep {
    pub(crate) fn run(
        &self,
        t: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
        preview: bool,
    ) -> Result<()> {
        let timer = Instant::now();
        let read = |port: &str, fallback: &str| -> Result<Vec<Value>> {
            let key = self.inputs.get(port).map_or(fallback, String::as_str);
            ensure!(!key.is_empty(), "缺少表格端口 {port} 的输入");
            Ok(t.view(key, usize::MAX)?.1)
        };
        let (key, method, input, count, sample, summary) = match &self.action {
            Transform::WasmTable(config) => return self.run_wasm(config, t, ops, preview),
            Transform::JoinResults(config) => {
                let left = read("left_table_in", &config.left_artifact)?;
                let right = read("right_table_in", &config.right_artifact)?;
                let joined = config.apply(&left, &right)?;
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
                    left.len() + right.len(),
                    output,
                    samples,
                    json!({"left_rows":left.len(),"right_rows":right.len(),"join_type":config.join_type}),
                )
            }
            Transform::ConditionalRouter(cfg) => {
                let rows = read("table_in", "")?;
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
                let metrics = read("metric_table_in", &cfg.metric_artifact)?;
                let observed = cfg.observed(&metrics);
                let rows = if self.inputs.contains_key("payload_in") {
                    read("payload_in", "")?
                } else {
                    metrics
                };
                let test = Predicate::new(&cfg.operator, std::slice::from_ref(&cfg.threshold));
                let pass = !observed.is_null() && test.matches(&observed);
                let n = rows.len();
                let summary = json!({"metric":if cfg.metric_name.is_empty(){&cfg.metric_field}else{&cfg.metric_name},
                    "metric_field":cfg.metric_field,"operator":cfg.operator,"threshold":cfg.threshold,
                    "observed_value":observed,"passed":pass,"input_count":n});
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
                let rows = read("payload_in", "")?;
                let status = cfg.status.as_deref().unwrap_or("missing");
                let expected = if cfg.required_status.is_empty() {
                    "resolved"
                } else {
                    cfg.required_status.trim()
                };
                ensure!(
                    matches!(expected, "open" | "resolved")
                        && matches!(cfg.on_missing.as_str(), "" | "pass" | "block"),
                    "复核状态参数错误"
                );
                let pass = status == expected || (cfg.status.is_none() && cfg.on_missing == "pass");
                let n = rows.len();
                let summary = json!({"review_id":cfg.review_id,"required_status":expected,"status":status,"waiting":!pass,"input_count":n});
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
            step.run(&mut table, &mut ops, true)?;
        }
        assert_eq!(table.extra["result_gate_summary"][0]["passed"], true);
        assert!(table.extra["passed_table"].is_empty());
        assert!(table.extra["approved_payload"].is_empty());
        assert_eq!(table.extra["blocked_payload"].len(), 2);
        assert_eq!(table.extra["review_gate_summary"][0]["waiting"], true);
        let step: TableStep = serde_json::from_value(
            json!({"inputs":{"payload_in":"records"},"action":{"step":"manual_review_gate","config":{"review_id":"p1","status":"resolved"}}}),
        )?;
        step.run(&mut table, &mut BTreeMap::new(), true)?;
        assert_eq!(table.extra["approved_payload"], table.extra["records"]);
        Ok(())
    }
}
