//! Execute compiled workflows without bringing up an external service.
mod cache;
mod check;
mod execution;
pub use check::{Inspection, Issue, inspect_workflow};
mod history;
mod input;
mod memo;
pub use input::InputPreview;
pub(super) mod outputs;
mod plan;
mod session;
pub(crate) use session::Session;

use super::store;
use crate::{
    model::{Progress, field, rows},
    workflow::Workflow,
};
use anyhow::{Context, Result, ensure};
use plan::Plan;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};
use textflow_kernels::runtime;

/// Older clients can still send a mode. Never reinterpret an explicit
/// request for an unavailable algorithm as permission for a different one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExecutionMode {
    Auto,
    Explicit,
}

pub(super) fn execution_mode(p: &Value) -> Result<ExecutionMode> {
    match p.get("execution_mode") {
        None => Ok(ExecutionMode::Auto),
        Some(value) => match value.as_str() {
            Some("" | "auto") => Ok(ExecutionMode::Auto),
            Some("rust") => Ok(ExecutionMode::Explicit),
            Some("reference" | "compatibility") => anyhow::bail!(
                "此计算模式已停用。请核对旧流程的算法与参数，确认使用原生计算后再运行。"
            ),
            _ => anyhow::bail!("未知计算模式，请检查流程的执行设置。"),
        },
    }
}

fn compile(m: &Value, variant: &Value, p: &Value) -> Result<Plan> {
    let workflow = graph(m, variant)?;
    // Check the exact graph read inside the transaction, including the
    // experiment's workflow, which may differ from the active workflow.
    ensure!(
        execution_mode(p)? == ExecutionMode::Explicit || workflow.native_profile(),
        "旧流程尚未确认使用原生计算，结果可能与旧版不同。请核对算法与参数后确认运行，或另存原生副本。"
    );
    Plan::compile(workflow)
}

fn notify(emit: &mut dyn FnMut(Progress), progress: f32, message: &str, plan: &Plan) {
    let mut states = json!({});
    for n in plan.ordered() {
        let k = n.node_type.as_str();
        let (from, to) = if matches!(k, "corpus_input" | "dictionary_input") {
            (0., 0.23)
        } else if plan::SINKS.contains(&k) {
            (0.70, 0.95)
        } else if plan::VECTORS.contains(&k)
            || plan::COUNTS.contains(&k)
            || plan::extended(k)
            || k == "institution_keyword_analysis"
        {
            (0.46, 0.70)
        } else {
            (0.23, 0.46)
        };
        let status = if progress < from {
            "pending"
        } else if progress >= to {
            "completed"
        } else {
            "running"
        };
        states[&n.node_id] = json!({"status":status});
    }
    emit(Progress {
        progress,
        message: message.into(),
        detail: Some(json!({"node_states":states})),
    });
}

pub(super) fn validate(m: &Value, variant: &Value, p: &Value) -> Result<()> {
    compile(m, variant, p)?;
    Ok(())
}

fn graph(m: &Value, variant: &Value) -> Result<Workflow> {
    let id = variant
        .get("workflow_id")
        .filter(|v| v.is_string())
        .unwrap_or(&m["active_workflow_id"]);
    let workflow = rows(&m["workflow_definitions"])
        .iter()
        .find(|wf| wf["workflow_id"] == *id)
        .context("找不到所选工作流")?;
    let mut graph: Workflow = serde_json::from_value(workflow.clone())?;
    if let Some(overrides) = variant["variant_overrides"]["node_overrides"].as_object() {
        for (id, params) in overrides {
            let node = graph.node_mut(id).context("实验中的节点已不存在")?;
            for (k, v) in params.as_object().context("参数覆盖项需要是对象")? {
                ensure!(!node.bypassed(), "实验节点已停用");
                node.config[k] = v.clone();
            }
        }
    }
    Ok(graph)
}

pub fn execute(
    root: &Path,
    p: &Value,
    variant: &Value,
    session: &mut Session,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let control = session.control.clone();
    let plugin_workspace = session.workspace.clone();
    control.check()?;
    let key = field(p, "project_id");
    let run_id = store::id("run");
    let runs = store::directory(root, "runs")?;
    let final_dir = store::child(&runs, &run_id)?;
    let stage = tempfile::Builder::new()
        .prefix(".active-")
        .tempdir_in(&runs)?;
    let mut published = false;
    let apply = |tx: session::Transaction<'_>| -> Result<Value> {
        let session::Transaction {
            db,
            m,
            rule_cache,
            plugin_cache,
            exports_cache,
            archive,
            saved,
        } = tx;
        let started = store::now()?;
        let clock = Instant::now();
        let mut plan = compile(m, variant, p)?;
        plan.options
            .bind_plugins(|hash| plugin_cache.load(&plugin_workspace, hash))?;
        plan.bind_reviews(m);
        let compile_ms = clock.elapsed().as_secs_f64() * 1000.;
        let wf = &plan.graph;
        if runtime::threads() > 1 && (plan.has("save_png") || plan.has("save_html_report")) {
            runtime::install(|| {
                rayon::spawn(|| {
                    let _ = std::panic::catch_unwind(textflow_files::warm_fonts);
                })
            });
        }
        let workflow_hash = store::digest(&serde_json::to_value(wf)?)?;
        notify(emit, 0.03, "读取工作流范围和规则", &plan);
        control.check()?;
        let read = Instant::now();
        let incremental = p["run_mode"] == "incremental"
            || variant["variant_index"].as_u64().is_some_and(|i| i > 0);
        let mut control = control.clone();
        if plan.options.uses_models() {
            let models = super::models::store(&plugin_workspace)?;
            let inventory = models.inventory()?;
            let mut missing = Vec::new();
            for id in plan.options.required_models() {
                if !inventory
                    .iter()
                    .any(|s| s.id == id && s.state == textflow_models::State::Ready)
                {
                    missing.push(textflow_models::model(id)?.name.as_str());
                }
            }
            ensure!(
                missing.is_empty(),
                "请先到模型中心下载、导入或修复「{}」，然后重新运行。",
                missing.join("」「")
            );
            control = control.with_model_store(models.root().to_owned(), !incremental);
            if let Ok(path) = store::directory(root, "cache")
                .and_then(|dir| store::child(&dir, "vectors-v1.sqlite"))
            {
                control = control.with_vector_cache(path);
            }
        }
        let (rules, rules_reused) = rule_cache.read(db, &plan, incremental)?;
        let dir = stage.path();
        let (scope, query) = input::Scope::read(db, &plan, dir, rules, &control)?;
        let input_ms = read.elapsed().as_secs_f64() * 1000.;
        notify(emit, 0.12, "保存本次请求、参数和规则快照", &plan);
        control.check()?;
        let save = Instant::now();
        let (request, request_reused) = input::snapshot(dir, query, &mut rule_cache.requests)?;
        let dictionary_hash = request.dictionary_hash().to_owned();
        let params = json!({
            "workflow_id": wf.workflow_id, "workflow_name": wf.name,
            "workflow_definition": wf, "workflow_hash": workflow_hash,
            "runtime_profile": {
                "execution_mode": "rust", "version": env!("CARGO_PKG_VERSION"),
                "confirmed_legacy_workflow": !wf.native_profile(),
                "options": plan.options, "dictionary_hash": dictionary_hash,
                "request": "request.json.gz"
            }
        });
        store::atomic(&dir.join("params_snapshot.json"), &params)?;
        let snapshot_ms = save.elapsed().as_secs_f64() * 1000.;

        let previous = rows(&m["run_history"])
            .iter()
            .rev()
            .find(|r| r["workflow_id"] == wf.workflow_id && r["execution_plan"]["mode"] == "rust");
        let previous_id = previous.map(|v| v["run_id"].clone());
        let dictionary_changed =
            previous.is_some_and(|v| v["execution_plan"]["dictionary_hash"] != dictionary_hash);
        let title = field(m, "name");
        let tag = memo::Identity::read(db, key, title, &workflow_hash, &request)?;
        let last = rows(&m["run_history"])
            .last()
            .and_then(|r| r["run_id"].as_str());
        let prior = saved
            .take()
            .filter(|s| incremental && s.matches(&tag, last));
        exports_cache.begin(key, incremental);
        let job = execution::Job {
            root,
            key,
            incremental,
            target: outputs::Delivery {
                dir,
                run: &run_id,
                plan: &plan,
                title,
                cache: exports_cache,
                control: &control,
            },
        };
        let result = job.run(db, request, prior, archive, &mut rule_cache.programs, emit)?;
        let io = result.timings(input_ms, snapshot_ms, rules_reused, request_reused);
        let execution::Completed {
            product,
            cache,
            source,
            ..
        } = result;
        let memo::Product {
            report,
            tables,
            exports,
            comparison,
        } = &product;
        let mut trace = history::trace(&plan, report, &workflow_hash, &dictionary_hash, compile_ms);
        if let Some(id) = &source {
            memo::annotate(&mut trace, id, &plan);
        }
        trace["io"] = io;
        let persist = Instant::now();
        // This is the final cancellable boundary. All files are still staged,
        // the cache is uncommitted, and the v2 transaction can roll back.
        control.publish()?;
        notify(emit, 0.95, "记录节点预览和历史产物", &plan);
        let records = history::Details {
            plan: &plan,
            report,
            tables,
            exports,
            inputs: &scope.sample,
            input_count: scope.count,
            input_ms,
            trace: &trace,
        }
        .node_runs();
        let mut warnings = Vec::new();
        if let Some(cache) = cache {
            if cache.finish().is_err() {
                warnings.push("本次结果已计算，但无法写入下次可复用的预处理缓存。");
            }
        } else if source.is_none() {
            warnings.push("无法打开预处理缓存，本次已完整复算。");
        }
        if report
            .operations
            .values()
            .any(|op| op.details["converged"] == false)
        {
            warnings.push("主题模型达到迭代上限，结果可能尚未收敛，请检查主题数与语料规模。");
        }
        let hits = report.reuse.as_ref().map_or(0, |r| r.hits);
        if incremental && dictionary_changed {
            warnings.push("启用的词表内容已改变，本次重新检查所有文档的规则。");
        }
        let ended = store::now()?;
        let outputs = exports
            .iter()
            .filter(|e| !e.files.is_empty())
            .map(|e| format!("{} × {}", e.format.to_uppercase(), e.files.len()))
            .collect::<Vec<_>>()
            .join("，");
        let log = |time: &str, level: &str, step: &str, message: &str| json!({"timestamp":time,"level":level,"step":step,"message":message});
        let mut logs = vec![log(
            &started,
            "info",
            "system",
            &format!(
                "Rust 原生引擎 · {}。共 {} 个步骤。",
                scope.summary,
                records.len()
            ),
        )];
        if let Some(previous) = &source {
            logs.push(log(&ended,"info","incremental",&format!(
                "输入、工作流和词表与 {previous} 相同，复用该次计算的全库结果。已重新保存快照、历史表和输出文件。")));
        } else if incremental {
            logs.push(log(&ended,"info","incremental",&format!(
                "复用 {hits} 篇文档的预处理结果，重新处理 {} 篇。语料级过滤、统计与模型按当前全部文档重新计算。",
                report.document_count-hits)));
        }
        for row in &records {
            logs.push(log(
                &ended,
                "info",
                field(row, "label"),
                field(row, "output_summary"),
            ));
        }
        for message in &warnings {
            logs.push(log(&ended, "warning", "system", message));
        }
        let outputs = if outputs.is_empty() {
            "仅保存项目内结果".to_string()
        } else {
            outputs
        };
        logs.push(log(
            &ended,
            "info",
            "system",
            &format!("保留 {} 个词项。{}。", report.token_count, outputs),
        ));
        let mode = if incremental { "incremental" } else { "full" };
        let mut incremental_scope = json!({
            "run_mode":mode, "previous_run_id":null, "process_changed_only":false,
            "scope_doc_ids":[], "changed_dictionary_tables":[], "changed_doc_ids":[]
        });
        if incremental {
            incremental_scope["previous_run_id"] = json!(previous_id);
            incremental_scope["reused_documents"] = hits.into();
            incremental_scope["prepared_documents"] = (report.document_count - hits).into();
            incremental_scope["dictionary_changed"] = dictionary_changed.into();
            if let Some(cache) = &report.reuse {
                incremental_scope["changed_doc_ids"] = json!(cache.changed);
            }
        }
        let mut run = json!({
            "run_id":run_id, "project_id":key, "workflow_version":wf.meta.get("version"),
            "workflow_id":wf.workflow_id, "workflow_name":wf.name, "workflow_hash":workflow_hash,
            "dictionary_version":m["dictionary_set"]["version"],
            "started_at":started, "ended_at":ended, "status":"completed",
            "warnings":warnings, "errors":[],
            "params_snapshot_path":format!("runs/{run_id}/params_snapshot.json"),
            "processed_document_count":report.document_count, "run_scope_summary":scope.summary,
            "recipe_id":"standard_analysis", "output_bundle_id":"full_report",
            "output_summary":outputs, "run_mode":mode, "incremental_scope":incremental_scope,
            "dirty_node_ids":[], "invalidated_artifact_count":0,"comparison_snapshot":comparison
        });
        run["logs"] = Value::Array(logs);
        run["node_runs"] = Value::Array(records);
        run["execution_plan"] = trace;
        run["execution_plan"]["input_total"] = scope.total.into();
        run["execution_plan"]["request_path"] = format!("runs/{run_id}/request.json.gz").into();
        if let Some(meta) = variant.as_object() {
            for k in [
                "experiment_id",
                "experiment_name",
                "variant_label",
                "variant_index",
                "variant_overrides",
            ] {
                if let Some(v) = meta.get(k) {
                    run[k] = v.clone();
                }
            }
        }
        history::persist(db, m, &mut run, &plan, tables, exports)?;
        run["ended_at"] = store::now()?.into();
        run["execution_plan"]["io"]["persist_ms"] =
            history::ms(persist.elapsed().as_secs_f64() * 1000.).into();
        run["execution_plan"]["elapsed_ms"] =
            history::ms(clock.elapsed().as_secs_f64() * 1000.).into();
        history::save_logs(dir, &run)?;
        m["run_history"]
            .as_array_mut()
            .context("找不到运行记录")?
            .push(run);
        m["incremental_state"] = json!({});
        ensure!(!final_dir.try_exists()?, "运行编号冲突，请重试");
        fs::rename(dir, &final_dir)?;
        published = true;
        let processed = report.document_count;
        *saved = memo::Saved::remember(tag, &run_id, source, product);
        Ok(json!({
            "run_id":run_id, "project_id":key,
            "processed_document_count":processed, "status":"completed"
        }))
    };
    let reply = session.mutate(root, key, apply);
    if published {
        let _ = stage.keep();
        if let Err(e) = &reply
            && !e.to_string().starts_with("操作已提交")
            && final_dir.canonicalize()?.parent() == Some(runs.canonicalize()?.as_path())
            && final_dir.ends_with(&run_id)
        {
            fs::remove_dir_all(&final_dir)?;
        }
    }
    reply
}
