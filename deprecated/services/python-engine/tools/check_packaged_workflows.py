"""Run all three generated projects with the frozen engine and no toolchain on PATH."""
from __future__ import annotations

import argparse
import gzip
import json
import os
import sqlite3
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path


def check(binary: Path, root: Path) -> list[dict]:
    workspace = root / "workspace"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTHON", "TEXTFLOW_", "VIRTUAL_ENV"))}
    env.update(TEXTFLOW_WORKSPACE_ROOT=str(workspace), MPLCONFIGDIR=str(root / "fonts"),
               PYTHONUTF8="1", OMP_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1",
               NUMEXPR_NUM_THREADS="1", LOKY_MAX_CPU_COUNT="6", TEXTFLOW_REQUIRE_KERNEL="1")
    if os.name == "nt":
        env["PATH"] = os.pathsep.join([str(Path(os.environ["SystemRoot"]) / "System32"), os.environ["SystemRoot"]])
    else:
        env["PATH"] = "/usr/bin:/bin"
    catalog = json.loads((binary.parent / "_internal/app/native-catalog.json").read_text(encoding="utf-8"))
    if workspace.exists():
        raise ValueError("Provide a fresh verification directory")
    reports = []
    with subprocess.Popen([binary, "native"], env=env, cwd=root, encoding="utf8",
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        serial = 0

        def call(action: str, **payload):
            nonlocal serial
            serial += 1
            request = {"id": serial, "action": action, "payload": payload}
            proc.stdin.write(json.dumps(request, ensure_ascii=False) + "\n")
            proc.stdin.flush()
            last = None
            for line in proc.stdout:
                frame = json.loads(line)
                assert frame["id"] == serial
                if frame["event"] == "error":
                    raise RuntimeError(f"{action} failed after {last}: {frame['data']}")
                if frame["event"] == "result":
                    return frame["data"]
                last = frame["data"]["message"]
            raise RuntimeError(f"{action} ended unexpectedly: {last}")

        try:
            index = call("native-index")
            for key in ("node_definitions", "profiles", "port_compatibility"):
                assert index[key] == catalog[key], f"Packaged catalog mismatch in {key}"
            assert not index["plugin_errors"]
            assert sorted(p["document_count"] for p in index["recent_projects"]) == [240, 240, 360]
            for item in sorted(index["recent_projects"], key=lambda p: p["name"]):
                print("Starting", item["name"], flush=True)
                started = time.perf_counter()
                pid = item["id"]
                call("open-project", project_id=pid)
                result = call("run-workflow", project_id=pid, run_mode="full", execution_mode="auto")
                project = Path(item["path"])
                manifest = json.loads((project / "project.json").read_text(encoding="utf-8"))
                run = manifest["run_history"][-1]
                assert run["run_id"] == result["run_id"] and run["status"] == "completed"
                elapsed = time.perf_counter() - started
                with sqlite3.connect((project / "project.db").as_uri() + "?mode=ro", uri=True) as db:
                    counts = {}
                    for key, blob in db.execute("SELECT result_key,payload_json_gz FROM result_tables"):
                        raw = gzip.decompress(blob)
                        value = json.loads(raw)
                        json.dumps(value, allow_nan=False)
                        if value:
                            counts[key] = len(value)
                db.close()
                assert counts.get("frequency_table") and counts.get("term_document_table"), counts
                export = call("export-project", project_id=pid, formats=["csv", "xlsx", "png", "html"])
                files = [Path(entry["path"]) for entry in export["files"]]
                assert {".csv", ".png", ".xlsx", ".html"} <= {f.suffix for f in files}, export
                for f in files:
                    assert f.is_relative_to(project) and f.stat().st_size > 0
                    if f.suffix == ".xlsx":
                        with zipfile.ZipFile(f) as z:
                            assert z.testzip() is None
                    if f.suffix == ".png":
                        with f.open("rb") as stream:
                            assert stream.read(8) == b"\x89PNG\r\n\x1a\n"
                plan = run["execution_plan"]
                groups = plan["groups"]
                algorithms = plan.get("algorithms", {})
                assert any(g["backend"] == "rust" and len(g["node_ids"]) >= 3 for g in groups), groups
                for kind in ("tokenize", "similarity_analysis"):
                    node_id = next(n["node_id"] for n in run["node_runs"] if n["node_type"] == kind)
                    assert algorithms[node_id]["backend"] == "rust", (kind, algorithms)
                assert plan["shared_inputs"]["tfidf"] > 0, plan
                assert counts.get("topic_summary_table") and counts.get("similarity_table")
                assert not export.get("missing_formats"), export
                reports.append({"name": item["name"], "documents": item["document_count"],
                                "completed": len(run["node_runs"]), "duration_seconds": round(elapsed, 3),
                                "exported_files": len(files), "rows": counts,
                                "algorithms": algorithms, "shared_inputs": plan["shared_inputs"],
                                "fused": [g["node_ids"] for g in groups if g["backend"] == "rust"]})
                print(json.dumps(reports[-1], ensure_ascii=False), flush=True)
        finally:
            proc.stdin.close()
            proc.wait(timeout=30)
    assert proc.returncode == 0
    return reports


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tf-workflows-") as folder:
        report = check(args.engine.resolve(strict=True), Path(folder))
    if args.report:
        args.report.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
