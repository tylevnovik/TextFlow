"""Extra desktop operations that reuse the engine's domain implementation."""
from __future__ import annotations

from pathlib import Path
import re
from typing import Any
from uuid import uuid4

from .actions.support import ProgressCallback, load_project_or_fail, notify
from ..ingestion.importers import (
    dataframe_from_source, is_missing_value, map_record_fields, missing_required_fields,
    normalize_record, resolve_text_build_value,
)
from ..storage.projects import save_project


def text_sources(row: dict, template: dict) -> list[str]:
    """Resolve aliases for this particular row. Empty cells can change the matched column."""
    markers = {k: None if is_missing_value(v) else str(k) for k, v in row.items()}
    fields, _ = map_record_fields(template, markers)
    rules = template.get("field_mappings", [])
    names = []
    seen = set()
    for field in template.get("text_build", {}).get("fields") or ["raw_text"]:
        name = resolve_text_build_value(str(field), markers, fields, rules)
        if name is None or not isinstance(name, str):
            continue
        value = str(row.get(name))
        if value not in seen:
            names.append(name)
            seen.add(value)
    if not names and fields.get("raw_text"):
        names.append(fields["raw_text"])
    return names


def inspect_sources(payload: dict, progress: ProgressCallback | None = None) -> dict:
    """Sample without copying source files or changing the active project."""
    paths = payload["file_paths"]
    samples = []
    for index, filename in enumerate(paths):
        path = Path(filename)
        notify(progress, index / len(paths), f"预览 {path.name}")
        frame = dataframe_from_source(path)
        rows = frame.head(3).fillna("").to_dict(orient="records")
        template = payload["import_template"]
        samples.append({
            "path": str(path), "count": len(frame), "fields": list(map(str, frame.columns)),
            "examples": [
                {"source": row, "mapped": normalize_record(row, template, path), "text_sources": text_sources(row, template),
                 "missing": missing_required_fields(row, template)} for row in rows
            ],
        })
    return {"samples": samples}


def table_for_request(manifest: dict, payload: dict) -> tuple[list, dict]:
    tables = manifest["dictionary_set"]["collections"][payload["kind"]]["tables"]
    for table in tables:
        if table["id"] == payload["table_id"]:
            return tables, table
    raise ValueError("所选词表已不存在，请刷新项目。")


def load_table(payload: dict, progress: ProgressCallback | None = None) -> dict:
    notify(progress, 0.1, "正在读取词条")
    _, manifest, _ = load_project_or_fail(payload["project_id"])
    _, table = table_for_request(manifest, payload)
    return table


def apply_dictionary_change(manifest: dict, payload: dict) -> str:
    """Edit one table in the engine's copy. Never replace it with a preview."""
    kind = payload["kind"]
    op = payload["operation"]
    tables = manifest["dictionary_set"]["collections"][kind]["tables"]
    if op == "create":
        name = payload["name"].strip()
        if not name:
            raise ValueError("请填写词表名称。")
        table_id = f"{kind}-custom-{uuid4().hex[:12]}"
        tables.append({"id": table_id, "kind": kind, "name": name, "version": "2.0.0",
                       "editable": True, "enabled": True, "built_in": False, "entries": []})
        return table_id

    _, table = table_for_request(manifest, payload)
    if op == "enable":
        table["enabled"] = bool(payload["enabled"])
        return table["id"]
    if table.get("built_in") or not table.get("editable"):
        raise ValueError("内置词表只读，请把规则添加到项目自定义词表。")
    entries = table["entries"]
    if op in ("remove", "update"):
        entry_id = payload["entry_id"]
        entry = next((item for item in entries if item.get("id") == entry_id), None)
        if entry is None or not entry_id:
            raise ValueError("未找到对应词条，请重新载入词表。")
        if op == "remove":
            entries.remove(entry)
            return table["id"]
    if op not in ("append", "update"):
        raise ValueError("未知词表操作")
    incoming = payload["entries"]
    if not incoming or (op == "update" and len(incoming) != 1):
        raise ValueError("请检查词条数量。")
    validated: list[dict[str, Any]] = []
    for row in incoming:
        source = str(row.get("source") or "").strip()
        target = str(row.get("target") or "").strip()
        if not source:
            raise ValueError("词条不能为空。")
        if kind == "regex_rules":
            re.compile(source).sub(target, "")
        if kind in {"synonym_map", "near_synonym_map", "standard_terms"} and not target:
            raise ValueError("请填写替换目标。")
        validated.append({"source": source, "target": target or None,
                          "notes": str(row.get("notes") or ""), "enabled": bool(row.get("enabled", True))})
    if op == "update":
        entry.update(validated[0])
    else:
        entries.extend({"id": f"entry-{uuid4().hex[:12]}", "hits": 0, "tags": [], **row}
                       for row in validated)
    return table["id"]


def edit_table(payload: dict, progress: ProgressCallback | None = None) -> dict:
    notify(progress, 0.1, "正在校验词表")
    project_dir, manifest, corpus = load_project_or_fail(payload["project_id"])
    table_id = apply_dictionary_change(manifest, payload)
    notify(progress, 0.7, "正在保存词条")
    save_project(project_dir, manifest, corpus, already_normalized=True,
                 dirty_sections={"manifest", "dictionary_set"})
    return {"table_id": table_id}


def load_result(payload: dict, progress: ProgressCallback | None = None) -> dict:
    key = payload["key"]
    notify(progress, 0.15, "正在读取完整结果表")
    _, manifest, _ = load_project_or_fail(payload["project_id"])
    rows = manifest.get("results", {}).get(key)
    if key == "report_files" or not isinstance(rows, list):
        raise ValueError("没有找到结果表")
    return {"key": key, "rows": rows}


desktop_tools = {
    "load-result": load_result,
    "inspect-sources": inspect_sources,
    "load-table": load_table,
    "edit-table": edit_table,
}
