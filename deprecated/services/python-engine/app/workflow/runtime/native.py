from __future__ import annotations

from pathlib import Path
from time import perf_counter
from typing import Any

from ...storage.artifacts import write_artifact
from ...storage.run_diff import comparison_snapshot
from ...domain.common import utc_now_iso
from .plan import compile_workflow
from ..nodes.clean_text import replay_cleaned
from .dispatch import dispatch_plan
from .incremental import (
    build_dependency_index,
    compute_dirty_node_ids,
    detect_changed_doc_ids,
    invalidate_artifacts_for_dirty_nodes,
    select_incremental_scope,
    update_incremental_state,
)
from ..registry import build_node_registry
from ...reporting import result_bundle_table_entries, write_run_outputs

# Imports from restructured submodules
from .context import (
    NodeExecutionState,
    PreparedNodeExecution,
    ExecutedNodeResult,
    WorkflowExecutionContext,
    _copy_corpus_rows,
    _summarize_runtime_outputs,
)
from .previews import _preview_runtime_outputs
from .cache import (
    _write_cache_payload,
    _hash_port_value,
)
from .artifacts import (
    _export_selection_from_active_graph,
    _result_bundle_binding_map,
    _artifact_kind_for_result_value,
    _explicit_artifact_output_bindings,
    _audit_requested,
    _artifact_step_for_node,
)
from .scheduler import (
    dag_parallel_worker_count,
    supports_native_execution,
)
from .support import (
    build_artifact_handle,
    build_run_params_snapshot,
    build_run_record,
    describe_output_bundle,
    describe_run_scope,
    notify_progress,
    select_active_workflow,
    update_log,
    workflow_runtime_profile,
)

def _execute_prepared_node(
    context: WorkflowExecutionContext,
    prepared: PreparedNodeExecution,
    started_at: str,
    start_clock: float,
    precomputed: dict[str, Any] | None = None,
) -> ExecutedNodeResult:
    try:
        from .previews import _json_ready
        if prepared.cached is not None:
            outputs, output_hashes, cache_path = prepared.cached
            if prepared.step.text_cleaning:
                current = replay_cleaned(context, prepared.node, prepared.input_payload["corpus_in"], outputs["clean_corpus"])
                outputs = {"clean_corpus": current}
                output_hashes = {"clean_corpus": _hash_port_value("CleanCorpus", current)}
            state = NodeExecutionState(
                outputs=outputs,
                output_hashes=output_hashes,
                cache_hit=True,
                cache_key=prepared.cache_key,
                cache_path=cache_path,
            )
            return ExecutedNodeResult(prepared=prepared, state=state, started_at=started_at, start_clock=start_clock)

        outputs = precomputed if precomputed is not None else prepared.executor(context, prepared.node, prepared.input_payload)
        if not isinstance(outputs, dict):
            outputs = {}
        # The bound dictionary snapshot and Rust tables already contain plain
        # JSON scalars. Rewalking them at every preview used to dominate warm runs.
        if prepared.step.dictionary_source:
            normalized_outputs = outputs
            output_hashes = {"dictionary_set": context.dictionary_digest or ""}
        else:
            normalized_outputs = outputs if precomputed is not None else _json_ready(outputs)
            output_hashes = {
                str(port_id): _hash_port_value(prepared.step.output_types.get(str(port_id), ""), value)
                for port_id, value in normalized_outputs.items()
            }
        cache_values = normalized_outputs
        if prepared.step.text_cleaning:
            changes = context.shared["clean_changes"].pop(prepared.node_id)
            cache_values = {"clean_corpus": changes}
        cache_path = (
            _write_cache_payload(context.project_dir, prepared.node_id, prepared.cache_key, cache_values, output_hashes)
            if prepared.cache_key
            else None
        )
        state = NodeExecutionState(
            outputs=normalized_outputs,
            output_hashes=output_hashes,
            cache_hit=False,
            cache_key=prepared.cache_key,
            cache_path=cache_path,
        )
        return ExecutedNodeResult(prepared=prepared, state=state, started_at=started_at, start_clock=start_clock)
    except Exception as error:  # pragma: no cover - exercised through integration tests
        failed_state = NodeExecutionState(
            outputs={},
            output_hashes={},
            cache_hit=False,
            cache_key=prepared.cache_key,
            cache_path=None,
        )
        return ExecutedNodeResult(
            prepared=prepared,
            state=failed_state,
            started_at=started_at,
            start_clock=start_clock,
            error=error,
        )


def _record_completed_node(
    context: WorkflowExecutionContext,
    logs: list[dict[str, Any]],
    node_states: dict[str, NodeExecutionState],
    executed: ExecutedNodeResult,
) -> None:
    prepared = executed.prepared
    state = executed.state
    node_states[prepared.node_id] = state

    CORPUS_PORT_TYPES = {
        "CorpusTable",
        "ProjectCorpus",
        "ScopedCorpus",
        "CleanCorpus",
        "NormalizedCorpus",
        "TokenCorpus",
        "FilteredTokenCorpus",
    }

    for output_port in prepared.node.get("outputs", []):
        if not isinstance(output_port, dict):
            continue
        port_id = str(output_port.get("port_id") or "")
        port_type = str(output_port.get("port_type") or "")
        value = state.outputs.get(port_id)
        if port_type in CORPUS_PORT_TYPES:
            context.sync_corpus(value)
            if port_type == "FilteredTokenCorpus":
                context.set_shared_value("filtered_corpus", value)
            elif port_type == "TokenCorpus":
                context.set_shared_value("token_corpus", value)
            elif port_type == "NormalizedCorpus":
                context.set_shared_value("normalized_corpus", value)
            elif port_type == "CleanCorpus":
                context.set_shared_value("clean_corpus", value)
            else:
                context.set_shared_value("scoped_corpus", value)

    for output_port_id, result_key in prepared.step.results:
        rows = state.outputs.get(output_port_id) or []
        if result_key == "audit_table":
            context.add_audits(rows)
        else:
            context.result_bundle[result_key] = rows

    ended_at = utc_now_iso()
    output_summary, sample_outputs = _summarize_runtime_outputs(state.outputs)
    output_previews = _preview_runtime_outputs(state.outputs)
    context.node_runs.append(
        {
            "node_id": prepared.node_id,
            "node_type": prepared.node_type,
            "label": str(prepared.node.get("label") or prepared.node_type),
            "status": "cached" if state.cache_hit else "completed",
            "started_at": executed.started_at,
            "ended_at": ended_at,
            "duration_ms": executed.duration_ms,
            "cache_hit": state.cache_hit,
            "cache_key": state.cache_key,
            "cache_path": state.cache_path,
            "output_ports": list(state.outputs.keys()),
            "output_summary": output_summary,
            "sample_outputs": sample_outputs,
            "output_previews": output_previews,
        }
    )
    context.finish_node(
        prepared.node,
        node_index=prepared.node_index,
        state=state,
        started_at=executed.started_at,
        start_clock=executed.start_clock,
        status="cached" if state.cache_hit else "completed",
        output_details=(output_summary, sample_outputs, output_previews),
        elapsed_ms=executed.duration_ms,
    )
    update_log(
        logs,
        _artifact_step_for_node(prepared.definition),
        f"节点 {prepared.node.get('label') or prepared.node_type} 已{'命中缓存' if state.cache_hit else '执行完成'}。",
    )


def _record_failed_node(context: WorkflowExecutionContext, executed: ExecutedNodeResult) -> None:
    prepared = executed.prepared
    context.finish_node(
        prepared.node,
        node_index=prepared.node_index,
        state=executed.state,
        started_at=executed.started_at,
        start_clock=executed.start_clock,
        status="failed",
        error=str(executed.error) if executed.error is not None else "节点执行失败",
    )


def run_project_workflow_native(
    project_dir: Path,
    manifest: dict[str, Any],
    corpus: list[dict[str, Any]],
    progress_callback: Any = None,
    run_options: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], list[dict[str, Any]], dict[str, Any]]:
    project_corpus = _copy_corpus_rows(corpus)
    run_options_payload = dict(run_options or {})
    if str(run_options_payload.get("run_mode") or "").lower() == "incremental" and not run_options_payload.get("changed_doc_ids"):
        detected_doc_ids = detect_changed_doc_ids(manifest, project_corpus)
        if detected_doc_ids:
            run_options_payload["changed_doc_ids"] = detected_doc_ids
    incremental_scope = select_incremental_scope(manifest, run_options_payload)
    scope_doc_ids = set(incremental_scope.get("scope_doc_ids", []))
    full_corpus = [
        item
        for item in project_corpus
        if not scope_doc_ids or str(item.get("doc_id") or item.get("id") or "") in scope_doc_ids
    ]
    logs: list[dict[str, Any]] = []
    warnings: list[str] = []
    errors: list[str] = []
    registry = build_node_registry()
    active_workflow = select_active_workflow(manifest)
    runtime_profile = workflow_runtime_profile(active_workflow)

    compile_start = perf_counter()
    plan = compile_workflow(active_workflow, registry, run_options_payload)
    trace = plan.trace()
    trace["compile_ms"] = round((perf_counter() - compile_start) * 1000, 3)
    execution_order = plan.order
    definition_map = registry.definitions_by_type
    export_selection = plan.exports
    dirty_node_ids = (
        compute_dirty_node_ids(active_workflow, incremental_scope, build_dependency_index(active_workflow))
        if incremental_scope.get("run_mode") == "incremental"
        else set()
    )

    preliminary_scope = describe_run_scope(runtime_profile["run_scope"], len(full_corpus), len(full_corpus))
    run_record = build_run_record(
        manifest,
        logs,
        warnings,
        errors,
        len(full_corpus),
        preliminary_scope,
        runtime_profile["recipe_id"],
        runtime_profile["output_bundle_id"],
        describe_output_bundle(runtime_profile.get("export") or {}),
        active_workflow,
    )
    run_record["run_mode"] = incremental_scope["run_mode"]
    run_record["incremental_scope"] = incremental_scope
    run_record["dirty_node_ids"] = sorted(dirty_node_ids)
    total_nodes = max(len(execution_order), 1)
    context = WorkflowExecutionContext(
        project_dir=project_dir,
        manifest=manifest,
        workflow_definition=active_workflow,
        runtime_profile=runtime_profile,
        full_corpus=full_corpus,
        logs=logs,
        warnings=warnings,
        errors=errors,
        run_id=run_record["run_id"],
        progress_callback=progress_callback,
        total_nodes=total_nodes,
        audit_enabled=_audit_requested(export_selection),
    )

    run_record["execution_plan"] = trace
    update_log(logs, "system", f"本次执行节点：{', '.join(str(node.get('label') or node.get('node_type')) for node in execution_order)}")
    dag_workers = dag_parallel_worker_count(execution_order, definition_map)
    if dag_workers > 1:
        update_log(logs, "system", f"原生 DAG 调度已启用并行执行，最多 {dag_workers} 个节点工作线程。")
    else:
        update_log(logs, "system", "原生 DAG 调度当前以串行模式执行节点。")
    context.emit_runtime_progress(0.08, "正在准备原生 DAG 执行", stage="preparing", detail="正在准备原生 DAG 执行", force=True)
    notify_progress(progress_callback, 0.08, "正在准备原生 DAG 执行")

    node_states = dispatch_plan(
        context, plan, trace, dirty_node_ids, dag_workers, _execute_prepared_node,
        _record_completed_node, _record_failed_node,
    )

    selected_analysis_outputs = [
        str(node.get("label") or node.get("node_type") or "")
        for node in execution_order
        if str(((definition_map.get(str(node.get("node_type") or "")) or {}).get("category") or "")) == "analysis"
    ]
    if selected_analysis_outputs:
        update_log(logs, "analysis", f"已按节点选择生成分析结果：{', '.join(selected_analysis_outputs)}。")
    else:
        update_log(logs, "analysis", "分析步骤已禁用，未生成分析结果。")

    scoped_corpus = context.shared.get("scoped_corpus")
    if not isinstance(scoped_corpus, list):
        scoped_corpus = full_corpus
    run_scope = runtime_profile.get("run_scope") or {}
    run_record["processed_document_count"] = len(scoped_corpus)
    run_record["run_scope_summary"] = context.shared.get("run_scope_summary") or describe_run_scope(run_scope, len(full_corpus), len(scoped_corpus))
    run_record["output_summary"] = describe_output_bundle(runtime_profile.get("export") or {})
    run_record["status"] = "completed" if not errors else "failed"
    run_record["ended_at"] = utc_now_iso()
    run_record["node_runs"] = context.node_runs

    export_enabled = "export" in set(runtime_profile.get("enabled_steps") or [])
    export_message = (
        "正在写出原生 DAG 运行快照与导出文件"
        if export_enabled
        else "导出步骤已禁用，仅写出运行快照文件。"
    )
    update_log(logs, "export", export_message)
    context.current_node_id = None
    context.emit_runtime_progress(0.94, "正在写出运行记录与导出文件", stage="exporting", detail=export_message, force=True)
    notify_progress(progress_callback, 0.94, "正在写出运行记录与导出文件")
    report_files = write_run_outputs(
        project_dir,
        run_record["run_id"],
        manifest,
        active_workflow,
        runtime_profile,
        scoped_corpus,
        context.result_bundle,
        run_record,
        build_run_params_snapshot(active_workflow, runtime_profile),
        export_selection=export_selection,
        progress_callback=(
            (lambda fraction, message: notify_progress(progress_callback, min(0.995, 0.94 + fraction * 0.055), message))
            if progress_callback is not None
            else None
        ),
    )
    context.result_bundle["report_files"] = report_files

    result_binding_map = _result_bundle_binding_map(active_workflow, registry)

    # A run owns its artifacts. Retain completed snapshots for inspection and experiments.
    run_record["comparison_snapshot"] = comparison_snapshot(context.result_bundle)
    run_artifact_records: list[dict[str, Any]] = []
    for result_key, value in result_bundle_table_entries(context.result_bundle):
        artifact_kind = _artifact_kind_for_result_value(value)
        if artifact_kind is None:
            continue
        node_id, _node_type = result_binding_map.get(result_key, ("workflow-result", result_key))
        run_artifact_records.append(
            write_artifact(
                project_dir,
                run_record["run_id"],
                node_id,
                artifact_kind,
                value,
            )
        )
        run_artifact_records[-1]["result_key"] = result_key
    for node in active_workflow.get("nodes", []):
        if not isinstance(node, dict):
            continue
        node_id = str(node.get("node_id") or "")
        node_type = str(node.get("node_type") or "")
        state = node_states.get(node_id)
        definition = definition_map.get(node_type) or {}
        if not state:
            continue
        for port_id, artifact_kind in _explicit_artifact_output_bindings(definition):
            if port_id not in state.outputs:
                continue
            run_artifact_records.append(
                write_artifact(
                    project_dir,
                    run_record["run_id"],
                    node_id,
                    artifact_kind,
                    state.outputs.get(port_id),
                )
            )
    run_record["artifacts"] = [build_artifact_handle(record) for record in run_artifact_records]
    run_record["invalidated_artifact_count"] = invalidate_artifacts_for_dirty_nodes(
        manifest,
        dirty_node_ids,
        current_run_id=run_record["run_id"],
    )
    manifest["artifact_records"] = [*manifest.get("artifact_records", []), *run_artifact_records]

    manifest["results"] = context.result_bundle
    manifest["updated_at"] = utc_now_iso()
    update_incremental_state(manifest, project_corpus, run_record, dirty_node_ids, incremental_scope)
    manifest.setdefault("run_history", []).append(run_record)
    context.current_node_id = None
    context.emit_runtime_progress(
        1.0,
        "本次原生 DAG 运行已完成",
        stage="completed",
        detail="本次原生 DAG 运行已完成",
        force=True,
        full_node_state_sync=True,
    )
    notify_progress(progress_callback, 1.0, "本次原生 DAG 运行已完成")
    return manifest, project_corpus, run_record
