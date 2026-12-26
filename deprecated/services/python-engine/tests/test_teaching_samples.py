import gzip
import json
import sqlite3

import pytest

from app.samples.bundled_workspace import build_bundled_sample_workspace, restore_bundled_sample_workspace
from app.samples.projects import _append_dictionary_terms
from app.samples.teaching import NOTICE, generate_sources
from app.samples.seed_sources import assert_sample_seed_can_ship
from app.storage.projects import list_project_dirs, load_project


def test_teaching_rule_ids_are_independent_of_build_and_input_order():
    def rules(rows, *, sample="project-a", kind="synonym"):
        manifest = {}
        _append_dictionary_terms(manifest, {kind: rows}, sample_slug=sample)
        entries = manifest["dictionary_set"]["collections"][kind]["tables"][0]["entries"]
        return {entry["source"]: entry["id"] for entry in entries}

    seed = [("语料", "文档"), ("text", None)]
    ids = rules(seed)
    assert ids == rules(list(reversed(seed)))
    assert len(set(ids.values())) == 2
    assert ids["语料"] != rules([("语料", "文本")])["语料"]
    assert ids["text"] != rules(seed, sample="project-b")["text"]
    assert ids["text"] != rules(seed, kind="stopword")["text"]


def test_generated_source_schema_and_redistribution(monkeypatch, tmp_path):
    monkeypatch.delenv("TEXTFLOW_ALLOW_RESTRICTED_SAMPLE_DATA", raising=False)
    sources = generate_sources(tmp_path, 8)
    for source in sources:
        assert_sample_seed_can_ship(source)
        assert source.path.name == f"teaching-{source.source_profile}.csv"
        assert len(source.path.read_text(encoding="utf-8-sig").splitlines()) == 9


@pytest.mark.engine_full
def test_teaching_bootstrap_ignores_local_seed_overrides(monkeypatch, tmp_path, isolated_workspace):
    monkeypatch.delenv("TEXTFLOW_ALLOW_RESTRICTED_SAMPLE_DATA", raising=False)
    monkeypatch.delenv("TEXTFLOW_SAMPLE_PROJECT_ROW_LIMIT", raising=False)
    monkeypatch.setattr("app.samples.projects.default_sample_seed_sources", lambda: pytest.fail("unexpected local export discovery"))
    root = build_bundled_sample_workspace(tmp_path / "teaching", teaching=True)
    with pytest.raises(ValueError):
        build_bundled_sample_workspace(root, teaching=True)
    metadata = json.loads((root / "bundled_workspace.json").read_text(encoding="utf-8"))
    assert metadata["source_set"] == "generated-teaching"
    assert metadata["project_count"] == 3
    blank = root / "blank"
    seed = json.loads((blank / "project.json").read_text(encoding="utf-8"))
    assert not seed["run_history"] and not seed["source_files"] and not seed["document_count"]
    with gzip.open(blank / "project.db.gz") as dumped:
        (tmp_path / "seed.db").write_bytes(dumped.read())
    with sqlite3.connect(tmp_path / "seed.db") as db:
        assert db.execute("select count(*) from corpus_documents").fetchone()[0] == 0
        assert db.execute("select count(*) from dictionary_entries").fetchone()[0] > 1000
    db.close()
    assert restore_bundled_sample_workspace(isolated_workspace, template_root=root)
    assert not (isolated_workspace / "blank").exists()
    assert len(list_project_dirs()) == 3
    counts = []
    for project in list_project_dirs():
        row, corpus = load_project(project)
        counts.append(len(corpus))
        assert row["description"].startswith(NOTICE)
        assert row["workflow_definitions"]
        assert all(w["meta"]["execution_profile"] == "rust-v1" for w in row["workflow_definitions"])
        assert all(item["redistribution"] == "approved" and item["relative_path"] == "" for item in row["source_files"])
        assert all("DEMO-" in item["doc_id"] and item["year"] for item in corpus)
        assert not list((project / "corpus" / "imported").glob("*"))
        assert not (project / "metadata" / "sample_seed").exists()
    assert sorted(counts) == [240, 240, 360]
