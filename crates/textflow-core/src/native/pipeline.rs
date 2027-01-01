//! Execute compiled workflows without bringing up an external service.
pub(super) mod attempts;
mod binding;
mod cache;
pub use binding::{BindingReport, NodeBinding};
mod check;
mod execution;
mod finalize;
pub use check::{Inspection, Issue, inspect_workflow};
mod history;
mod input;
mod keyword_scopes;
mod memo;
pub use input::InputPreview;
pub(super) mod outputs;
pub use outputs::preview_voice;
mod plan;
mod recovery;
mod session;
mod target;
pub use target::TargetPreview;
mod views;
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

fn compile(
    m: &Value,
    variant: &Value,
    p: &Value,
    cache: Option<(&mut plan::Compilation, bool)>,
) -> Result<Plan> {
    let workflow = graph(m, variant)?;
    // Check the exact graph read inside the transaction, including the
    // experiment's workflow, which may differ from the active workflow.
    ensure!(
        execution_mode(p)? == ExecutionMode::Explicit || workflow.native_profile(),
        "旧流程尚未确认使用原生计算，结果可能与旧版不同。请核对算法与参数后确认运行，或另存原生副本。"
    );
    if let Some(resume) = p.get("resume") {
        ensure!(
            variant.is_null() && p.get("targets").is_none(),
            "一次只能选择一种局部运行范围"
        );
        let choice =
            serde_json::from_value(resume.clone()).context("请重新选择起始节点与运行记录")?;
        let path = workflow.continuation(&choice, rows(&m["run_history"]))?;
        let hash = workflow.snapshot_hash()?;
        ensure!(
            p["resume_stamp"] == path.stamp()? && p["canvas_hash"] == hash,
            "画布、输入或所选记录已变化，请重新核对接续范围"
        );
        return target::resume(workflow, hash, path);
    }
    if let Some(targets) = p.get("targets") {
        ensure!(
            variant.is_null(),
            "参数实验应使用各自的流程范围，请单独运行目标"
        );
        return target::compile(workflow, targets, p.get("canvas_hash"));
    }
    match cache {
        Some((cache, incremental)) => cache.compile(workflow, incremental),
        None => Plan::compile(workflow),
    }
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

pub(super) fn validate(m: &Value, variant: &Value, p: &Value, grid: bool) -> Result<()> {
    let plan = compile(m, variant, p, None)?;
    if grid {
        plan.graph
            .check_grid(&variant["variant_overrides"], &plan.bindings())?;
    }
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
    if let Some(row) = variant.get("variant_overrides") {
        graph.apply_variant(row)?;
    }
    Ok(graph)
}

/// Optional run constraint. Only the engine can compare the actual enabled
/// rules (including edits that leave the table sizes and names unchanged).
/// Check inside the transaction, before executing or publishing a result.
fn check_dictionary_baseline(manifest: &Value, payload: &Value, hash: &str) -> Result<()> {
    let Some(requested) = payload.get("require_dictionary_from_run") else {
        return Ok(());
    };
    let id = requested
        .as_str()
        .filter(|id| !id.is_empty())
        .context("缺少用来对比的运行编号。")?;
    let baseline = crate::archive::lookup_run(manifest, id)?
        .filter(|r| r["status"] == "completed")
        .context("找不到用来对比的运行记录。本次没有运行。")?;
    ensure!(
        !hash.is_empty()
            && baseline["execution_plan"]["dictionary_hash"] == hash
            && baseline["dictionary_version"] == manifest["dictionary_set"]["version"],
        "词表和第一次运行时不同，本次没有运行。请先恢复原词表再试。"
    );
    Ok(())
}

pub fn execute(
    root: &Path,
    p: &Value,
    variant: &Value,
    session: &mut Session,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let control = session.control.clone().guard_memory();
    let plugin_workspace = session.workspace.clone();
    let key = field(p, "project_id");
    let run_id = store::id("run");
    // This optional local receipt is separate from project publication. A
    // read-only or damaged receipt directory cannot invalidate an analysis.
    let journal = attempts::Journal::begin(&plugin_workspace, key, &run_id, p, variant);
    if let Err(error) = &journal {
        emit(Progress {
            progress: 0.,
            message: format!("本机尝试记录暂不可用 · {error}"),
            detail: None,
        });
    }
    let apply = |tx: session::Transaction<'_>,
                 dir: &Path,
                 failed: &recovery::Failures,
                 emit: &mut dyn FnMut(Progress)|
     -> Result<Value> {
        let session::Transaction {
            db,
            m,
            compilation,
            rule_cache,
            plugin_cache,
            exports_cache,
            archive,
            saved,
        } = tx;
        let started = store::now()?;
        let clock = Instant::now();
        let incremental = p["run_mode"] == "incremental"
            || variant["variant_index"].as_u64().is_some_and(|i| i > 0);
        let whole = failed.is_empty() && p.get("resume").is_none() && p.get("targets").is_none();
        let mut plan = compile(
            m,
            variant,
            p,
            whole.then_some((&mut *compilation, incremental)),
        )?
        .bind_ready(db, &plugin_workspace, plugin_cache, failed)?;
        plan.bind_project_inputs(m, &plugin_workspace, key);
        plan.verify_resume(db)?;
        if plan.table_only() {
            *saved = None;
            let title = field(m, "name").to_owned();
            exports_cache.begin(key, incremental);
            return views::run(
                views::Checkpoints::new(root, &run_id, incremental, true),
                db,
                m,
                &outputs::Delivery {
                    dir,
                    run: &run_id,
                    plan: &plan,
                    title: &title,
                    scope: "数据表工作流",
                    cache: exports_cache,
                    control: &control,
                },
                archive,
                variant,
                emit,
            );
        }
        if !plan.prerequisites.required.is_empty() {
            notify(emit, 0.02, "核对外部表、历史选集和词集合", &plan);
            views::prepare(
                &mut plan,
                db,
                &control,
                views::Checkpoints::new(root, &run_id, incremental, true),
            )?;
        }
        let compile_ms = clock.elapsed().as_secs_f64() * 1000.;
        let (workflow_hash, execution_hash) = compilation.hashes(&plan.graph)?;
        notify(emit, 0.03, "读取工作流范围和规则", &plan);
        control.check()?;
        let read = Instant::now();
        let mut control = control.clone();
        if plan.ordered().any(|n| n.node_type == "save_wav") {
            let store = super::models::store(&plugin_workspace)?;
            control = control.with_model_store(store.root().to_owned(), !incremental);
        }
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
        control.check()?;
        outputs::prefetch_fonts(&plan, &control)?;
        let (rules, rules_reused) = rule_cache.read(db, &mut plan, incremental, &control)?;
        let wf = &plan.graph;
        let (scope, query) = input::Scope::read(db, &plan, dir, rules, &control)?;
        let decision = control.admission(&query)?;
        // An incremental hit never loads model weights or builds an index.
        // Allow a cheap identity check even if cold execution would not fit.
        // Only the exact transaction, request and previous run may then
        // reuse results. A miss still has to pass normal admission.
        let candidate = saved.as_deref().filter(|_| incremental);
        let probe = candidate
            .filter(|_| decision.mode == crate::resources::Mode::Blocked)
            .map(|prior| prior.forecast(&decision).decide(decision.budget));
        let snapshot_gate = probe.as_ref().unwrap_or(&decision);
        if candidate.is_none() || snapshot_gate.mode == crate::resources::Mode::Blocked {
            emit(Progress::admission(0.11, snapshot_gate));
        }
        snapshot_gate.ensure_allowed()?;
        let input_ms = read.elapsed().as_secs_f64() * 1000.;
        notify(emit, 0.12, "保存本次请求、参数和规则快照", &plan);
        control.check()?;
        let save = Instant::now();
        let (request, request_reused) =
            snapshot_gate.run(|| input::snapshot(dir, query, &mut rule_cache.requests))?;
        let dictionary_hash = request.dictionary_hash().to_owned();
        check_dictionary_baseline(m, p, &dictionary_hash)?;
        let request_ms = save.elapsed().as_secs_f64() * 1000.;
        let write_parameters = || -> Result<f64> {
            let start = Instant::now();
            let mut params = json!({
                "workflow_id": wf.workflow_id, "workflow_name": wf.name,
                "workflow_definition": wf, "workflow_hash": workflow_hash,
                "runtime_profile": {
                    "execution_mode": "rust", "version": env!("CARGO_PKG_VERSION"),
                    "confirmed_legacy_workflow": !wf.native_profile(),
                    "options": plan.options, "derived_steps":plan.after, "dictionary_hash": dictionary_hash,
                    "request": "request.json.gz"
                }
            });
            plan.snapshot_scope(&mut params);
            store::atomic(&dir.join("params_snapshot.json"), &params)?;
            Ok(start.elapsed().as_secs_f64() * 1000.)
        };

        let previous = rows(&m["run_history"])
            .iter()
            .rev()
            .find(|r| r["workflow_id"] == wf.workflow_id && r["execution_plan"]["mode"] == "rust");
        let previous_id = previous.map(|v| v["run_id"].clone());
        let dictionary_changed =
            previous.is_some_and(|v| v["execution_plan"]["dictionary_hash"] != dictionary_hash);
        let title = field(m, "name");
        let tag = memo::Identity::read(db, key, title, &execution_hash, &request)?;
        let last = rows(&m["run_history"])
            .last()
            .and_then(|r| r["run_id"].as_str());
        let prior = saved.take().filter(|s| {
            incremental
                && s.matches(&tag, last)
                && !plan.has("table_input")
                && plan.after.is_empty()
                && memo::Analysis::safe(&plan)
        });
        exports_cache.begin(key, incremental);
        let job = execution::Job {
            root,
            key,
            incremental,
            forecast: &decision,
            target: outputs::Delivery {
                dir,
                run: &run_id,
                plan: &plan,
                title,
                scope: &scope.summary,
                cache: exports_cache,
                control: &control,
            },
        };
        // A complete hit reissues files into disjoint paths in the same
        // private stage. The connection and callbacks stay on the owning
        // thread. Join the snapshot writer before any publication or retry.
        let overlap = prior.is_some() && !decision.tight() && decision.estimate.threads > 1;
        let run = || {
            job.run(db, request, prior, archive, rule_cache, emit)
                .map_err(|e| plan.identify(e))
        };
        let (result, params_ms) = std::thread::scope(|scope| -> Result<_> {
            if overlap
                && let Ok(writer) = std::thread::Builder::new()
                    .name("textflow-snapshot".into())
                    .spawn_scoped(scope, write_parameters)
            {
                let result = run();
                let ms = writer
                    .join()
                    .map_err(|_| anyhow::anyhow!("参数快照写入中断"))??;
                return Ok((result?, ms));
            }
            let ms = write_parameters()?;
            Ok((run()?, ms))
        })?;
        let snapshot_ms = request_ms + params_ms;
        let io = result.timings(input_ms, snapshot_ms, rules_reused, request_reused);
        let execution::Completed {
            mut product,
            cache,
            source,
            analysis_source,
            ..
        } = result;
        let memo::Product {
            report,
            problems,
            tables,
            exports,
            comparison,
            report_notes,
            keyword_previews,
        } = &product;
        let mut trace = history::trace(&plan, report, &workflow_hash, &dictionary_hash, compile_ms);
        if whole && plan.partial.is_none() {
            trace["compilation"] = compilation.receipt();
        }
        trace["execution_hash"] = json!(execution_hash);
        trace["corpus_sha256"] = json!(scope.corpus_sha256);
        trace["project_name"] = json!(title);
        trace["report_notes"] = json!(report_notes);
        trace["token_count"] = json!(report.token_count);
        trace["enabled_rules"] = json!(report.enabled_rules);
        // A memoized product keeps its original benchmark. Today's budget
        // and scheduling decision belong to this run, never to that cache.
        let decision = report.resources.as_ref().unwrap_or(&decision);
        trace["resources"] = json!(decision);
        trace["workers"] = decision.estimate.threads.into();
        super::concordance::prefixes::save(dir, report, &mut trace)?;
        if let Some(id) = &source {
            memo::annotate(&mut trace, id, &plan);
        } else if let Some(id) = &analysis_source {
            trace["analysis_reuse_source"] = id.clone().into();
            trace["shared_inputs"] = json!({});
            trace["groups"] = json!([]);
            for n in plan
                .ordered()
                .filter(|n| memo::analysis(&n.node_type) && !plan.post(n))
            {
                trace["analysis_checkpoints"][&n.node_id] = id.clone().into();
            }
        }
        if source.is_none() && analysis_source.is_none() && !report.checkpoints.is_empty() {
            for n in plan.ordered() {
                let k = if plan.stream_of(n) == 1 && plan.pass(n) == 1 {
                    n.node_type.clone()
                } else {
                    format!("@{}", n.node_id)
                };
                if let Some(run_id) = report.checkpoints.get(&k) {
                    trace["analysis_checkpoints"][&n.node_id] = run_id.clone().into();
                }
            }
            trace["groups"] = json!([]);
        }
        trace["io"] = io;
        let persist = Instant::now();
        // Resolve manual cancellation before entering the save phase. The
        // system reserve is still checked separately before SQLite commits.
        control.publish()?;
        notify(emit, 0.95, "记录节点预览和历史产物", &plan);
        let records = history::Details {
            keyword_previews,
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
        } else if source.is_none() && analysis_source.is_none() {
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
        logs.push(log(&started, "info", "内存检查", &decision.summary()));
        if let Some(previous) = &source {
            logs.push(log(&ended,"info","incremental",&format!(
                "输入、工作流和词表与 {previous} 相同，复用该次计算的全库结果。已重新保存快照、历史表和输出文件。")));
        } else if let Some(previous) = &analysis_source {
            logs.push(log(&ended,"info","incremental",&format!(
                "计算输入和分析参数与 {previous} 完全一致，复用该次分析。已逐项核对下游表格、图表和文件设置。")));
        } else if incremental {
            logs.push(log(&ended,"info","incremental",&format!(
                "复用 {hits} 篇文档的预处理结果，重新处理 {} 篇。语料级筛选已按当前全部文档核对。各分析分支的复用依据见节点记录。",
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
        let reply = finalize::RunRecord {
            plan: &plan,
            dir,
            tables,
            exports,
            problems,
            variant,
            clock,
            saving: persist,
        }
        .stage(db, m, run, || control.check_memory_now())?;
        if source.is_none() {
            rule_cache.analysis = memo::Analysis::retain(
                &plan,
                &mut product.report,
                analysis_source.as_deref().unwrap_or(&run_id),
            );
        }
        *saved = memo::Saved::remember(tag, &run_id, source, product);
        Ok(reply)
    };
    let mut failed = recovery::Failures::new();
    let result = loop {
        let result = control.check().and_then(|()| {
            stage_run(
                root,
                key,
                &run_id,
                session,
                |tx, dir| apply(tx, dir, &failed, emit),
                || control.check_memory_now(),
            )
        });
        // Only replay unpublished, disposable stages, and only when we
        // can remove at least one additional, exactly identified consumer.
        if let Err(error) = &result
            && !error.is::<crate::outcome::Committed>()
            && let Some(fault) = error.downcast_ref::<recovery::Isolated>()
        {
            if let Err(stop) = control.check_memory_now() {
                break Err(stop);
            }
            let count = failed.len();
            failed.extend(fault.0.clone());
            if failed.len() != count {
                emit(Progress {
                    progress: 0.,
                    message: "有步骤失败，正在核对可独立完成的分支".into(),
                    detail: None,
                });
                continue;
            }
        }
        break result;
    };
    if let (Err(error), Ok(record)) = (&result, journal)
        && !error.is::<crate::outcome::Committed>()
    {
        // Keep the actual failure if writing an auxiliary receipt fails.
        let _ = record.reject(error, control.is_stopping());
    }
    result
}

/// Both a fresh computation and an exact cache hit publish their files
/// through this transaction. The run directory must already exist before
/// the manifest can point to it, so undo its rename on a late rejection.
fn stage_run<T>(
    root: &Path,
    key: &str,
    run_id: &str,
    session: &mut Session,
    apply: impl FnOnce(session::Transaction<'_>, &Path) -> Result<T>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<T> {
    let runs = store::directory(root, "runs")?;
    let final_dir = store::child(&runs, run_id)?;
    let stage = tempfile::Builder::new()
        .prefix(".active-")
        .tempdir_in(&runs)?;
    let mut published = false;
    let reply = session.mutate_checked(
        root,
        key,
        |tx| {
            let value = apply(tx, stage.path())?;
            ensure!(!final_dir.try_exists()?, "运行编号冲突，请重试");
            fs::rename(stage.path(), &final_dir)?;
            published = true;
            Ok(value)
        },
        before_commit,
    );
    if published {
        let _ = stage.keep();
        if let Err(e) = &reply
            && !e.is::<crate::outcome::Committed>()
            && final_dir.canonicalize()?.parent() == Some(runs.canonicalize()?.as_path())
            && final_dir.ends_with(run_id)
        {
            fs::remove_dir_all(&final_dir)?;
        }
    }
    reply
}

#[cfg(test)]
mod publication {
    use super::*;
    use rusqlite::Connection;
    use textflow_compute::RunControl;

    #[test]
    fn optional_dictionary_constraint_requires_the_exact_completed_snapshot() {
        let mut manifest = json!({"dictionary_set":{"version":"1"},
            "run_history":[{"run_id":"earlier","status":"completed","dictionary_version":"1",
               "execution_plan":{"dictionary_hash":"first"}}]});
        let requested = json!({"require_dictionary_from_run":"earlier"});
        assert!(check_dictionary_baseline(&manifest, &requested, "first").is_ok());
        assert!(check_dictionary_baseline(&manifest, &requested, "second").is_err());
        assert!(check_dictionary_baseline(&manifest, &json!({}), "second").is_ok());
        assert!(
            check_dictionary_baseline(
                &manifest,
                &json!({"require_dictionary_from_run":""}),
                "first"
            )
            .is_err()
        );
        manifest["run_history"][0]["status"] = "failed".into();
        assert!(check_dictionary_baseline(&manifest, &requested, "first").is_err());
    }

    #[test]
    fn late_reserve_rejection_rolls_back_files_index_and_history_but_committed_files_survive()
    -> Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path().join("projects/sample.tfproj");
        let runs = root.join("runs");
        fs::create_dir_all(runs.join("old"))?;
        fs::write(runs.join("old/out.csv"), "old")?;
        let db = Connection::open(root.join("project.db"))?;
        db.execute_batch(
            "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
            CREATE TABLE corpus_documents(id TEXT);
            CREATE TABLE result_tables(result_key TEXT PRIMARY KEY, payload TEXT);
            INSERT INTO result_tables VALUES('frequency_table','old');
            CREATE TABLE artifacts(run_id TEXT);
            INSERT INTO artifacts VALUES('old');",
        )?;
        let path = root.join("project.json");
        store::atomic(
            &path,
            &json!({
                "id":"sample","schema_version":"2.0.0","updated_at":"then",
                "workflow_definitions":[],"run_history":[{"run_id":"old"}],
                "dictionary_set":{"storage":"project.db"},"results":{"storage":"project.db"},"corpus_views":[]
            }),
        )?;
        let original = fs::read(&path)?;
        let mut session = Session::default();
        let write = |tx: session::Transaction<'_>, dir: &Path| -> Result<()> {
            tx.db
                .execute("UPDATE result_tables SET payload='new'", [])?;
            tx.db.execute("INSERT INTO artifacts VALUES('new')", [])?;
            tx.m["run_history"]
                .as_array_mut()
                .unwrap()
                .push(json!({"run_id":"new"}));
            fs::write(dir.join("out.csv"), "new")?;
            Ok(())
        };
        let current = || {
            db.query_row("SELECT payload FROM result_tables", [], |r| {
                r.get::<_, String>(0)
            })
        };
        let count = || db.query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get::<_, i64>(0));

        // Close the manual stop window, then simulate a reserve violation
        // without consuming actual host memory or changing process settings.
        let control = RunControl::watched();
        control.start();
        control.publish()?;
        assert!(!control.request_stop());
        let reserve = if crate::resources::memory().is_some() {
            u64::MAX / crate::resources::MIB
        } else {
            0
        };
        let low = control
            .with_memory_reserve_mib(Some(reserve))
            .guard_memory();
        let error = stage_run(&root, "sample", "new", &mut session, write, || {
            assert_eq!(fs::read_to_string(runs.join("new/out.csv"))?, "new");
            low.check_memory_now()
        })
        .unwrap_err();
        assert!(error.to_string().contains("预留"), "{error:#}");
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(current()?, "old");
        assert_eq!(count()?, 1);
        assert_eq!(fs::read_dir(&runs)?.count(), 1);
        assert_eq!(fs::read_to_string(runs.join("old/out.csv"))?, "old");
        assert!(!store::recover(&root)?);

        // Even misleading diagnostic text before commit must roll back the
        // staged files, tables and pending journal.
        let failure = stage_run(&root, "sample", "new", &mut session, write, || {
            anyhow::bail!("操作已提交？仍在提交前检查")
        })
        .unwrap_err();
        assert!(!failure.is::<crate::outcome::Committed>());
        assert!(!runs.join("new").exists());
        assert_eq!(current()?, "old");
        assert_eq!(count()?, 1);
        assert!(!store::recover(&root)?);

        // An unrelated manifest failure after commit must leave the new
        // files and the recovery journal intact, including on a retry.
        fs::write(root.join("metadata"), "occupied")?;
        let error = stage_run(&root, "sample", "new", &mut session, write, || Ok(())).unwrap_err();
        assert!(error.is::<crate::outcome::Committed>(), "{error:#}");
        let failure = crate::engine::Failure::from(error.context("saving a run"));
        assert!(failure.was_committed());
        assert_eq!(current()?, "new");
        assert_eq!(count()?, 2);
        assert_eq!(fs::read_to_string(runs.join("new/out.csv"))?, "new");
        fs::rename(root.join("metadata"), root.join("moved"))?;
        assert!(store::recover(&root)?);
        assert!(!store::recover(&root)?);
        let m: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(m["run_history"][1]["run_id"], "new");
        Ok(())
    }
}
