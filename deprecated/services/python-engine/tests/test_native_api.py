from __future__ import annotations

import json
from copy import deepcopy
from io import StringIO

import pytest

from app.api import native
from app.api.native_tools import apply_dictionary_change, inspect_sources
from app.domain.import_profiles import default_import_template
from app.reporting.chart_cache import render_chart
from app.storage.run_diff import compare_runs, comparison_snapshot


def test_native_stream_preserves_order_unicode_and_survives_bad_input(monkeypatch):
    def action(name, payload, report):
        assert name == "ping"
        report(0.5, "统计中", {"step": 3})
        return payload
    monkeypatch.setattr(native, "dispatch", action)
    stream = StringIO('broken\n{"id":1,"payload":[]}\n{"id":2,"action":"ping","payload":{"value":"中文\\n引号\\""}}\n')
    out = StringIO()
    native.serve_stdio(stream, out)
    frames = [json.loads(line) for line in out.getvalue().splitlines()]
    assert [(f["id"], f["event"]) for f in frames] == [(None, "error"), (1, "error"), (2, "progress"), (2, "result")]
    assert frames[-2]["data"] == {"progress": 0.5, "message": "统计中", "detail": {"step": 3}}
    assert frames[-1]["data"] == {"value": '中文\n引号"'}


def test_fast_index_does_not_materialize_dictionary_or_results(monkeypatch):
    monkeypatch.setattr(native, "ensure_bootstrap_project", lambda: None)
    monkeypatch.setattr(native, "load_workspace_index", lambda: {"current_project_id": "local", "projects": []})
    monkeypatch.setattr(native, "execute_action", lambda *_: pytest.fail("Full workspace read"))
    result = native.dispatch("native-index", {}, lambda *_: None)
    assert "current_project" not in result and result["current_project_id"] == "local"
    assert len(result["profiles"]) == 7 and len(result["node_definitions"]) > 20


@pytest.mark.parametrize("suffix", ["csv", "json", "xlsx"])
def test_preview_uses_aliases_and_leaves_source_unchanged(tmp_path, suffix):
    import pandas as pd
    path = tmp_path / f"带 空格.{suffix}"
    data = pd.DataFrame([
        {"name": "标题", "abstract": "摘要", "content": "跳过", "published": 2024},
        {"name": "样本", "abstract": "", "content": "备用", "published": 2025},
        {"name": "同值", "abstract": "同值", "content": "", "published": 2026},
        {"name": "不显示", "abstract": "完整计数", "content": "", "published": 2027},
    ])
    if suffix == "xlsx":
        data.to_excel(path, index=False)
    elif suffix == "json":
        data.to_json(path, orient="records", force_ascii=False)
    else:
        data.to_csv(path, index=False, encoding="utf-8-sig")
    before = path.read_bytes()
    template = default_import_template("generic")
    payload = {"file_paths": [str(path)], "import_template": template}
    sample, = inspect_sources(payload)["samples"]
    assert list(tmp_path.iterdir()) == [path] and path.read_bytes() == before
    assert sample["count"] == 4 and len(sample["examples"]) == 3
    first, second, third = sample["examples"]
    assert first["mapped"]["raw_text"] == "标题\n\n摘要"
    assert first["mapped"]["year"] == 2024 and first["text_sources"] == ["name", "abstract"]
    assert second["text_sources"] == ["name", "content"] and "备用" in second["mapped"]["raw_text"]
    assert third["text_sources"] == ["name"]


def test_create_edit_bulk_validate_and_protect_tables():
    kind = "synonym_map"
    builtin = {"id": "builtin", "built_in": True, "enabled": True, "editable": True, "entries": []}
    tables = [builtin]
    manifest = {"dictionary_set": {"collections": {kind: {"tables": tables}}}}
    def edit(op, table_id="builtin", **fields):
        return apply_dictionary_change(manifest, dict(operation=op, table_id=table_id, kind=kind, **fields))
    with pytest.raises(ValueError, match="只读"):
        edit("append", entries=[{"source": "a", "target": "b"}])
    edit("enable", enabled=False)
    assert not builtin["enabled"]
    table_id = edit("create", name="自定义")
    edit("append", table_id, entries=[{"source": "A", "target": "规范词"}])
    row = tables[-1]["entries"][0]
    row["tags"] = ["important"]
    current = deepcopy(tables)
    with pytest.raises(ValueError):
        edit("append", table_id, entries=[{"source": "入", "target": "词"}, {"source": "漏"}])
    assert current == tables
    edit("update", table_id, entry_id=row["id"], entries=[{"source": "B", "target": "词", "enabled": False}])
    assert row["source"] == "B" and row["tags"] == ["important"] and not row["enabled"]
    assert native.dictionary_summary(manifest["dictionary_set"])["collections"][kind]["tables"][-1]["entry_count"] == 1
    edit("remove", table_id, entry_id=row["id"])
    assert not tables[-1]["entries"]


def test_comparison_uses_each_run_and_never_substitutes_live_results(tmp_path):
    rows = [{"term": "甲"}, {"term": "甲"}, {"term": "乙"}]
    earlier = comparison_snapshot({"frequency_table": rows, "keyword_cluster_result": [{"cluster_id": 0}]})
    rows[0]["term"] = "不应回填"
    assert earlier["frequency_table"] == ["甲", "乙"]
    later = comparison_snapshot({"frequency_table": [{"term": "丙"}, {"term": "乙"}],
                                 "keyword_cluster_result": [{"cluster_id": 0}, {"cluster_id": 1}, {"cluster_id": 1}]})
    manifest = {"run_history": [
        {"run_id": "before", "comparison_snapshot": earlier,
         "artifacts": [{"kind": "table", "result_key": k, "row_count": 2} for k in ["a", "b"]]},
        {"run_id": "after", "comparison_snapshot": later},
        {"run_id": "legacy"},
    ], "results": {"frequency_table": rows}}
    diff = compare_runs(manifest, "before", "after", tmp_path)
    assert diff["top_term_diff"] == {"available": True, "added": ["丙"], "removed": ["甲"]}
    assert diff["cluster_count_diff"]["delta"] == 1
    assert not diff["top_keyword_diff"]["available"]
    assert len(diff["artifact_diffs"]) == 2
    assert not compare_runs(manifest, "legacy", "after", tmp_path)["top_term_diff"]["available"]
    outputs = tmp_path / "runs" / "legacy" / "outputs"
    outputs.mkdir(parents=True)
    (outputs / "frequency_table.csv").write_text("term,tf\n甲,11\n", encoding="utf-8-sig")
    diff = compare_runs(manifest, "legacy", "after", tmp_path)
    assert diff["top_term_diff"] == {"available": True, "added": ["丙", "乙"], "removed": ["甲"]}


def test_chart_cache_checks_config_data_and_integrity(tmp_path):
    renders = []
    def renderer(rows, path, config):
        renders.append(rows)
        path.write_bytes(b"\x89PNG\r\n\x1a\n" + str(len(renders)).encode())
    def generate(data=1, dpi=160, reuse=True):
        path = tmp_path / ("sample.png")
        return render_chart(tmp_path, path, renderer, ([data],), {"dpi": dpi}, None, reuse=reuse)
    assert not generate()
    assert generate() and len(renders) == 1
    next((tmp_path / "cache" / "charts").glob("*.bin")).write_bytes(b"corrupted")
    assert not generate() and not generate(2) and not generate(dpi=300)
    assert not generate(reuse=False) and len(renders) == 5


def test_packaged_catalog_excludes_plugins_and_matches_runtime(monkeypatch, tmp_path):
    from app.workflow import plugins
    from app.workflow.registry import node_catalog_response
    from tools.build_native_catalog import build_catalog

    monkeypatch.setenv("TEXTFLOW_NODE_PLUGIN_DIR", str(tmp_path))

    def reject_plugins(*args, **kwargs):
        pytest.fail("do not import user code while preparing a distribution")

    monkeypatch.setattr(plugins, "load_node_plugins", reject_plugins)
    packaged = build_catalog()
    monkeypatch.setattr(plugins, "load_node_plugins", lambda *args, **kwargs: None)
    reference = node_catalog_response()
    assert all(packaged[k] == value for k, value in reference.items())
    assert packaged["profiles"] == [default_import_template(k) for k in native.PROFILES]
    assert "recent_projects" not in packaged
    assert "current_project_id" not in packaged
