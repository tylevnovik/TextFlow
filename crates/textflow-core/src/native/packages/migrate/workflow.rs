use crate::{
    inspect_workflow,
    model::{field, rows},
    repository::file,
    workflow::Workflow,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

pub(super) fn convert(
    dir: &Path,
    old: &mut Value,
    m: &mut Value,
    defaults: Value,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let legacy = old["workflow_definitions"].is_null() || old["workflow_definitions"] == json!([]);
    if legacy {
        m["workflow_definitions"] = defaults;
        let path = dir.join("pipelines/default_pipeline.json");
        let pipeline = if old["pipeline"].is_object() {
            old["pipeline"].take()
        } else if path.try_exists()? {
            file(&path)?
        } else {
            Value::Null
        };
        if pipeline.is_object() {
            linear(&pipeline, &mut m["workflow_definitions"][0])?;
            warnings.push(
                "旧版线性流程已按步骤和可识别参数转换为节点图，请核对执行范围及导出选项。".into(),
            );
        } else {
            warnings.push("原项目未提供流程，副本采用当前默认工作流。".into());
        }
    } else {
        m["workflow_definitions"] = old["workflow_definitions"].take();
        m["active_workflow_id"] = old["active_workflow_id"].take();
    }
    let mut ids = HashSet::new();
    let mut already_native = true;
    let mut auto = false;
    for wf in m["workflow_definitions"]
        .as_array_mut()
        .context("旧项目的工作流列表格式有误")?
    {
        ensure!(
            wf.is_object() && (wf["meta"].is_null() || wf["meta"].is_object()),
            "旧工作流结构无效"
        );
        let legacy_defaults = legacy || wf["meta"]["execution_profile"] != "rust-v1";
        already_native &= !legacy_defaults;
        wf["meta"]["execution_profile"] = "rust-v1".into();
        for node in wf["nodes"].as_array_mut().context("旧工作流缺少节点列表")? {
            ensure!(node.is_object(), "旧工作流节点结构无效");
            for (key, default) in [
                ("ui_state", json!({})),
                ("config", json!({})),
                ("position", json!({"x":0,"y":0})),
            ] {
                if node[key].is_null() {
                    node[key] = default;
                }
            }
            if legacy_defaults
                && node["node_type"] == "keyword_extraction"
                && node["config"].is_object()
                && (node["config"]["keyword_method"].is_null()
                    || node["config"]["keyword_method"] == "engine")
            {
                node["config"]["keyword_method"] = "auto".into();
                auto = true;
            }
        }
        let graph: Workflow =
            serde_json::from_value(wf.clone()).context("旧工作流节点或端口无法读取")?;
        ensure!(
            !graph.workflow_id.is_empty() && ids.insert(graph.workflow_id.clone()),
            "工作流编号缺失或重复"
        );
        for node in graph.nodes.iter().filter(|n| n.early_analysis_input()) {
            let note = if node.node_type == "institution_topic_analysis" {
                "保留旧版词项输入 token_corpus_in，直接用上游全部词项拟合主题，平行的关键词聚类不会缩减词表。要改用聚类输入，请在流程副本中重新添加机构主题分析。"
            } else {
                "保留旧版关键词表输入 keyword_table_in。聚类使用词项矩阵，提取的前 K 个关键词不限定聚类词表。要明确限制词表，请在流程副本中连接特征词筛选和新版关键词聚类。"
            };
            warnings.push(format!(
                "工作流「{}」的「{}」{}",
                graph.name, node.label, note
            ));
        }
        if let Err(issue) = inspect_workflow(&graph) {
            warnings.push(format!(
                "工作流「{}」已保留，运行前需调整。{}",
                graph.name, issue.message
            ));
        }
    }
    if !ids.contains(field(m, "active_workflow_id")) {
        let id = m["workflow_definitions"][0]["workflow_id"].clone();
        ensure!(id.is_string(), "项目没有可用的工作流");
        m["active_workflow_id"] = id;
        warnings.push("原活动工作流编号缺失，已选用首个工作流。".into());
    }
    if !already_native {
        warnings.push("副本使用 Rust 引擎。分词、正则、关键词、聚类、主题模型和网络分析的结果可能与旧版不同。历史运行保留原始结果，不会自动重算。".into());
    }
    if auto {
        warnings.push("旧版默认关键词算法已映射为自动选择（YAKE / TF-IDF）。".into());
    }
    Ok(())
}

fn linear(pipeline: &Value, wf: &mut Value) -> Result<()> {
    if !field(pipeline, "name").is_empty() {
        wf["name"] = pipeline["name"].clone();
    }
    let enabled = |key: &str| {
        !pipeline["enabled_steps"].is_array()
            || rows(&pipeline["enabled_steps"])
                .iter()
                .any(|step| step == key)
    };
    for node in wf["nodes"].as_array_mut().context("模板缺少节点")? {
        let (step, section) = match field(node, "node_type") {
            "corpus_input" => ("ingestion", "run_scope"),
            "dictionary_input" => ("ingestion", "dictionary"),
            "clean_text" => ("cleaning", "cleaning"),
            "normalize_text" => ("normalization", "normalization"),
            "tokenize" => ("tokenization", "tokenization"),
            "apply_dictionary_rules" => ("dictionary_application", "dictionary"),
            "filter_terms" => ("filtering", "filtering"),
            kind if kind.starts_with("save_") => ("export", "export"),
            _ => ("analysis", "analysis"),
        };
        let dictionary = node["node_type"] == "dictionary_input";
        let keyword = node["node_type"] == "keyword_extraction";
        let config = node["config"].as_object_mut().context("模板节点参数无效")?;
        for (key, value) in config.iter_mut() {
            if let Some(v) = pipeline[section].get(key) {
                *value = v.clone();
            }
            if dictionary {
                for section in ["normalization", "tokenization"] {
                    if let Some(v) = pipeline[section].get(key) {
                        *value = v.clone();
                    }
                }
            }
        }
        if keyword && pipeline["analysis"]["keyword_method"].is_string() {
            config.insert(
                "keyword_method".to_owned(),
                pipeline["analysis"]["keyword_method"].clone(),
            );
        }
        if step != "ingestion" && (!enabled(step) || step == "export" && !enabled("analysis")) {
            node["ui_state"]["bypassed"] = true.into();
        }
    }
    Ok(())
}
