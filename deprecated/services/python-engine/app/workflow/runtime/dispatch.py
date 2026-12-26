"""Schedule the plan without exposing interpreter or fused-worker details to nodes."""
from __future__ import annotations

import hashlib
import json
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from time import perf_counter
from types import ModuleType
from typing import Any, Callable

from ...domain.common import utc_now_iso
from .context import ExecutedNodeResult, NodeExecutionState, PreparedNodeExecution, WorkflowExecutionContext
from .kernels import UnsupportedProjection, load_kernel, project_tables
from .plan import ExecutionPlan, group_misses, prepare_step
from .support import update_log


@dataclass
class UnitResult:
    nodes: list[ExecutedNodeResult]
    group: dict[str, Any] | None = None
    fallback: str = ""


def _execute_unit(
    context: WorkflowExecutionContext,
    unit: list[PreparedNodeExecution],
    kernel: ModuleType | None,
    execute: Callable[..., ExecutedNodeResult],
) -> UnitResult:
    start = perf_counter()
    started_at = utc_now_iso()
    result = UnitResult([])
    precomputed = {}
    if len(unit) > 1 and kernel is not None:
        rows = unit[0].input_payload["token_corpus_in"]
        try:
            precomputed = project_tables(kernel, rows, {item.node_type: item.node.get("config") or {} for item in unit})
            result.group = {
                "backend": "rust", "operator": "token_statistics",
                "node_ids": [item.node_id for item in unit],
                "source": list(unit[0].step.fusion_source or ()),
                "document_count": len(rows),
                "duration_ms": round(1000 * (perf_counter() - start), 3),
            }
        except UnsupportedProjection as error:
            result.fallback = str(error)
        except Exception as error:
            # No stateful executor has run yet. Only the pure projection is retried.
            result.fallback = f"统计模块无法处理该输入 ({type(error).__name__})"
    for item in unit:
        node = execute(context, item, started_at, start, precomputed.get(item.node_type))
        node.duration_ms = round(1000 * (perf_counter() - start), 3)
        result.nodes.append(node)
    return result


def dispatch_plan(
    context: WorkflowExecutionContext, plan: ExecutionPlan, trace: dict[str, Any],
    dirty: set[str], workers: int, execute: Callable[..., ExecutedNodeResult],
    completed: Callable[..., None], failed: Callable[..., None],
) -> dict[str, NodeExecutionState]:
    states: dict[str, NodeExecutionState] = {}
    context.execution_plan = trace
    has_dictionary = any(step.dictionary_source for batch in plan.batches for step in batch)
    snapshot = json.dumps(context.manifest.get("dictionary_set") or {}, ensure_ascii=False,
                          sort_keys=True, separators=(",", ":")).encode("utf-8")
    context.dictionary_digest = hashlib.sha256(snapshot).hexdigest()
    context.dictionary_snapshot = snapshot if has_dictionary else None
    del snapshot
    scope = {
        "project_id": context.manifest.get("id"), "workflow_hash": plan.workflow_hash,
        "dictionary_hash": context.dictionary_digest, "audit": context.audit_enabled,
    }
    trace["dictionary_hash"] = context.dictionary_digest
    trace["workers"] = workers
    logs = context.logs

    def commit(results: list[UnitResult]) -> None:
        for outcome in results:
            if outcome.group:
                trace["groups"].append(outcome.group)
                labels = "、".join(str(n.prepared.node.get("label") or n.prepared.node_type) for n in outcome.nodes)
                update_log(logs, "analysis", f"Rust 统计融合 · {labels} · 共享一次语料扫描")
            if outcome.fallback and outcome.fallback not in trace["fallback_reasons"]:
                trace["fallback_reasons"].append(outcome.fallback)
                update_log(logs, "analysis", f"{outcome.fallback}，已改用独立节点计算。")
        first_error = None
        for node in sorted((n for r in results for n in r.nodes), key=lambda n: n.prepared.node_index):
            if node.error is not None:
                failed(context, node)
                first_error = first_error or node.error
            else:
                completed(context, logs, states, node)
        if first_error is not None:
            raise first_error

    pool = ThreadPoolExecutor(max_workers=workers, thread_name_prefix="textflow-dag") if workers > 1 else None
    try:
        for batch in plan.batches:
            prepared = [prepare_step(step, context.project_dir, states, dirty, scope) for step in batch]
            for item in prepared:
                if item.cached is not None:
                    # A cache hit must never emit a running transition.
                    trace["cache_hits"] += 1
                    commit([_execute_unit(context, [item], None, execute)])
                elif not item.step.parallel:
                    context.begin_node(item.node, item.node_index)
                    commit([_execute_unit(context, [item], None, execute)])

            independent = [item for item in prepared if item.step.parallel and item.cached is None]
            units = group_misses(independent, allow_fusion=plan.mode == "auto")
            kernel = None
            if any(len(unit) > 1 for unit in units):
                kernel, reason = load_kernel()
                if kernel is None:
                    if reason not in trace["fallback_reasons"]:
                        trace["fallback_reasons"].append(reason)
                        update_log(logs, "analysis", f"{reason}，已改用独立节点计算。")
                    units = [[item] for item in independent]
            futures, results = [], []
            for unit in units:
                for item in unit:
                    context.begin_node(item.node, item.node_index)
                if pool is None:
                    results.append(_execute_unit(context, unit, kernel, execute))
                else:
                    futures.append(pool.submit(_execute_unit, context, unit, kernel, execute))
            results.extend(f.result() for f in futures)
            commit(results)
    finally:
        if pool is not None:
            pool.shutdown(wait=True, cancel_futures=False)
    group_ids = {nid: i for i, g in enumerate(trace["groups"], 1) for nid in g["node_ids"]}
    for record in context.node_runs:
        if algorithm := trace.get("algorithms", {}).get(record["node_id"]):
            record["algorithm"] = algorithm
        if record["node_id"] in group_ids:
            record["fusion_group"] = group_ids[record["node_id"]]
    return states
