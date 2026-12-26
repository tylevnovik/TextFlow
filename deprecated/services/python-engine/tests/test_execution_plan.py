"""Differential and integration tests for the compiled DAG and token kernels."""
from __future__ import annotations

import json
import random
from copy import deepcopy
from dataclasses import replace
from pathlib import Path

import pytest

from app import analysis
from app.workflow.registry import build_node_registry
from app.workflow.runtime import dispatch
from app.workflow.runtime.cache import _cache_payload_path, _read_cache_payload, _write_cache_payload
from app.workflow.runtime.kernels import UnsupportedProjection, load_kernel, project_tables, supported_executor
from app.workflow.runtime.plan import compile_workflow, group_misses, prepare_step
from app.workflow.runtime.context import NodeExecutionState
from app.workflow.runtime.previews import _preview_runtime_value
from app.workflow.runner import run_project_workflow
from app.storage.artifacts import load_artifact_payload
from app.domain.workflow import default_workflow_definition

CONFIGS = {
    "frequency_statistics": {}, "term_document_analysis": {}, "term_year_analysis": {},
    "cooccurrence_analysis": {"cooccurrence_window": 4, "min_cooccurrence": 1},
}


def reference(rows, configs):
    frame = analysis.explode_tokens(rows)
    cooc = configs["cooccurrence_analysis"]
    return {
        "frequency_statistics": {"frequency_table": analysis.frequency_table(frame)},
        "term_document_analysis": {"term_document_table": analysis.term_document_table(frame)},
        "term_year_analysis": {"term_year_table": analysis.term_year_table(frame)},
        "cooccurrence_analysis": {"cooccurrence_table": analysis.cooccurrence_table(
            rows, cooc["cooccurrence_window"], cooc["min_cooccurrence"])},
    }


def required_kernel():
    kernel, reason = load_kernel()
    if not kernel:
        # Python-only development checkouts can still execute the reference engine.
        import os
        if os.environ.get("TEXTFLOW_REQUIRE_KERNEL") == "1":
            pytest.fail(reason)
        pytest.skip(reason)
    return kernel


@pytest.mark.parametrize("seed", [0, 1, 3, 8, 14, 39, 72, 90, 136, 285])
def test_rust_tables_match_python_values_types_and_order(seed):
    kernel = required_kernel()
    rng = random.Random(seed)
    vocabulary = ["多语种", "API", "a", "A", "é", "𐐀", "💡", "e\u0301", "高 频", "rare_earth", "2"]
    rows = [
        {"doc_id": str(i), "title": "" if i % 2 else "报告", "year": rng.choice([None, 2023, 2025]),
         "source": rng.choice([None, "期刊", ""]), "filtered_tokens": rng.choices(vocabulary, k=rng.randrange(15))}
        for i in range(seed % 27)
    ]
    configs = deepcopy(CONFIGS)
    configs["cooccurrence_analysis"] = {"cooccurrence_window": rng.randint(1, 10), "min_cooccurrence": rng.randint(1, 5)}
    expected = reference(rows, configs)
    actual = project_tables(kernel, rows, configs)
    assert json.dumps(actual, allow_nan=False) == json.dumps(expected, allow_nan=False)
    for node_type in configs:
        assert project_tables(kernel, rows, {node_type: configs[node_type]}) == {node_type: expected[node_type]}


def test_missing_year_source_does_not_drop_document():
    rows = [{"doc_id": "no-year", "title": "缺年份", "filtered_tokens": ["词", "词"]}]
    output = reference(rows, CONFIGS)
    assert output["term_document_analysis"]["term_document_table"] == [
        {"term": "词", "doc_id": "no-year", "title": "缺年份", "year": "", "source": "", "term_count_in_doc": 2}
    ]
    assert output["term_year_analysis"]["term_year_table"] == []
    assert output["frequency_statistics"]["frequency_table"][0]["first_year"] == ""
    duplicate = rows + rows
    with pytest.raises(UnsupportedProjection):
        project_tables(None, duplicate, CONFIGS)


@pytest.mark.parametrize("mode", ["auto", "reference"])
def test_wasm_node_is_never_silently_omitted_by_compatibility_plan(mode):
    registry = build_node_registry()
    workflow = default_workflow_definition()
    node = {"node_id": "local-plugin", "node_type": "wasm_" + "a" * 64, "ui_state": {}}
    workflow["nodes"].append(node)
    options = {"execution_mode": mode}
    with pytest.raises(ValueError, match="Wasm.*Rust"):
        compile_workflow(workflow, registry, options)
    node["ui_state"]["bypassed"] = True
    assert compile_workflow(workflow, registry, options).mode == mode


def test_compile_groups_only_shared_explicit_inputs(tmp_path, monkeypatch):
    registry = build_node_registry()
    workflow = default_workflow_definition()
    plan = compile_workflow(workflow, registry, {})
    items = [s for batch in plan.batches for s in batch if s.fusion_source]
    assert {s.node_type for s in items} == set(CONFIGS)
    upstream, port = items[0].fusion_source
    state = NodeExecutionState({port: []}, {port: "abc"}, False)
    steps = [prepare_step(s, tmp_path, {upstream: state}, set(), {"project_id": "p"}) for s in items]
    assert len(group_misses(steps, allow_fusion=True)) == 1
    assert len(group_misses(steps, allow_fusion=False)) == 4
    steps[0].cached = ({}, {}, "")
    assert group_misses(steps, allow_fusion=True) == [steps[1:]]
    steps[1].input_payload = {"token_corpus_in": []}
    assert len(group_misses(steps, allow_fusion=True)) == 3  # distinct object, same values
    steps[1].input_payload = steps[2].input_payload
    steps[1].step = replace(steps[1].step, fusion_source=("other", port))
    assert len(group_misses(steps, allow_fusion=True)) == 2
    assert len(group_misses([steps[1], steps[1]], allow_fusion=True)) == 2
    assert not supported_executor("frequency_statistics", lambda *_: {})
    monkeypatch.setattr(analysis, "frequency_table", lambda _df: [])
    custom = compile_workflow(workflow, registry, {})
    assert len(custom.trace()["candidates"]) == 3
    with pytest.raises(ValueError):
        compile_workflow(workflow, registry, {"execution_mode": "unknown"})
    workflow["nodes"].append(deepcopy(workflow["nodes"][0]))
    with pytest.raises(ValueError, match="重复"):
        compile_workflow(workflow, registry, {})


def test_data_only_atomic_cache_and_interrupted_write(tmp_path):
    key = "3" * 64
    path = Path(_write_cache_payload(tmp_path, "node", key, {"o": [1]}, {"o": "v"}))
    assert _read_cache_payload(tmp_path, "node", key)[0] == {"o": [1]}
    path.write_bytes(b"incomplete")
    assert _read_cache_payload(tmp_path, "node", key) is None
    assert _cache_payload_path(tmp_path, "../node", key).resolve().is_relative_to(tmp_path / "cache" / "nodes")
    _write_cache_payload(tmp_path, "node", key, {"o": Path("data")}, {"o": "v"})
    assert _read_cache_payload(tmp_path, "node", key) is None


def test_preview_never_traverses_whole_dictionary():
    class Unprintable(list):
        def __iter__(self):
            raise AssertionError("full traversal")
        def __str__(self):
            raise AssertionError("full rendering")
    view = _preview_runtime_value({"sheets": {"stopwords": Unprintable([1] * 50_000)}})
    assert view["value"]["sheets"]["stopwords"] == "50000 项"


def _fixture():
    from test_workflow_runner import _bypass_analysis_except, _create_test_project, _workflow_node, _retain_output_bindings

    path, manifest, docs = _create_test_project("统计融合验证", "")
    workflow = manifest["workflow_definitions"][0]
    workflow["source"] = "manual"
    _bypass_analysis_except(workflow, *CONFIGS)
    _retain_output_bindings(workflow, {"save_csv": set(CONFIGS), "save_html_report": {"apply_dictionary_rules"}})
    _workflow_node(workflow, "normalize_text")["config"]["normalize_numbers"] = True
    docs[1]["raw_text"] = "the 2048 battery battery recycling analytics battery"
    docs[2]["year"] = None
    docs[2]["source"] = None
    return path, manifest, docs


def _run(path, manifest, docs, mode="auto"):
    return run_project_workflow(path, manifest, docs, run_options={"execution_mode": mode})[2]


def test_parity_partial_cache_history_and_dictionary_invalidation(isolated_workspace):
    required_kernel()
    path, manifest, docs = _fixture()
    ref = _run(path, manifest, docs, "reference")
    expected = deepcopy(manifest["results"])
    assert ref["execution_plan"]["mode"] == "reference" and not ref["execution_plan"]["groups"]
    assert len({r["rule_type"] for r in expected["audit_table"]}) >= 2
    cold = _run(path, manifest, docs)
    assert len(cold["execution_plan"]["groups"][0]["node_ids"]) == 4
    assert cold["execution_plan"]["cache_hits"] == 0
    for key in ["frequency_table", "term_document_table", "term_year_table", "cooccurrence_table", "audit_table"]:
        assert manifest["results"][key] == expected[key]
    # Only a subset of the shared inputs should be rescanned after two cache misses.
    ids = set()
    for node in cold["node_runs"]:
        if node["node_type"] in {"term_document_analysis", "term_year_analysis"}:
            Path(node["cache_path"]).write_bytes(b"truncated")
            ids.add(node["node_id"])
    partial = _run(path, manifest, docs)
    assert len(ids) == 2
    assert set(partial["execution_plan"]["groups"][0]["node_ids"]) == ids
    assert partial["execution_plan"]["cache_hits"] >= 2
    assert manifest["results"]["audit_table"] == expected["audit_table"]
    hot = _run(path, manifest, docs)
    assert not hot["execution_plan"]["groups"]
    assert hot["execution_plan"]["cache_hits"] > partial["execution_plan"]["cache_hits"]
    first = next(a for a in cold["artifacts"] if a.get("result_key") == "frequency_table")
    assert load_artifact_payload(path, first["artifact_id"]) == expected["frequency_table"]
    before = manifest["dictionary_set"]["version"]
    for sheet in (manifest["dictionary_set"]["sheets"]["stopwords"],
                  manifest["dictionary_set"]["collections"]["stopwords"]["tables"][0]):
        sheet["entries"].append({"id": "zz", "source": "battery", "enabled": True, "hits": 0})
    docs[1]["author"] = "修改后"
    changed = _run(path, manifest, docs)
    assert before == manifest["dictionary_set"]["version"]
    assert changed["execution_plan"]["dictionary_hash"] != hot["execution_plan"]["dictionary_hash"]
    assert any(n["cache_hit"] for n in changed["node_runs"] if n["node_type"] == "clean_text")
    assert not any(n["cache_hit"] for n in changed["node_runs"] if n["node_type"] == "apply_dictionary_rules")
    assert any(r["term"] == "battery" for r in expected["frequency_table"])
    assert not any(r["term"] == "battery" for r in manifest["results"]["frequency_table"])


@pytest.mark.parametrize("scenario", ["uninstalled", "unsupported"])
def test_missing_or_incompatible_kernel_uses_independent_executors(isolated_workspace, monkeypatch, scenario):
    path, manifest, docs = _fixture()
    if scenario == "uninstalled":
        monkeypatch.setattr(dispatch, "load_kernel", lambda: (None, "uninstalled"))
    else:
        monkeypatch.setattr(dispatch, "load_kernel", lambda: (object(), ""))
    run = _run(path, manifest, docs)
    assert run["execution_plan"]["fallback_reasons"]
    assert not run["execution_plan"]["groups"]
    assert manifest["results"]["frequency_table"]
    assert manifest["results"]["term_document_table"]
