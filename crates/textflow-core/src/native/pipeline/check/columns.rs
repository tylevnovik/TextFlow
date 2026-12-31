//! Propagate known schemas once in dependency order. No model, plugin,
//! database, dictionary or referenced file is opened from the editor.
use crate::{
    model::{Workspace, field},
    native::pipeline::{NodeBinding, views::parse_table},
    workflow::Node,
};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use textflow_compute::frame::{self, Frame};

#[derive(Default)]
pub(super) struct Columns {
    headers: HashMap<String, Frame>,
    // Only direct, small pasted inputs participate in exact join forecasts.
    // A partial table is never presented as a forecast for the full input.
    pastes: HashMap<String, Frame>,
    bytes: usize,
}
impl Columns {
    pub(super) fn visit(
        &mut self,
        n: &Node,
        b: &mut NodeBinding,
        ws: Option<&Workspace>,
    ) -> Result<()> {
        let kind = n.node_type.as_str();
        let cfg = &n.config;
        let port = |name: &str| {
            b.inputs
                .iter()
                .find(|x| x.port == name)
                .map(|x| x.key.as_str())
        };
        let input = |name: &str| self.headers.get(port(name)?);
        let mut derived = None;
        if kind == "table_input" {
            let id = field(cfg, "artifact_id");
            let text = field(cfg, "table_text");
            if id.is_empty() {
                let names = crate::views::pasted_columns(text)?;
                if text.len() <= 16 * 1024 && self.bytes + text.len() <= 64 * 1024 {
                    self.bytes += text.len();
                    let rows = parse_table(text)?;
                    self.pastes
                        .insert(b.outputs[0].key.clone(), Frame::new(names.clone(), rows)?);
                }
                derived = Some(names);
            } else if let Some(ws) = ws {
                derived = Some(ws.artifact_columns(id));
            }
        } else if kind == "select_documents" {
            if let Some(table) = input("table_in") {
                table.require(field(cfg, "id_field").trim())?;
            }
        } else if kind == "document_metadata" {
            derived = Some(
                serde_json::from_value::<textflow_compute::MetadataTable>(cfg.clone())?
                    .columns()?,
            );
        } else if kind == "compose_report" {
            derived = Some(
                textflow_files::ReportPanel::COLUMNS
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            );
        } else if kind.starts_with("wasm_") {
            if let Some(def) = ws.and_then(|ws| ws.definition(kind)) {
                if let Some(spec) = def.runtime.get("table_contract") {
                    let contract: crate::TableContract = serde_json::from_value(spec.clone())?;
                    if let Some(table) = input("table_in") {
                        contract
                            .check_header(&table.columns)
                            .with_context(|| format!("「{}」请核对输入表", n.label))?;
                    }
                    for (k, v) in contract.description() {
                        b.settings.insert(k.into(), v);
                    }
                    derived = Some(contract.output_names());
                } else {
                    b.notices.push(
                        "插件未声明表结构。列名在执行后按实际结果识别，空表可能没有列名。".into(),
                    );
                }
            }
        } else if kind == "map_terms"
            && let Some(table) = input("table_in")
        {
            for key in ["term_field", "weight_field", "term_group_field"] {
                let s = field(cfg, key).trim();
                if key == "term_group_field" && s.is_empty() {
                    continue;
                }
                ensure!(
                    table.columns.iter().any(|col| col == s),
                    "上游没有列「{s}」，请在「{}」重新选列。",
                    n.label
                );
            }
        } else if frame::output(kind).is_some() || kind == "join_results" {
            let binary = frame::binary(kind);
            let first = if binary { "left_table_in" } else { "table_in" };
            let second = if kind == "network_chart" {
                "vertices_in"
            } else {
                "right_table_in"
            };
            if let Some(left) = input(first)
                && (!(binary || kind == "network_chart" && port(second).is_some())
                    || input(second).is_some())
            {
                let right = input(second);
                if let Some(op) = frame::object::operation(kind) {
                    op.check(cfg, left, right)
                        .with_context(|| format!("「{}」请检查输入和参数", n.label))?;
                    derived = Some(
                        op.output_columns(cfg)
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                    );
                } else {
                    let out = frame::transform(kind, cfg, left, right, &Default::default())
                        .with_context(|| format!("「{}」输入字段需要调整", n.label))?;
                    // Pivot column names are drawn from actual values.
                    if kind != "pivot_rows" {
                        derived = Some(out.columns);
                    }
                }
            }
            if kind == "join_results" {
                if let (Some(l), Some(r)) = (
                    port(first).and_then(|key| self.pastes.get(key)),
                    port(second).and_then(|key| self.pastes.get(key)),
                ) {
                    let forecast = frame::forecast_join(l, r, cfg, &Default::default())?;
                    b.settings.insert(
                        "连接规模".into(),
                        format!("{} 行 × {} 列", forecast.estimated_rows, forecast.columns),
                    );
                    b.notices.push(format!(
                        "按完整输入预计 {} 行。左、右表分别有 {}、{} 个重复键行，{}、{} 行未匹配，其中空键 {}、{} 行。空键彼此不匹配。",
                        forecast.estimated_rows,forecast.left_duplicates,forecast.right_duplicates,
                        forecast.unmatched_left,forecast.unmatched_right,forecast.missing_left,forecast.missing_right));
                    frame::capacity(forecast.estimated_rows, forecast.columns)?;
                } else {
                    b.settings.insert(
                        "连接规模".into(),
                        "读取实际输入后先检查重复键、空键和行数，再展开。".into(),
                    );
                }
            }
        } else if matches!(
            kind,
            "conditional_router" | "result_gate" | "manual_review_gate"
        ) {
            let source = if kind == "conditional_router" {
                "table_in"
            } else {
                "payload_in"
            };
            if let Some(t) = input(source) {
                if kind == "conditional_router"
                    && let Some(key) = cfg["field"].as_str().filter(|k| !k.contains('.'))
                {
                    t.require(key.trim())?;
                }
                derived = Some(t.columns.clone());
            }
        }
        for output in &b.outputs {
            let fixed = frame::columns(&output.key);
            let fields = if fixed.is_empty() {
                if output.key.ends_with("summary") {
                    continue;
                }
                derived.clone().unwrap_or_default()
            } else {
                fixed
                    .iter()
                    .filter(|&&s| {
                        s != "vector"
                            || kind != "semantic_embedding"
                            || cfg["export_vectors"] != false
                    })
                    .map(|s| s.to_string())
                    .collect()
            };
            if !fields.is_empty() {
                self.headers
                    .insert(output.key.clone(), Frame::new(fields, Vec::new())?);
            }
        }
        Ok(())
    }
}
