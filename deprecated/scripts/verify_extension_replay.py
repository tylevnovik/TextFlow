"""Replay the synthetic GPUI migration and plugin fixture in packaged Windows Compute builds."""
from __future__ import annotations

import argparse
import csv
import gzip
import hashlib
import json
import sqlite3
import tempfile
from contextlib import closing
from pathlib import Path

from verify_native_package import OUTPUT, check_archives, load, run, unpack


def fingerprint(tables: dict) -> str:
    values = json.dumps(tables, ensure_ascii=False, sort_keys=True, allow_nan=False, separators=(",", ":"))
    return hashlib.sha256(values.encode()).hexdigest()


def read_fixture(replay: Path):
    frames = replay / "frames"
    assert (frames / "verified.txt").read_text(encoding="utf8").strip() == "GPUI replay complete"
    project, = (replay / "workspace/projects").glob("*迁移*.tfproj")
    manifest = load(project / "project.json")
    migration = load(project / "migration.json")
    assert migration["source_id"] == "old" and migration["documents"] == 3
    assert manifest["settings"]["dictionary_baseline"] == "project"
    assert (project / migration["original_manifest"]).read_bytes() == (frames / "archive.tfproj/project.json").read_bytes()
    db = (project / "project.db").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(db, uri=True)) as reader:
        assert reader.execute("SELECT COUNT(*) FROM dictionary_tables WHERE built_in=1").fetchone() == (0,)
        assert reader.execute("SELECT source FROM dictionary_entries").fetchall() == [("因此",)]
        tables = {key: json.loads(gzip.decompress(blob)) for key, blob in reader.execute(
            "SELECT result_key,payload_json_gz FROM result_tables"
        )}
    # Studio records export filenames separately from the computed values.
    tables.pop("report_files", None)
    assert tables["keyword_result"] and tables["wasm_table"] and tables["frequency_table"]
    history = manifest["run_history"][-1]
    directory = project / "runs" / history["run_id"]
    request = directory / "request.json.gz"
    with gzip.open(request) as file:
        options = json.load(file)["options"]
    assert options["keyword_method"] == "yake"
    module = options["table_steps"][0]["action"]["config"]["sha256"]
    with (directory / "outputs/wasm_table.csv").open(encoding="utf-8-sig", newline="") as file:
        rows = [{"term": row["term"], "tf": int(row["tf"]), "share_percent": float(row["share_percent"])}
                for row in csv.DictReader(file)]
    assert rows == tables["wasm_table"], "Plugin CSV differs from the saved plugin table"
    return request, history["execution_plan"]["input_sha256"], module, tables


def verify(replay: Path, distributions: list[Path]) -> dict:
    request, input_id, module_id, tables = read_fixture(replay.resolve(strict=True))
    table_id = fingerprint(tables)
    checks = []
    for dist in distributions:
        files = check_archives(dist)
        archive, = [name for name in files if name.startswith("TextFlow-Compute-") and name.endswith(".zip")]
        with tempfile.TemporaryDirectory(prefix="tf-extension-") as scratch:
            folder = Path(scratch).resolve()
            unpack(dist / archive, folder)
            module = folder / "term-share.wasm"
            assert hashlib.sha256(module.read_bytes()).hexdigest() == module_id, "Wrong plugin version"
            command = [folder / "textflow-compute.exe", "--input", request]
            rejected = run(command, folder, raw=True)
            assert rejected.returncode and module_id.encode() in rejected.stderr, "Expected missing plugin error"
            for threads in (1, 6):
                proc = run([*command, "--threads", str(threads), "--plugin", module], folder)
                result = json.loads(proc.stdout)
                assert result["input_sha256"] == input_id, "Input digest differs from Studio"
                output = result["tables"]
                assert output.keys() == tables.keys(), sorted(output.keys() ^ tables.keys())
                for key in tables:
                    assert output[key] == tables[key], f"Different values in {key} with {threads} thread(s)"
                assert fingerprint(output) == table_id
                checks.append({"package": dist.name, "archive_sha256": files[archive], "threads": threads,
                               "input_sha256": input_id, "compared": len(output),
                               "rows": sum(map(len, output.values())), "tables_sha256": table_id})
                print(f"{dist.name} · {threads} thread(s) · {len(tables)} tables verified")
    return {"documents": 3, "preserves_manifest": True, "uses_saved_dictionary": True, "enabled_only": True,
            "keyword_method": "yake", "keyword_rows": len(tables["keyword_result"]), "module_sha256": module_id,
            "plugin_csv_rows": len(tables["wasm_table"]), "tables": sorted(tables), "checks": checks}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path, help="Completed smoke-native.ps1 replay directory containing frames/ and workspace/")
    parser.add_argument("--dist", type=Path, action="append", help="Trusted release directory. Can be repeated.")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Run without -O. This verification uses assertions.")
    report = verify(args.replay, args.dist or [OUTPUT])
    if args.report:
        args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
