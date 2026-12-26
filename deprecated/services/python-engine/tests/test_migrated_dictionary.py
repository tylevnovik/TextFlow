"""The compatibility engine must preserve a migrated project's complete v1 rules."""
from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

from app.api.actions.projects import action_create_project_from_template, action_save_project
from app.api.actions.reviews import action_create_review_task, action_resolve_review_task
from app.api.actions.workflows import action_save_project_template
from app.api.native_tools import edit_table
from app.domain.project import default_project_manifest
from app.samples.projects import BUILTIN_SAMPLE_PROJECT_DATA_REVISION
from app.storage.packages import duplicate_project, export_project_package, import_project_package
from app.storage.projects import find_project_dir, load_project, save_project
from app.storage.workspace import mark_workspace_bootstrapped

TABLE = "regex_rules-project-custom"
PATTERNS = [r"\d", r"\D"]


@pytest.fixture
def migrated_project(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setenv("TEXTFLOW_WORKSPACE_ROOT", str(tmp_path))
    mark_workspace_bootstrapped(builtin_samples_revision=BUILTIN_SAMPLE_PROJECT_DATA_REVISION)
    path = tmp_path / "projects" / "migrated.tfproj"
    manifest = default_project_manifest(
        "旧版单表", "", path.relative_to(tmp_path).as_posix(), include_dictionary_set=False
    )
    manifest["settings"]["dictionary_baseline"] = "project"
    table = {
        "id": TABLE,
        "kind": "regex_rules",
        "name": "旧正则",
        "built_in": False,
        "editable": True,
        "enabled": True,
        # Same replacement, opposite predicates. Case folding would discard one.
        "entries": [
            {"id": f"rule-{i}", "source": source, "target": "x", "hits": i, "enabled": True}
            for i, source in enumerate(PATTERNS, 1)
        ],
    }
    manifest["dictionary_set"] = {
        "id": "migrated",
        "collections": {"regex_rules": {"kind": "regex_rules", "tables": [table]}},
    }
    # The native migrator already wrote the full table to SQLite. Do not let
    # Python's normalizer mask a read-time bug when setting up this fixture.
    save_project(path, manifest, [], already_normalized=True)
    return path


def assert_rules(path: Path, patterns: list[str]) -> None:
    manifest, _ = load_project(path)
    assert manifest["settings"]["dictionary_baseline"] == "project"
    dictionary = manifest["dictionary_set"]
    tables = [table for group in dictionary["collections"].values() for table in group["tables"]]
    assert not any(t["built_in"] for t in tables)
    entries = next(t for t in tables if t["id"] == TABLE)["entries"]
    assert [e["source"] for e in entries] == patterns
    assert [(e["id"], e["hits"]) for e in entries[:2]] == [("rule-1", 1), ("rule-2", 2)]
    assert [e["source"] for e in dictionary["sheets"]["regex_rules"]["entries"]] == patterns
    stored = json.loads((path / "project.json").read_text(encoding="utf-8"))
    assert stored["settings"]["dictionary_baseline"] == "project"
    db = sqlite3.connect(path / "project.db")
    try:
        assert db.execute("SELECT count(*) FROM dictionary_tables WHERE built_in = 1").fetchone() == (0,)
        rows = db.execute("SELECT source FROM dictionary_entries ORDER BY entry_order").fetchall()
        assert rows == [(pattern,) for pattern in patterns]
    finally:
        db.close()


def test_save_load_and_table_edit_keep_project_rules(migrated_project: Path) -> None:
    assert_rules(migrated_project, PATTERNS)
    manifest, corpus = load_project(migrated_project)
    save_project(migrated_project, manifest, corpus)
    assert_rules(migrated_project, PATTERNS)
    edit_table({
        "project_id": manifest["id"],
        "kind": "regex_rules",
        "table_id": TABLE,
        "operation": "append",
        "entries": [{"source": r"\w", "target": "x"}],
    })
    assert_rules(migrated_project, [*PATTERNS, r"\w"])


def test_duplicate_and_package_keep_project_rules(migrated_project: Path, tmp_path: Path) -> None:
    manifest, _ = load_project(migrated_project)
    copy, _, _ = duplicate_project(manifest["id"])
    assert_rules(copy, PATTERNS)
    package = export_project_package(migrated_project, tmp_path / "backup.tfproj")
    restored, _, _ = import_project_package(package)
    assert_rules(restored, PATTERNS)
    assert_rules(migrated_project, PATTERNS)


def test_partial_settings_update_keeps_dictionary_baseline(migrated_project: Path) -> None:
    manifest, _ = load_project(migrated_project)
    action_save_project({"id": manifest["id"], "settings": {"default_language": "en"}})
    updated, _ = load_project(migrated_project)
    assert updated["settings"]["default_language"] == "en"
    assert_rules(migrated_project, PATTERNS)


def test_create_project_from_template_keeps_project_rules(migrated_project: Path) -> None:
    manifest, _ = load_project(migrated_project)
    template = action_save_project_template({"project_id": manifest["id"], "name": "旧版模板"})
    created = action_create_project_from_template({"template_id": template["id"], "name": "沿用旧版规则"})
    path = find_project_dir(created["id"])
    assert path is not None and path != migrated_project
    assert_rules(path, PATTERNS)
    assert_rules(migrated_project, PATTERNS)


def test_review_changes_only_the_matching_case_sensitive_rule(migrated_project: Path) -> None:
    manifest, _ = load_project(migrated_project)
    task = action_create_review_task({
        "project_id": manifest["id"],
        "review_type": "dictionary_patch",
        "payload": {
            "dictionary_kind": "regex_rules",
            "entries": [{"source": r"\D", "target": "x", "notes": "非数字"}],
        },
    })["task"]
    action_resolve_review_task({"project_id": manifest["id"], "review_id": task["review_id"]})
    assert_rules(migrated_project, PATTERNS)
    updated, _ = load_project(migrated_project)
    entries = updated["dictionary_set"]["sheets"]["regex_rules"]["entries"]
    assert [entry["notes"] for entry in entries] == ["", "非数字"]
