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
fn transform(kind: &str) -> Option<&'static str> {
    match kind {
        "word_cloud" | "ranking_chart" => Some("map_terms"),
        "network_chart" => Some("edge_graph"),
        _ => None,
    }
}
const LIMIT: usize = 10000;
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
        "所选行属于另一张历史表，请清空历史行范围或从原表重新制图。"
    );
    let mut ids = BTreeSet::new();
    let mut indices = Vec::new();
    for part in values.split(',') {
        let n = part.trim().parse::<usize>().context("历史行号须为正整数")?;
        ensure!(
            n > 0 && ids.insert(n) && ids.len() <= LIMIT,
            "历史表最多选择 1 万行，行号从 1 开始且不能重复"
        );
        indices.push(n - 1);
    }
    Ok(Some(indices))
}
pub struct FigureEdit {
    pub draft: Workflow,
    pub source: String,
    pub mapping: String,
    pub figure: String,
}
impl Workflow {
    pub fn chart_from_artifact(
        &self,
        ws: &Workspace,
        artifact: &str,
        selection: Option<&[usize]>,
        kind: &str,
        at: Position,
    ) -> Result<FigureEdit> {
        ensure!(
            chart_kinds().any(|(k, _)| k == kind),
            "请选择可由表格创建的图形"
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
                !indices.is_empty() && indices.len() <= LIMIT && indices.iter().all(|&i| i < size),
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
        let mut draft = self.clone();
        let source = draft.add(ws.definition("table_input").context("缺少表输入节点")?, at);
        let node = draft.node_mut(&source).context("未能添加历史表")?;
        node.config["artifact_id"] = json!(artifact);
        node.config["history_rows"] = json!(subset);
        history_indices(&node.config)?;
        let mut prev = source.clone();
        let mut mapping = None;
        for (i, step) in transform(kind).into_iter().chain([kind]).enumerate() {
            let catalog = ws.definition(step).context("图表定义不可用")?;
            let out = draft
                .node(&prev)
                .and_then(|n| n.outputs.first())
                .context("缺少上游表")?
                .port_id
                .clone();
            let input = &catalog.inputs.first().context("缺少图表输入")?.port_id;
            let id = draft.add(
                catalog,
                Position {
                    x: at.x + (i + 1) as f32 * 420.,
                    y: at.y,
                },
            );
            draft.connect(&prev, &out, &id, input, &ws.port_compatibility)?;
            mapping.get_or_insert_with(|| id.clone());
            prev = id;
        }
        Ok(FigureEdit {
            draft,
            source,
            mapping: mapping.context("缺少映射节点")?,
            figure: prev,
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
