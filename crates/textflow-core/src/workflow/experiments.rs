//! Cartesian comparisons are a finite, explicit table of ordinary experiment
//! overrides. The engine and editor expand in the same row-major order.
use super::{CatalogEntry, Workflow};
use crate::model::{Workspace, field, rows, string};
use crate::resources::{Budget, Mode};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const MAX_AXES: usize = 8;
pub const MAX_COMBINATIONS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    pub node_id: String,
    pub key: String,
    pub values: Vec<Value>,
}

impl Axis {
    pub fn parse(node: &super::Node, def: &CatalogEntry, key: &str, raw: &str) -> Result<Self> {
        ensure!(
            !node.bypassed() && node.node_type == def.kind,
            "节点已停用或与参数定义不符"
        );
        let param = def.parameter(key).context("找不到要比较的参数")?;
        ensure!(
            matches!(param.kind.as_str(), "number" | "boolean" | "enum"),
            "组合实验支持数字、开关和选项"
        );
        let mut values = Vec::new();
        for line in raw.lines().map(str::trim).filter(|v| !v.is_empty()) {
            let typed = match param.kind.as_str() {
                "boolean" => match line {
                    "是" | "开" | "开启" => "true".to_string(),
                    "否" | "关" | "关闭" => "false".to_string(),
                    _ => line.to_ascii_lowercase(),
                },
                "enum" => param
                    .options
                    .iter()
                    .find(|opt| field(opt, "label") == line)
                    .map(|v| string(&v["value"]))
                    .unwrap_or_else(|| line.to_owned()),
                _ => line.to_owned(),
            };
            let value = def
                .value(
                    key,
                    &typed,
                    node.config.get(key).unwrap_or(&param.default_value),
                )
                .with_context(|| format!("请检查「{}」的「{}」", node.label, param.label))?;
            ensure!(
                !values.contains(&value),
                "「{}」的取值重复，请每个值只填一次",
                param.label
            );
            values.push(value);
            ensure!(
                values.len() <= MAX_COMBINATIONS,
                "单个变量最多 {MAX_COMBINATIONS} 项"
            );
        }
        ensure!(
            values.len() >= 2,
            "请给「{}」设置至少两个不同的值",
            param.label
        );
        Ok(Self {
            node_id: node.node_id.clone(),
            key: key.into(),
            values,
        })
    }
}

pub fn expand_grid(axes: &[Axis]) -> Result<Value> {
    ensure!(
        (2..=MAX_AXES).contains(&axes.len()),
        "组合实验支持 2 至 {MAX_AXES} 个变量"
    );
    let mut seen = HashSet::new();
    let mut count = 1usize;
    for axis in axes {
        ensure!(
            !axis.key.is_empty()
                && !axis.node_id.is_empty()
                && seen.insert((&axis.node_id, &axis.key)),
            "同一节点的同一参数只能作为一个变量"
        );
        ensure!(
            (2..=MAX_COMBINATIONS).contains(&axis.values.len()),
            "每个变量需有 2 至 {MAX_COMBINATIONS} 个值"
        );
        let mut values = HashSet::new();
        for v in &axis.values {
            ensure!(
                (v.is_string() || v.is_number() || v.is_boolean()) && values.insert(v),
                "变量取值须为不同的数字、开关或选项"
            );
        }
        count = count.saturating_mul(axis.values.len());
    }
    ensure!(
        count <= MAX_COMBINATIONS,
        "这张参数表会生成 {count} 组，每次最多 {MAX_COMBINATIONS} 组。请减少取值或拆分实验。"
    );
    let mut variants = Vec::with_capacity(count);
    for i in 0..count {
        let mut row = json!({});
        let mut stride = count;
        for axis in axes {
            stride /= axis.values.len();
            row[&axis.node_id][&axis.key] = axis.values[(i / stride) % axis.values.len()].clone();
        }
        variants.push(json!({"label":format!("组合 {:03}",i+1),"node_overrides":row}));
    }
    Ok(Value::Array(variants))
}

pub fn experiment_stamp(g: &Workflow, matrix: &Value) -> Result<String> {
    crate::native::snapshot_digest(&json!({"workflow":g,"variants":matrix}))
}

impl Workflow {
    pub(crate) fn check_grid(&self, row: &Value, bindings: &crate::BindingReport) -> Result<()> {
        let name = field(row, "label");
        for (id, patch) in row["node_overrides"].as_object().context("缺少实验设置")? {
            let node = self.node(id).context("找不到实验节点")?;
            let binding = bindings
                .nodes
                .get(id)
                .with_context(|| format!("「{name}」的「{}」不在执行范围内", node.label))?;
            for key in patch.as_object().context("缺少实验参数")?.keys() {
                if let Some(setting) = binding.parameters.iter().find(|s| s.key == *key) {
                    ensure!(
                        setting.active,
                        "「{name}」中的「{} · {}」未参与计算。请检查变量之间的依赖。{}",
                        node.label,
                        setting.label,
                        setting.condition
                    );
                }
            }
        }
        Ok(())
    }
    pub(crate) fn apply_variant(&mut self, variant: &Value) -> Result<()> {
        for (id, params) in variant["node_overrides"]
            .as_object()
            .context("实验应按节点设置参数")?
        {
            let node = self.node_mut(id).context("实验中的节点已不存在")?;
            ensure!(!node.bypassed(), "实验节点已停用");
            ensure!(node.config.is_object(), "实验节点需要有效的参数对象");
            for (k, v) in params.as_object().context("参数覆盖项需要是对象")? {
                node.config[k] = v.clone();
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ExperimentForecast {
    pub count: usize,
    pub stamp: String,
    pub largest: String,
    pub peak: u64,
    pub normal: u64,
    pub max_input: u64,
    pub source_sizes_unknown: bool,
    pub blocked: Vec<String>,
    pub tables: bool,
    pub text: bool,
    pub estimated: Vec<u64>,
}

fn external(ws: &Workspace, graph: &Workflow) -> (u64, bool, bool) {
    let mut bytes = 0u64;
    let mut unknown = false;
    let mut tables = false;
    for n in graph.nodes.iter().filter(|n| !n.bypassed()) {
        if crate::views::is_view(&n.node_type) {
            tables = true;
        }
        if n.node_type != "table_input" {
            continue;
        }
        let key = field(&n.config, "artifact_id");
        if key.is_empty() {
            bytes = bytes.saturating_add(field(&n.config, "table_text").len() as u64);
        } else if let Some(info) = ws
            .current_project
            .as_ref()
            .and_then(|p| p.table_sources.iter().find(|s| s["id"] == key))
        {
            bytes = bytes.saturating_add(info["source_bytes"].as_u64().unwrap_or_default());
        } else {
            unknown = true;
        }
    }
    (bytes, unknown, tables)
}

impl Workspace {
    /// One estimate at a time. No graph, expanded rows or model bytes are
    /// retained between variants. The real admission check runs again in the worker.
    pub fn experiment_forecast(
        &self,
        graph: &Workflow,
        spec: &Value,
        budget: Budget,
        cancelled: impl Fn() -> bool,
    ) -> Result<ExperimentForecast> {
        let matrix = &spec["variant_matrix"];
        let count = rows(matrix).len();
        ensure!(count > 0, "实验中没有参数组");
        let grid = spec["axes"].is_array();
        if grid {
            let axes: Vec<Axis> = serde_json::from_value(spec["axes"].clone())?;
            ensure!(
                expand_grid(&axes)? == *matrix,
                "变量和已保存的组合不一致，请重新检查实验"
            );
        }
        let mut stats = ExperimentForecast {
            count,
            stamp: experiment_stamp(graph, matrix)?,
            largest: String::new(),
            peak: 0,
            normal: 0,
            max_input: 0,
            source_sizes_unknown: false,
            blocked: vec![],
            tables: false,
            text: false,
            estimated: Vec::with_capacity(count),
        };
        let mut labels = HashSet::new();
        for v in rows(matrix) {
            ensure!(!cancelled(), "已停止估算");
            let name = field(v, "label").trim();
            ensure!(
                !name.is_empty() && labels.insert(name),
                "请为每组方案取不同的名称"
            );
            let mut draft = graph.clone();
            draft.apply_variant(v)?;
            let plan = self
                .inspect_workflow(&draft)
                .map_err(|e| anyhow::anyhow!("「{name}」{}", e.message))?;
            for (id, patch) in v["node_overrides"].as_object().unwrap() {
                let n = graph.node(id).context("找不到原节点")?;
                let def = self.definition(&n.node_type).context("找不到参数定义")?;
                for (k, value) in patch.as_object().unwrap() {
                    let p = def
                        .parameter(k)
                        .with_context(|| format!("请检查「{name}」的参数 {k}"))?;
                    let expected = def.value(
                        k,
                        &string(value),
                        n.config.get(k).unwrap_or(&p.default_value),
                    )?;
                    ensure!(
                        expected == *value,
                        "「{name}」的「{}」参数类型不正确",
                        p.label
                    );
                }
            }
            if grid {
                draft.check_grid(v, &plan.bindings)?;
            }
            let (input, unknown, tables) = external(self, &draft);
            stats.tables |= tables;
            stats.text |= !plan.table_only;
            stats.source_sizes_unknown |= unknown;
            stats.max_input = stats.max_input.max(input);
            let estimate = plan.forecast(self);
            let decision = estimate.decide(budget);
            // Add only known raw table bytes. A spreadsheet's expanded size,
            // a many-to-many join and a projection cannot be inferred from bytes.
            let peak = decision.estimated_bytes.saturating_add(input);
            stats.normal = stats
                .normal
                .max(decision.normal_bytes.saturating_add(input));
            if peak > stats.peak || stats.largest.is_empty() {
                stats.peak = peak;
                stats.largest = name.into();
            }
            stats.estimated.push(peak);
            if decision.mode == Mode::Blocked || budget.usable_bytes.is_some_and(|b| peak > b) {
                stats.blocked.push(name.to_owned());
            }
        }
        Ok(stats)
    }
}
