use crate::{Instance, Options, StageRun, TableStep, Tables, Transform, result_key, wasm};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

impl Options {
    /// Only the host supplies code. Archived requests carry immutable content
    /// fingerprints. Resolve even before a cache hit so a disabled plugin can
    /// never run or reuse its results as a new authorized run.
    pub fn bind_plugins(
        &mut self,
        mut resolve: impl FnMut(&str) -> Result<Arc<wasm::Plugin>>,
    ) -> Result<()> {
        let mut ordinals = BTreeSet::new();
        let mut bound = BTreeMap::new();
        for instruction in &mut self.table_steps {
            if let Transform::WasmTable(ref mut step) = instruction.action {
                step.validate()?;
                ensure!(ordinals.insert(step.ordinal), "重复的 Wasm 输出序号");
                let hash = step.sha256.clone();
                let plugin = match bound.entry(hash.clone()) {
                    std::collections::btree_map::Entry::Vacant(v) => v.insert(
                        resolve(&hash).with_context(|| format!("无法载入「{}」", step.label))?,
                    ),
                    std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
                };
                step.bind(Arc::clone(plugin))?;
            }
        }
        Ok(())
    }
}
impl TableStep {
    pub(crate) fn run_wasm(
        &self,
        cfg: &wasm::Step,
        t: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
        preview: bool,
    ) -> Result<()> {
        let timer = Instant::now();
        let plugin = cfg.program()?;
        let input = self
            .inputs
            .get("table_in")
            .context("插件缺少 table_in 表格输入")?;
        ensure!(self.inputs.len() == 1, "每个插件节点只能接入一张表");
        let key = result_key("wasm_table", cfg.ordinal);
        let op_key = if cfg.node_id.is_empty() {
            key.clone()
        } else {
            format!("@{}", cfg.node_id)
        };
        ensure!(
            !t.instances.contains_key(&key) && !ops.contains_key(&op_key),
            "重复的插件输出 {key}"
        );
        let (count, _) = t.view(input, 0)?;
        ensure!(
            count <= wasm::MAX_ROWS,
            "「{}」输入 {count} 行，超过 10 万行。请先筛选或汇总。",
            cfg.label
        );
        if count == 0
            && let Some(schema) = &plugin.manifest.schema
        {
            let columns = t.declared_columns.get(input).cloned().unwrap_or_else(|| {
                crate::frame::columns(input)
                    .iter()
                    .map(|k| k.to_string())
                    .collect()
            });
            schema
                .check_header(&columns)
                .with_context(|| format!("「{}」输入表不匹配", cfg.label))?;
        }
        let (_, rows) = t.view(input, count)?;
        let out = plugin
            .execute(&rows, &cfg.params)
            .with_context(|| format!("执行「{}」失败", cfg.label))?;
        let mut op = StageRun::elapsed(timer, "Wasm · 表格插件", count, out.len());
        op.details = json!({"plugin_id":plugin.manifest.id,"version":plugin.manifest.version,"sha256":cfg.sha256,"input_table":input,"output_table":key,"params":plugin.manifest.configure(&cfg.params)?});
        if let Some(schema) = &plugin.manifest.schema {
            t.declared_columns
                .insert(key.clone(), schema.output_names());
            op.details["schema"] = json!(schema);
        }
        if preview {
            op.samples = out.iter().take(3).cloned().collect();
        }
        ops.insert(op_key, op);
        let mut rows = Box::<Tables>::default();
        rows.extra.insert("wasm_table", out);
        t.instances.insert(
            key,
            Instance {
                label: cfg.label.clone(),
                base: "wasm_table",
                rows,
            },
        );
        Ok(())
    }
}
