//! Evaluate a control downstream of a generic table without losing the
//! producer identity, the input schema on empty branches or the gate snapshot.
use super::*;
use crate::{
    RunControl,
    frame::{Frame, Origin},
};
use anyhow::Context;

impl Review {
    pub(super) fn decide(&self, count: usize) -> Result<(bool, Value)> {
        let status = self.status.as_deref().unwrap_or("missing");
        let expected = if self.required_status.is_empty() {
            "resolved"
        } else {
            self.required_status.trim()
        };
        ensure!(
            matches!(expected, "open" | "resolved")
                && matches!(self.on_missing.as_str(), "" | "pass" | "block"),
            "复核状态参数错误"
        );
        // A missing task, including a task from another project, cannot sign off.
        let pass = !self.review_id.trim().is_empty() && status == expected;
        Ok((
            pass,
            json!({"review_id":self.review_id,"required_status":expected,"status":status,"waiting":!pass,"input_count":count,"missing_policy":"block"}),
        ))
    }
}
impl Metric {
    pub(super) fn decide(&self, metrics: &[Value], count: usize) -> (bool, Value) {
        let observed = self.observed(metrics);
        let pass = !observed.is_null() && self.operator.accepts_metric(&observed, &self.threshold);
        (
            pass,
            json!({"metric":if self.metric_name.is_empty(){&self.metric_field}else{&self.metric_name},
            "metric_field":self.metric_field,"operator":self.operator,"threshold":self.threshold,
            "observed_value":observed,"passed":pass,"input_count":count}),
        )
    }
}
impl TableStep {
    /// Fixed order of provenance slots. A metric may also be the payload.
    pub fn frame_ports(&self) -> &'static [&'static str] {
        match &self.action {
            Transform::WasmTable(_) | Transform::ConditionalRouter(_) => &["table_in"],
            Transform::JoinResults(_) => &["left_table_in", "right_table_in"],
            Transform::ResultGate(_) if self.inputs.contains_key("payload_in") => {
                &["metric_table_in", "payload_in"]
            }
            Transform::ResultGate(_) => &["metric_table_in"],
            Transform::ManualReviewGate(_) => &["payload_in"],
        }
    }
    pub fn apply_frames(
        &self,
        first: &Frame,
        second: Option<&Frame>,
        control: &RunControl,
    ) -> Result<Vec<(&'static str, Frame)>> {
        control.check()?;
        ensure!(
            second.is_some() == (self.frame_ports().len() == 2),
            "请检查第二张输入表"
        );
        let (names, source, slot, split, summary) = match &self.action {
            Transform::WasmTable(cfg) => {
                let plugin = cfg.program()?;
                let mut columns = Vec::new();
                if let Some(schema) = &plugin.manifest.schema {
                    schema
                        .check_header(&first.columns)
                        .with_context(|| format!("「{}」输入表不匹配", cfg.label))?;
                    columns = schema.output_names();
                }
                let rows = plugin
                    .execute(&first.rows, &cfg.params)
                    .with_context(|| format!("执行「{}」失败", cfg.label))?;
                let mut f = Frame::new(columns, rows)?;
                f.audit = json!({"plugin_id":plugin.manifest.id,"version":plugin.manifest.version,"sha256":cfg.sha256,
                    "input_table":self.inputs["table_in"],"output_table":crate::result_key("wasm_table",cfg.ordinal),
                    "params":plugin.manifest.configure(&cfg.params)?,"opaque":true});
                if let Some(schema) = &plugin.manifest.schema {
                    f.audit["schema"] = json!(schema);
                }
                return Ok(vec![("wasm_table", f)]);
            }
            Transform::JoinResults(cfg) => {
                let f = crate::frame::transform(
                    "join_results",
                    &serde_json::to_value(cfg)?,
                    first,
                    second,
                    control,
                )?;
                return Ok(vec![("joined_table", f)]);
            }
            Transform::ConditionalRouter(cfg) => {
                if !cfg.field.contains('.') {
                    first.require(cfg.field.trim())?;
                }
                let test = cfg.compile()?;
                let split = first
                    .rows
                    .iter()
                    .map(|r| test.matches(field(r, &cfg.field)))
                    .collect::<Vec<_>>();
                let hits = split.iter().filter(|b| **b).count();
                let summary = cfg.summary(&test, hits, split.len() - hits, false);
                (
                    [
                        "matched_table",
                        "unmatched_table",
                        "conditional_route_summary",
                    ],
                    first,
                    0,
                    split,
                    summary,
                )
            }
            Transform::ResultGate(cfg) => {
                let payload = second.unwrap_or(first);
                let (pass, summary) = cfg.decide(&first.rows, payload.rows.len());
                (
                    ["passed_table", "blocked_table", "result_gate_summary"],
                    payload,
                    u8::from(second.is_some()),
                    vec![pass; payload.rows.len()],
                    summary,
                )
            }
            Transform::ManualReviewGate(cfg) => {
                let (pass, summary) = cfg.decide(first.rows.len())?;
                (
                    ["approved_payload", "blocked_payload", "review_gate_summary"],
                    first,
                    0,
                    vec![pass; first.rows.len()],
                    summary,
                )
            }
        };
        let mut yes = Frame::new(source.columns.clone(), vec![])?;
        let mut no = Frame::new(source.columns.clone(), vec![])?;
        for (i, (hit, row)) in split.into_iter().zip(&source.rows).enumerate() {
            if i.is_multiple_of(256) {
                control.check()?;
            }
            let out = if hit { &mut yes } else { &mut no };
            out.push(row.clone(), vec![Origin(slot, i)])?;
        }
        yes.audit = summary.clone();
        no.audit = summary.clone();
        let report = Frame::from_rows(vec![summary])?;
        Ok(vec![(names[0], yes), (names[1], no), (names[2], report)])
    }
}
