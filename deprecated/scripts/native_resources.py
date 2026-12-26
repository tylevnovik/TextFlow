"""Pack the generated teaching templates without repeating the 138k-entry dictionary.

Only build-time code runs here. The installer contains SQLite data and JSON.
Materialization into a disposable directory is implemented in textflow-core.
"""
from __future__ import annotations

from contextlib import closing
import gzip
import json
from pathlib import Path
import shutil
import sqlite3

SHARED = ("schema_meta", "dictionary_sets", "dictionary_collections", "dictionary_tables", "artifacts")
CHANGED = ("corpus_documents", "result_tables", "dictionary_entries")


def digest_tables(path: Path) -> dict[str, str]:
    """Hash typed SQLite row values in primary-key order, independently of page layout."""
    import hashlib
    import struct
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        result = {}
        for table in SHARED + CHANGED:
            digest = hashlib.sha256()
            for row in db.execute(f"SELECT * FROM {table} ORDER BY 1"):
                for cell in row:
                    if cell is None:
                        digest.update(b"N")
                        continue
                    if isinstance(cell, bytes):
                        tag, raw = b"B", cell
                    elif isinstance(cell, int):
                        tag, raw = b"I", str(cell).encode("ascii")
                    elif isinstance(cell, str):
                        tag, raw = b"T", cell.encode("utf8")
                    else:
                        raise ValueError(f"Unexpected {table} column type {type(cell)}")
                    digest.update(tag + struct.pack("<I", len(raw)))
                    digest.update(raw)
            result[table] = digest.hexdigest()
    return result


def _delta(project: Path, blank: bytes, target: Path) -> int:
    if target.exists():
        raise FileExistsError(target)
    with closing(sqlite3.connect(":memory:")) as db:
        db.deserialize(blank)
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("ATTACH DATABASE ? AS sample", (str(project.resolve(strict=True)),))
        db.execute("ATTACH DATABASE ? AS delta", (str(target),))
        # Verify all tables we do not patch. A changing schema should fail a
        # build instead of silently producing a different project.
        def check_equal(table: str, fields: str = "*"):
            for a, b in (("sample", "main"), ("main", "sample")):
                if db.execute(f"SELECT {fields} FROM {a}.{table} EXCEPT SELECT {fields} FROM {b}.{table} LIMIT 1").fetchone():
                    raise ValueError(f"{project.name}: unexpected {table} difference")

        check_equal("sqlite_schema", "type,name,tbl_name,sql")
        for table in SHARED:
            check_equal(table)
        if db.execute("SELECT entry_pk FROM main.dictionary_entries EXCEPT SELECT entry_pk FROM sample.dictionary_entries LIMIT 1").fetchone():
            raise ValueError("Teaching dictionary removed a shared key")
        if db.execute("SELECT 1 FROM main.corpus_documents LIMIT 1").fetchone():
            raise ValueError("Blank project contains documents")
        if db.execute("SELECT 1 FROM sample.corpus_documents WHERE doc_id NOT LIKE 'DEMO-%' LIMIT 1").fetchone():
            raise ValueError("Teaching data must use generated DEMO document identifiers")
        with db:
            for table in CHANGED:
                exclude = " EXCEPT SELECT * FROM main.dictionary_entries" if table == "dictionary_entries" else ""
                db.execute(f"CREATE TABLE delta.{table} AS SELECT * FROM sample.{table}{exclude}")
            count = db.execute("SELECT count(*) FROM delta.dictionary_entries").fetchone()[0]
            db.execute("DELETE FROM main.result_tables")
            for table in CHANGED:
                db.execute(f"INSERT OR REPLACE INTO main.{table} SELECT * FROM delta.{table}")
                check_equal(table)
        return count


def pack_resources(catalog: Path, sample: Path, root: Path) -> None:
    spec = json.loads((sample / "bundled_workspace.json").read_text(encoding="utf-8-sig"))
    if spec["source_set"] != "generated-teaching" or spec["project_count"] != 3:
        raise ValueError("Refusing an unverified data source")
    root.mkdir()
    shutil.copyfile(catalog, root / "native-catalog.json")
    dest = root / "bundled_sample_workspace"
    dest.mkdir()
    blank = sample / "blank/project.db.gz"
    blank_data = gzip.decompress(blank.read_bytes())
    (dest / "blank").mkdir()
    for name in ("project.db.gz", "project.json"):
        shutil.copyfile(sample / "blank" / name, dest / "blank" / name)
    projects = dest / "projects"
    projects.mkdir()
    shutil.copyfile(sample / "projects/workspace.json", projects / "workspace.json")
    sources = sorted((sample / "projects").glob("*.tfproj"))
    if len(sources) != spec["project_count"]:
        raise ValueError("Unexpected teaching project count")
    for src in sources:
        dst = projects / src.name
        dst.mkdir()
        info = json.loads((src / "project.json").read_text(encoding="utf8"))
        if info["run_history"] or not info["document_count"]:
            raise ValueError("Teaching template must contain unprocessed documents")
        shutil.copyfile(src / "project.json", dst / "project.json")
        for sub in ("corpus/imported", "dictionaries", "cache", "metadata", "runs", "exports"):
            (dst / sub).mkdir(parents=True)
        for item in sorted((src / "metadata").glob("*.json")):
            shutil.copyfile(item, dst / "metadata" / item.name)
        added = _delta(src / "project.db", blank_data, dst / "seed.db")
        print(f"{info['name']} · {info['document_count']} documents, {added} dictionary changes", flush=True)
    spec["seed_format"] = "sqlite-delta-v1"
    (dest / "bundled_workspace.json").write_text(json.dumps(spec, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
