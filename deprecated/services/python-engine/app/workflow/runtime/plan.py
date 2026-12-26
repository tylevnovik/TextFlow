"""Lower a selected workflow to typed bindings, execution barriers and fusion slots.

The plan is per run. It never persists executor objects or reuses a plugin from a
previous registry. Only the small trace (ids, counts and decisions) is recorded.
"""
from __future__ import annotations

import os
import re
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable

from ...domain.workflow import (
    normalize_workflow_edges, workflow_active_node_ids_from_sinks,
    workflow_payload_hash, workflow_reachable_node_ids,
)
from ..nodes.clean_text import execute_node as clean_executor
from ..nodes.dictionary_input import execute_node as dictionary_executor
from ..registry import NodeRegistry
from .artifacts import _export_selection_from_active_graph, _result_bundle_bindings
from .cache import _hash_port_value, _node_cache_enabled, _node_cache_key, _read_cache_payload
from .context import NodeExecutionState, PreparedNodeExecution
from .kernels import supported_executor
from .scheduler import UTILITY_NODE_TYPES, _node_runtime_parallel_safe, _topological_active_node_batches

Payload = dict[str, Any]
Source = tuple[str, str]


@dataclass(frozen=True, slots=True)
class Binding:
    port: str
    multiple: bool
    sources: tuple[Source, ...]


@dataclass(frozen=True, slots=True)
class Step:
    index: int
    node: Payload
    node_id: str
    node_type: str
    definition: Payload
    executor_id: str
    executor: Callable[..., Any]
    bindings: tuple[Binding, ...]
    output_types: dict[str, str]
    results: tuple[tuple[str, str], ...]
    cacheable: bool
    parallel: bool
    fusion_source: Source | None
    dictionary_source: bool
    text_cleaning: bool


@dataclass(frozen=True, slots=True)
class ExecutionPlan:
    batches: tuple[tuple[Step, ...], ...]
    order: list[Payload]
    exports: dict[str, set[str]]
    workflow_hash: str
    mode: str

    def trace(self) -> Payload:
        return {
            "version": 1,
            "mode": self.mode,
            "workflow_hash": self.workflow_hash,
            "batches": [[s.node_id for s in batch] for batch in self.batches],
            "candidates": [s.node_id for batch in self.batches for s in batch if s.fusion_source],
            "groups": [],
            "fallback_reasons": [],
            "cache_hits": 0,
        }


def compile_workflow(workflow: Payload, registry: NodeRegistry, options: Payload) -> ExecutionPlan:
    mode = str(options.get("execution_mode") or os.environ.get("TEXTFLOW_EXECUTION_MODE") or "auto").lower()
    if mode not in {"auto", "reference"}:
        raise ValueError(f"不支持的计算模式 {mode}")
    nodes = [
        node for node in workflow.get("nodes", [])
        if isinstance(node, dict) and node.get("node_id")
        and node.get("node_type") not in UTILITY_NODE_TYPES
        and not bool((node.get("ui_state") or {}).get("bypassed"))
    ]
    if len({str(n["node_id"]) for n in nodes}) != len(nodes):
        raise ValueError("工作流中存在重复的节点编号")
    # Check before trimming to export sinks. A table viewed only in Studio
    # must not silently vanish when a project switches to compatibility mode.
    if any(re.fullmatch(r"wasm_[0-9a-f]{64}", str(n.get("node_type", ""))) for n in nodes):
        raise ValueError("Wasm 表格插件需要 Rust 原生计算。请在设置里切换引擎，混有 Python 插件时请先拆分流程。")
    semantic_nodes = {
        "semantic_embedding", "semantic_neighbors", "semantic_duplicates", "semantic_search",
        "semantic_rerank", "semantic_clusters", "semantic_projection", "semantic_topics",
        "semantic_keywords", "semantic_research", "semantic_sentiment", "semantic_ner",
        "semantic_zero_shot", "semantic_stance",
    }
    if any(n.get("node_type") in semantic_nodes for n in nodes):
        raise ValueError("语义分析需要 Rust 原生计算。请在设置中切换引擎并在模型中心安装所需模型。")
    edges = normalize_workflow_edges(workflow, nodes)
    reachable = workflow_reachable_node_ids(nodes, edges)
    active = workflow_active_node_ids_from_sinks(nodes, edges, reachable) or set(reachable)
    lookup = {str(node["node_id"]): node for node in nodes if str(node["node_id"]) in active}
    edges = [e for e in edges if e.get("from_node") in lookup and e.get("to_node") in lookup]
    incoming: dict[Source, list[Source]] = defaultdict(list)
    for edge in edges:
        incoming[(str(edge["to_node"]), str(edge.get("to_port") or ""))].append(
            (str(edge["from_node"]), str(edge.get("from_port") or ""))
        )
    definitions = registry.definitions_by_type
    exports = _export_selection_from_active_graph(lookup, edges, definitions)
    batches = []
    order: list[Payload] = []
    for layer in _topological_active_node_batches(list(lookup.values()), edges):
        steps = []
        for node in layer:
            order.append(node)
            node_id = str(node["node_id"])
            node_type = str(node.get("node_type") or "")
            definition = definitions.get(node_type) or {}
            executor_id = str((definition.get("runtime") or {}).get("executor") or "")
            executor = registry.executors.get(executor_id)
            if executor is None:
                raise ValueError(f"缺少节点 {node_type} 的执行器")
            bindings = tuple(
                Binding(port, bool(item.get("allow_multiple")), tuple(incoming[(node_id, port)]))
                for item in node.get("inputs", []) if isinstance(item, dict)
                if (port := str(item.get("port_id") or "")) and (node_id, port) in incoming
            )
            outputs = {str(o.get("port_id") or ""): str(o.get("port_type") or "")
                       for o in node.get("outputs", []) if isinstance(o, dict)}
            parallel = _node_runtime_parallel_safe(definition)
            fusion_source = None
            if (parallel and supported_executor(node_type, executor)
                    and len(bindings) == 1 and bindings[0].port == "token_corpus_in"
                    and not bindings[0].multiple and len(bindings[0].sources) == 1):
                source = bindings[0].sources[0]
                if any(o.get("port_id") == source[1] and o.get("port_type") == "FilteredTokenCorpus"
                       for o in lookup[source[0]].get("outputs", []) if isinstance(o, dict)):
                    fusion_source = source
            dictionary_source = node_type == "dictionary_input" and executor is dictionary_executor
            text_cleaning = (node_type == "clean_text" and executor is clean_executor
                             and len(bindings) == 1 and bindings[0].port == "corpus_in" and not bindings[0].multiple)
            steps.append(Step(
                len(order), node, node_id, node_type, definition, executor_id, executor,
                bindings, outputs, tuple(_result_bundle_bindings(definition)),
                mode == "auto" and not dictionary_source and _node_cache_enabled(node, definition),
                parallel, fusion_source, dictionary_source, text_cleaning,
            ))
        batches.append(tuple(steps))
    return ExecutionPlan(tuple(batches), order, exports, workflow_payload_hash(workflow), mode)


def prepare_step(
    step: Step, project_dir: Path, states: dict[str, NodeExecutionState], dirty: set[str],
    cache_scope: Payload,
) -> PreparedNodeExecution:
    inputs: Payload = {}
    hashes: Payload = {}
    for binding in step.bindings:
        values, digests = [], []
        for node_id, port in binding.sources:
            upstream = states[node_id]
            values.append(upstream.outputs.get(port))
            digests.append(upstream.output_hashes.get(port, ""))
        inputs[binding.port] = values if binding.multiple else values[-1]
        hashes[binding.port] = digests if binding.multiple else digests[-1]
    if step.cacheable and step.text_cleaning:
        cache_scope = {"project_id": cache_scope["project_id"], "projection": "clean-v1"}
        hashes = {"texts": _hash_port_value("RawTexts", [(r.get("doc_id"), r.get("raw_text")) for r in inputs["corpus_in"]])}
    elif step.fusion_source:
        # These builtins only read their own config and the explicit token input.
        cache_scope = {"project_id": cache_scope["project_id"], "projection": "statistics-v1"}
    key = _node_cache_key(cache_scope, step.node, step.executor_id, hashes) if step.cacheable else None
    cached = _read_cache_payload(project_dir, step.node_id, key) if key and step.node_id not in dirty else None
    return PreparedNodeExecution(
        node=step.node, node_index=step.index, node_id=step.node_id, node_type=step.node_type,
        definition=step.definition, executor=step.executor, input_payload=inputs,
        cache_key=key, cached=cached, step=step,
    )


def group_misses(prepared: list[PreparedNodeExecution], *, allow_fusion: bool) -> list[list[PreparedNodeExecution]]:
    """Join only misses with identical input identity and an independent output.

    Disjoint branches, duplicate operator types, configurable plugins, arbitrary
    non-corpus values, and serial steps are execution barriers.
    """
    slots: dict[Source, list[PreparedNodeExecution]] = {}
    units: list[list[PreparedNodeExecution]] = []
    for item in prepared:
        if item.cached is not None:
            continue
        source = item.step.fusion_source if allow_fusion else None
        rows = item.input_payload.get("token_corpus_in")
        if not source or not isinstance(rows, list):
            units.append([item])
            continue
        group = slots.get(source)
        if group is None:
            group = slots[source] = []
            units.append(group)
        if group and (group[0].input_payload["token_corpus_in"] is not rows
                      or any(other.node_type == item.node_type for other in group)):
            units.append([item])
        else:
            group.append(item)
    return units
