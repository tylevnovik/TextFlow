//! Promote a view into an independent, editable branch. Bind to the immutable
//! artifact, with the selected row order made explicit. Never scrape the grid.
use crate::{
    model::{Workspace, field, rows},
    workflow::{Position, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn chart_kinds() -> impl Iterator<Item = (&'static str, &'static str)> {
    super::NODES.iter().copied().filter(|&(kind, _)| {
        matches!(kind, "word_cloud" | "ranking_chart")
            || super::object::operation(kind).is_some_and(|op| {
                op.role == "Figure" && matches!(op.input.0, "AnyTable" | "RelationGraph")
            })
    })
}
/// An ordinary external column named "scaled" is not evidence of the
/// denominator. Require the archived measure codes and all companion fields.
fn scale_fields(a: &Value) -> Vec<String> {
    use super::metrics::{Metric::*, archived};
    let metrics = archived(a);
    let columns = rows(&a["columns"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    metrics
        .iter()
        .filter(|(k, m)| {
            matches!(m, PopulationScore | SampleScore | ScaledShare | ScaledRange)
                && metrics.get(&format!("{k}_n")) == Some(&ScaleCount)
                && ["method", "status"]
                    .iter()
                    .all(|s| columns.contains(format!("{k}_{s}").as_str()))
        })
        .map(|(k, _)| k.clone())
        .collect()
}
fn transform(kind: &str) -> Option<&'static str> {
    match kind {
        "word_cloud" | "ranking_chart" => Some("map_terms"),
        "network_chart" => Some("edge_graph"),
        _ => None,
    }
}
pub const HISTORY_ROW_LIMIT: usize = 10000;
pub fn history_indices(config: &Value) -> Result<Option<Vec<usize>>> {
    ensure!(
        config.get("history_rows").is_none_or(Value::is_string),
        "历史行范围格式有误，必须填入原表编号和行号。请重新选择要使用的行。"
    );
    ensure!(
        config.get("artifact_id").is_none_or(Value::is_string),
        "历史表编号须为文本。请重新选择输入表。"
    );
    let source = field(config, "artifact_id");
    let selected = field(config, "history_rows").trim();
    if selected.is_empty() {
        return Ok(None);
    }
    let (id, values) = selected
        .split_once('|')
        .context("历史行范围须包含原表编号和行号。清空后使用全表。")?;
    ensure!(
        !source.is_empty() && source == id && !source.starts_with("table-src-"),
        "所选行属于另一张历史表，请清空历史行范围或从原表重新选择记录。"
    );
    let mut ids = BTreeSet::new();
    let mut indices = Vec::new();
    for part in values.split(',') {
        let n = part.trim().parse::<usize>().context("历史行号须为正整数")?;
        ensure!(
            n > 0 && ids.insert(n) && ids.len() <= HISTORY_ROW_LIMIT,
            "历史表最多选择 1 万行，行号从 1 开始且不能重复"
        );
        indices.push(n - 1);
    }
    Ok(Some(indices))
}
/// The only operations offered by the results toolbar. Values are ordinary
/// workflow node kinds, so the result is editable with the coach closed.
pub fn reuse_kinds() -> impl Iterator<Item = (&'static str, &'static str)> {
    [
        ("table_input", "只接入这张表"),
        ("select_documents", "按编号回选语料"),
        ("term_set", "提取词集合并筛词"),
    ]
    .into_iter()
    .chain(chart_kinds())
}

pub struct BranchEdit {
    pub draft: Workflow,
    pub source: String,
    pub mapping: String,
    pub output: String,
    pub guidance: String,
}
impl Workflow {
    pub fn branch_from_artifact(
        &self,
        ws: &Workspace,
        artifact: &str,
        selection: Option<&[usize]>,
        kind: &str,
        at: Position,
    ) -> Result<BranchEdit> {
        ensure!(
            reuse_kinds().any(|(k, _)| k == kind),
            "请选择复用表格的方式"
        );
        let project = ws.current_project.as_ref().context("尚未打开项目")?;
        let a = project
            .run_history
            .iter()
            .rev()
            .flat_map(|r| rows(&r["artifacts"]))
            .find(|a| a["kind"] == "table" && a["artifact_id"] == artifact)
            .context("找不到数据表的归档记录")?;
        let size = a["row_count"].as_u64().unwrap_or_default() as usize;
        ensure!(
            (1..=100_000).contains(&size),
            "请选择包含 1 至 10 万行的归档表"
        );
        let subset = if let Some(indices) = selection {
            ensure!(
                !indices.is_empty()
                    && indices.len() <= HISTORY_ROW_LIMIT
                    && indices.iter().all(|&i| i < size),
                "选集超出历史表或 1 万行限制"
            );
            format!(
                "{artifact}|{}",
                indices
                    .iter()
                    .map(|i| (i + 1).to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else {
            String::new()
        };
        let scaled = if kind == "heatmap_chart" {
            scale_fields(a)
        } else {
            vec![]
        };
        let mut draft = self.clone();
        let source = draft.add(ws.definition("table_input").context("缺少表输入节点")?, at);
        let node = draft.node_mut(&source).context("未能添加历史表")?;
        node.config["artifact_id"] = json!(artifact);
        node.config["history_rows"] = json!(subset);
        history_indices(&node.config)?;
        let mut prev = source.clone();
        let mut mapping = None;
        let steps = transform(kind)
            .into_iter()
            .chain((kind != "table_input").then_some(kind))
            .chain((kind == "term_set").then_some("focus_terms"));
        for (i, step) in steps.enumerate() {
            let catalog = ws.definition(step).context("所需的节点定义不可用")?;
            let out = draft
                .node(&prev)
                .and_then(|n| n.outputs.first())
                .context("缺少上游表")?
                .port_id
                .clone();
            let input = match step {
                "select_documents" => "table_in",
                "focus_terms" => "term_table_in",
                _ => catalog
                    .inputs
                    .first()
                    .context("缺少表格输入")?
                    .port_id
                    .as_str(),
            };
            let id = draft.add(
                catalog,
                Position {
                    x: at.x + (i + 1) as f32 * 420.,
                    y: at.y,
                },
            );
            if step == "heatmap_chart"
                && crate::result_base(field(a, "result_key")) == "correlation_table"
            {
                super::bind_correlation_heatmap(
                    &mut draft.node_mut(&id).context("无法配置热图")?.config,
                );
            }
            if step == "heatmap_chart" && !scaled.is_empty() {
                let cfg = &mut draft.node_mut(&id).context("无法配置标准化热图")?.config;
                cfg["plot_mode"] = "standardized".into();
                cfg["plot_missing"] = "hatch".into();
                cfg["combine"] = "reject".into();
                cfg["measure_field"] = match scaled.as_slice() {
                    [name] => name.clone().into(),
                    _ => "".into(),
                };
                cfg["view_title"] = "组内标准化结果".into();
            }
            if step == "focus_terms" {
                let cfg = &mut draft.node_mut(&id).context("未能添加筛词节点")?.config;
                cfg["term_source"] = "term_set".into();
                cfg["max_terms"] = 0.into();
                cfg["on_empty"] = "empty".into();
            }
            draft.connect(&prev, &out, &id, input, &ws.port_compatibility)?;
            mapping.get_or_insert_with(|| id.clone());
            prev = id;
        }
        let guidance = if matches!(kind, "term_set" | "select_documents") {
            let noun = if kind == "term_set" {
                "词项"
            } else {
                "语料"
            };
            let wires = draft.wiring_for(ws, Some(&prev), || true);
            if let [edge] = wires.automatic.as_slice() {
                let name = draft
                    .node(&edge.from_node)
                    .context("上游已移除")?
                    .label
                    .clone();
                draft = draft.with_wires(ws, &wires.automatic)?;
                format!("唯一可用的{noun}来自「{name}」，已自动连接。")
            } else if !wires.choices.is_empty() {
                format!("有多路{noun}，核对列后按 Ctrl+K 选择来源。")
            } else {
                format!("核对列后请连接要使用的{noun}。")
            }
        } else if kind == "heatmap_chart"
            && crate::result_base(field(a, "result_key")) == "correlation_table"
        {
            "已按原相关系数表连接行变量、列变量、系数、方法、实际配对数和计算情况。系数范围固定为 −1 至 1。".to_owned()
        } else if let [name] = scaled.as_slice() {
            format!(
                "归档表中只有「{name}」同时保留换算口径、有效行数和计算情况。已选用这列，请核对行和列标签。"
            )
        } else if !scaled.is_empty() {
            "归档表保留了多个换算值。请选择要显示的数值列，并核对行和列标签。".into()
        } else if kind == "table_input" {
            "可继续接入整理、分析或图表节点。".to_owned()
        } else {
            "请核对列映射。".to_owned()
        };
        Ok(BranchEdit {
            draft,
            mapping: mapping.unwrap_or_else(|| source.clone()),
            source,
            output: prev,
            guidance,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn row_scope_is_bound_to_exact_source_and_keeps_sort_order() {
        let mut config = json!({"artifact_id":"p","history_rows":"p|3,1"});
        assert_eq!(history_indices(&config).unwrap(), Some(vec![2, 0]));
        for value in [json!([2, 0]), json!(null), json!(1), json!(false)] {
            config["history_rows"] = value;
            assert!(history_indices(&config).is_err());
        }
        for value in ["q|3", "p|0", "p|2,2", "p|", "3,4", "p|-1"] {
            config["history_rows"] = json!(value);
            assert!(history_indices(&config).is_err());
        }
    }
}
