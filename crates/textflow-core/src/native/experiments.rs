//! An experiment is a set of immutable overrides. Validate the entire matrix
//! before publishing the first run. Each successful run has its own transaction.
use super::{pipeline, plugins, store};
use crate::{
    engine::Config,
    model::{Progress, field, rows, string},
    repository::file,
    workflow::{CatalogEntry, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

fn variants(cfg: &Config, m: &Value, spec: &Value) -> Result<Vec<Value>> {
    let wf = rows(&m["workflow_definitions"])
        .iter()
        .find(|v| v["workflow_id"] == spec["workflow_id"])
        .context("实验引用的流程已不存在")?;
    let graph: Workflow = serde_json::from_value(wf.clone())?;
    let mut labels = HashSet::new();
    let matrix = rows(&spec["variant_matrix"]);
    if let Some(axes) = spec.get("axes") {
        let axes: Vec<crate::workflow::Axis> = serde_json::from_value(axes.clone())?;
        ensure!(
            crate::workflow::expand_grid(&axes)? == spec["variant_matrix"],
            "组合实验的变量和参数表不一致，请重新检查"
        );
    }
    ensure!(!matrix.is_empty(), "请设置至少一组实验参数");
    let manifests = plugins::experiment_manifests(&cfg.workspace, &graph)?;
    let wasm_nodes = graph
        .nodes
        .iter()
        .filter(|node| !node.bypassed())
        .filter_map(|node| {
            manifests
                .get(&node.node_type)
                .map(|manifest| (node, manifest))
        })
        .collect::<Vec<_>>();
    let mut defs: Vec<CatalogEntry> = vec![];
    let mut result = Vec::new();
    for (index, variant) in matrix.iter().enumerate() {
        let label = field(variant, "label").trim();
        ensure!(
            !label.is_empty() && labels.insert(label),
            "每组方案需要不同的名称"
        );
        let overrides = variant["node_overrides"]
            .as_object()
            .context("每组方案需要按节点指定参数")?;
        for (node_id, options) in overrides {
            let node = graph.node(node_id).context("实验节点已不存在")?;
            ensure!(!node.bypassed(), "实验节点「{}」已停用", node.label);
            let options = options.as_object().context("节点参数应为对象")?;
            if manifests.contains_key(&node.node_type) {
                continue;
            }
            if defs.is_empty() {
                defs = serde_json::from_value(
                    crate::native_index::catalog(cfg)?["node_definitions"].take(),
                )?;
            }
            let schema = defs
                .iter()
                .find(|d| d.kind == node.node_type)
                .context("找不到节点定义")?;
            for (k, value) in options {
                if spec["axes"].is_array() {
                    ensure!(
                        schema.parameter(k).is_some_and(|p| matches!(
                            p.kind.as_str(),
                            "enum" | "number" | "boolean"
                        )),
                        "请检查「{label}」的实验变量 {k}"
                    );
                }
                let expected = schema.value(k, &string(value), &node.config[k])?;
                ensure!(expected == *value, "「{label}」中 {k} 参数类型不正确");
            }
        }
        // Validate the full effective configuration, including parameters
        // inherited by a later baseline variant. Do not execute the plugin.
        for (node, manifest) in &wasm_nodes {
            let mut params = node.config.clone();
            if let Some(patch) = overrides.get(&node.node_id).and_then(Value::as_object) {
                params
                    .as_object_mut()
                    .context("插件参数须为对象")?
                    .extend(patch.clone());
            }
            manifest
                .configure(&params)
                .with_context(|| format!("请检查实验「{label}」的插件「{}」", node.label))?;
        }
        result.push(json!({"workflow_id":spec["workflow_id"],"experiment_id":spec["experiment_id"],"experiment_name":spec["name"],
            "variant_label":label,"variant_index":index,"variant_overrides":variant}));
    }
    Ok(result)
}

pub fn save(cfg: &Config, m: &mut Value, p: &Value) -> Result<Value> {
    let next = p.get("experiment").or_else(|| p.get("spec")).unwrap_or(p);
    let id = next
        .get("experiment_id")
        .or_else(|| next.get("id"))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| store::id("exp"));
    let now = store::now()?;
    let index = rows(&m["experiment_specs"])
        .iter()
        .position(|v| v["experiment_id"] == id);
    let mut spec=index.map(|i|m["experiment_specs"][i].clone()).unwrap_or_else(||json!({"experiment_id":id,"name":"未命名实验","workflow_id":m["active_workflow_id"],"created_at":now}));
    if let Some(raw) = next.get("axes") {
        let axes: Vec<crate::workflow::Axis> = serde_json::from_value(raw.clone())?;
        spec["variant_matrix"] = crate::workflow::expand_grid(&axes)?;
        spec["axes"] = raw.clone();
    } else if next.get("variant_matrix").is_some() {
        spec.as_object_mut().context("实验格式错误")?.remove("axes");
    }
    for k in ["name", "variant_matrix", "workflow_id"] {
        if let Some(v) = next.get(k) {
            spec[k] = v.clone()
        }
    }
    ensure!(!field(&spec, "name").trim().is_empty(), "实验名称不能为空");
    variants(cfg, m, &spec)?;
    spec["updated_at"] = now.into();
    if m["experiment_specs"].is_null() {
        m["experiment_specs"] = json!([])
    }
    let list = m["experiment_specs"]
        .as_array_mut()
        .context("实验记录格式错误")?;
    if let Some(i) = index {
        list[i] = spec.clone()
    } else {
        list.push(spec.clone())
    }
    Ok(json!({"experiment":spec}))
}

fn unfinished(error: anyhow::Error, label: &str, saved: usize) -> anyhow::Error {
    let error = error.context(format!("实验「{label}」未完成"));
    if saved == 0 {
        error
    } else {
        error.context(crate::outcome::SavedVariants(saved))
    }
}

pub fn execute(
    cfg: &Config,
    dir: &Path,
    p: &Value,
    session: &mut pipeline::Session,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let m = file(&dir.join("project.json"))?;
    let spec = rows(&m["experiment_specs"])
        .iter()
        .find(|v| v["experiment_id"] == p["experiment_id"])
        .context("找不到实验")?;
    if let Some(stamp) = p.get("experiment_stamp") {
        let graph = rows(&m["workflow_definitions"])
            .iter()
            .find(|g| g["workflow_id"] == spec["workflow_id"])
            .context("实验工作流已移除")?;
        let g: Workflow = serde_json::from_value(graph.clone())?;
        ensure!(
            crate::workflow::experiment_stamp(&g, &spec["variant_matrix"])? == *stamp,
            "工作流或参数表在预估后发生变化，请重新检查实验。"
        );
    }
    let matrix = variants(cfg, &m, spec)?;
    for variant in &matrix {
        session.control.check()?;
        pipeline::validate(&m, variant, p, spec["axes"].is_array())
            .with_context(|| format!("请检查「{}」的流程", field(variant, "variant_label")))?;
    }
    let n = matrix.len();
    let mut runs = vec![];
    for (i, variant) in matrix.iter().enumerate() {
        if i > 0 {
            session.control.next_variant()
        }
        let label = field(variant, "variant_label");
        let run = pipeline::execute(dir, p, variant, session, &mut |mut event: Progress| {
            event.progress = (i as f32 + event.progress) / (n as f32);
            event.message = format!("[{}/{n}] {label} · {}", i + 1, event.message);
            emit(event)
        })
        .map_err(|error| unfinished(error, label, runs.len()))?;
        runs.push(run)
    }
    Ok(json!({"experiment":spec,"runs":runs}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_outcomes_preserve_prior_writes_without_reclassifying_a_stop() {
        use crate::outcome::{Committed, Failure, SavedVariants};
        let first = unfinished(anyhow::anyhow!("bad input"), "a", 0);
        assert!(!Failure::from(first).was_committed());
        let later = unfinished(anyhow::anyhow!("missing file"), "c", 2);
        assert_eq!(later.downcast_ref::<SavedVariants>().unwrap().0, 2);
        assert!(Failure::from(later.context("outer")).was_committed());
        let stopped = unfinished(anyhow::Error::new(textflow_compute::Stopped), "b", 1);
        assert!(stopped.is::<textflow_compute::Stopped>() && !stopped.is::<Committed>());
        assert!(stopped.is::<SavedVariants>());
        let late = unfinished(
            anyhow::anyhow!("refresh").context(Committed("saved")),
            "a",
            0,
        );
        assert!(late.is::<Committed>());
        assert!(Failure::from(late).was_committed());
    }

    #[test]
    fn wasm_matrix_checks_inherited_params_without_module_or_builtin_catalog() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let cfg = Config {
            workspace: tmp.path().to_owned(),
            resources: tmp.path().join("absent-resources"),
        };
        let hash = "a".repeat(64);
        let index = store::directory(&cfg.workspace, "wasm-plugins")?.join("index.json");
        let entry = json!({"enabled":true,"sha256":hash,"manifest":{
            "id":"local.test","name":"测试","version":"1.0.0",
            "params":[{"key":"needle","label":"查找词","kind":"text","default":"河"}]
        }});
        store::atomic(&index, &json!([entry]))?;
        let mut m = json!({"workflow_definitions":[{"workflow_id":"flow","name":"测试流程","edges":[],"nodes":[
            {"node_id":"plugin","node_type":format!("wasm_{hash}"),"label":"插件",
                "inputs":[],"outputs":[],"position":{"x":0,"y":0},"ui_state":{},"config":{"needle":"河"}}
        ]}]});
        let spec = json!({"workflow_id":"flow","variant_matrix":[
            {"label":"覆盖","node_overrides":{"plugin":{"needle":"桥"}}},
            {"label":"继承","node_overrides":{}}
        ]});
        assert_eq!(variants(&cfg, &m, &spec)?.len(), 2);
        m["workflow_definitions"][0]["nodes"][0]["config"]["needle"] = "x".repeat(4097).into();
        let err = variants(&cfg, &m, &spec).unwrap_err();
        assert!(format!("{err:#}").contains("继承"));
        assert!(format!("{err:#}").contains("长度限制"));
        store::atomic(&index, &json!([]))?;
        let err = variants(&cfg, &m, &spec).unwrap_err();
        assert!(err.to_string().contains(&hash));
        Ok(())
    }
}
