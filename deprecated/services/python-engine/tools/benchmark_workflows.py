"""Repeated runs using the packaged teaching projects or generated documents.

The command timer covers workflow compilation through exporting and recording
the run. It excludes process startup, workspace initialization, and GUI refresh.
Windows peak working sets are process lifetime high water marks.
"""
from __future__ import annotations

import argparse
from collections import Counter
from contextlib import closing
import csv
import filecmp
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import random
import re
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
import zipfile

from benchmark_statistics import peak_mib


def make_csv(file: Path, n: int):
    """Twelve overlapping topical vocabularies, background words and rare observations."""
    rng = random.Random(63287)
    topics = ("城市交通", "能源网络", "知识传播", "社会治理", "数字经济", "生态环境",
              "图书馆", "科学计量", "工业设计", "职业教育", "开放数据", "文化交流")
    with file.open("w", encoding="utf-8-sig", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["id", "title", "text", "year", "institution", "keywords"])
        for i in range(n):
            topic = i % len(topics)
            words = [f"term{topic*256+rng.randrange(320):04d}" for _ in range(52)]
            words.extend(f"base{rng.randrange(96):03d}" for _ in range(22))
            words.extend(f"rare{rng.randrange(25000):05d}" for _ in range(14))
            rng.shuffle(words)
            institution = f"研究中心{i%36:02d}"
            writer.writerow([f"D{i:06d}", f"{topics[topic]}与公共政策", " ".join(words) +
                             f" 本文分析{topics[topic]}、研究方法与产业结构变化。", 2005 + i % 20,
                             institution, topics[topic] + "；公共政策"])


def check_outputs(root: Path):
    """Hash CSV and worksheet contents without depending on ZIP timestamps or compression."""
    digest = hashlib.sha256()
    stats = {}
    csv_tables = list(root.rglob("*.csv"))
    workbooks = list(root.rglob("*.xlsx"))
    assert csv_tables and len(workbooks) == 1
    stats["csv_mib"] = round(sum(p.stat().st_size for p in csv_tables) / 2**20, 2)
    stats["xlsx_mib"] = round(workbooks[0].stat().st_size / 2**20, 2)
    for path in sorted(csv_tables):
        digest.update(path.name.encode())
        with path.open("rb") as f:
            while chunk := f.read(1 << 20):
                digest.update(chunk)
    with zipfile.ZipFile(workbooks[0]) as book:
        sheets = [n for n in book.namelist() if re.fullmatch(r"xl/worksheets/sheet\d+\.xml", n)]
        assert sheets
        rows = []
        hashes = []
        for sheet in sorted(sheets):
            with book.open(sheet) as f:
                total, tail = 0, b""
                sheet_digest = hashlib.sha256()
                while chunk := f.read(1 << 20):
                    digest.update(chunk)
                    sheet_digest.update(chunk)
                    block = tail + chunk
                    total += block.count(b"<row ")
                    tail = block[-4:]
                assert 1 < total <= 1048576
                rows.append(total - 1)
                hashes.append(sheet_digest.hexdigest())
        stats["xlsx_rows"] = rows
        stats["sheet_sha256"] = hashes
    stats["export_sha256"] = digest.hexdigest()
    return stats


def results(project: Path, synthetic=False):
    with closing(sqlite3.connect((project / "project.db").resolve().as_uri() + "?mode=ro", uri=True)) as db:
        digest = hashlib.sha256()
        counts = {}
        for name, rows, data in db.execute(
            "SELECT result_key,row_count,payload_json_gz FROM result_tables WHERE result_key!='report_files' ORDER BY result_key"
        ):
            counts[name] = rows
            digest.update(name.encode("utf8"))
            if synthetic:
                # Do not materialize another million dictionaries in the driver.
                with gzip.GzipFile(fileobj=io.BytesIO(data)) as f:
                    while chunk := f.read(1 << 20):
                        digest.update(chunk)
            else:
                table = json.loads(gzip.decompress(data))
                assert len(table) == rows, name
                digest.update(json.dumps(table, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf8"))
        assert counts["frequency_table"] and counts["topic_summary_table"]
        assert counts["term_document_table" if synthetic else "similarity_table"]
        return digest.hexdigest(), counts


def trial(root: Path, args, threads: int | None, edit_mode: str | None = None):
    workspace = root / "workspace"
    native = threads is not None
    env = {k:v for k,v in os.environ.items() if not k.startswith(("TEXTFLOW_", "VIRTUAL_ENV", "PYTHON"))}
    env.update(TEXTFLOW_WORKSPACE_ROOT=str(workspace), MPLCONFIGDIR=str(root / "fonts"), PYTHONUTF8="1",
               OPENBLAS_NUM_THREADS="1", OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", NUMEXPR_NUM_THREADS="1",
               LOKY_MAX_CPU_COUNT="6", TEXTFLOW_REQUIRE_KERNEL="1", TEXTFLOW_THREADS=str(threads or 6))
    if sys.platform == "win32":
        env["PATH"] = os.pathsep.join([str(Path(os.environ["SystemRoot"]) / "System32"), os.environ["SystemRoot"]])
    if native:
        command = [args.probe.resolve(), args.package.resolve() / "resources", workspace]
    else:
        command = [args.compat.resolve(), "native"]
    rows = {}
    if args.synthetic:
        make_csv(root / "synthetic.csv", args.synthetic)
    startup = time.perf_counter()
    with subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf8") as proc:
        serial = 0

        def call(action, **payload):
            nonlocal serial
            serial += 1
            start = time.perf_counter_ns()
            proc.stdin.write(json.dumps({"id": serial, "action": action, "payload":payload}) + "\n")
            proc.stdin.flush()
            for line in proc.stdout:
                packet = json.loads(line)
                assert packet["id"] == serial
                if packet["event"] == "error":
                    raise RuntimeError(packet["data"])
                if packet["event"] == "result":
                    return packet["data"], round((time.perf_counter_ns() - start) / 1e6, 3)
            raise RuntimeError(f"Worker terminated during {action}")

        try:
            index, _ = call("native-index")
            startup_ms = round((time.perf_counter()-startup)*1000,3)
            items = sorted(index["recent_projects"], key=lambda s: s["name"])
            assert len(items)==3
            if args.synthetic:
                items = [call("import-synthetic", rows=args.synthetic)[0]]
            for item in items:
                key, project = item["id"], Path(item["path"])
                assert project.resolve().is_relative_to(workspace)
                if args.import_only:
                    peak = peak_mib(int(proc._handle)) if sys.platform == "win32" else None
                    digest = hashlib.sha256()
                    count = 0
                    url = (project / "project.db").resolve().as_uri() + "?mode=ro"
                    with closing(sqlite3.connect(url, uri=True)) as db:
                        for row in db.execute("SELECT * FROM corpus_documents ORDER BY row_order"):
                            digest.update(repr(row).encode("utf-8"))
                            count += 1
                    assert count == args.synthetic
                    rows[item["name"] + " import"] = {
                        "mode": "import", "ms": item["import_ms"], "documents": count,
                        "preview_ms": item["preview_ms"], "sha256": digest.hexdigest(), "peak_mib": peak,
                    }
                    continue
                _, open_ms = call("open-project",project_id=key)
                modes = ["full", "incremental"] if native else ["full"]
                if edit_mode:
                    modes.append(edit_mode)
                for mode in modes:
                    if mode.startswith("edit-"):
                        changed, _ = call("change-one", project_id=key)
                        assert changed == "D000000"
                    requested = mode.removeprefix("edit-")
                    reply, wall = call("run-workflow",project_id=key,run_mode=requested,execution_mode="auto")
                    if native:
                        docs,refresh_ms=call("refresh")
                        assert docs==item["document_count"]
                    else:
                        refresh_ms=None
                    peak=peak_mib(int(proc._handle)) if sys.platform=="win32" else None
                    run=json.loads((project/"project.json").read_text(encoding="utf8"))["run_history"][-1]
                    assert reply["run_id"]==run["run_id"] and run["status"]=="completed"
                    if mode == "full":
                        first_run = run["run_id"]
                    plan=run["execution_plan"]
                    nodes = 21 if args.synthetic else 34
                    assert len(run["node_runs"])==nodes and bool(plan["mode"]=="rust")==native
                    if native:
                        assert run["run_mode"] == requested
                        if mode == "incremental":
                            assert plan["reused_documents"] == run["processed_document_count"]
                        elif mode == "edit-incremental":
                            assert run["incremental_scope"]["changed_doc_ids"] == [changed]
                            assert plan["reused_documents"] == run["processed_document_count"] - 1
                            assert not plan["io"]["request_reused"]
                        else:
                            assert plan["reused_documents"] == 0
                        if mode != "incremental":
                            assert not plan.get("result_reuse_source")
                            assert plan["total_compute_ms"] > 0
                    digest,counts=results(project, args.synthetic)
                    nfiles=len([f for f in (project/"runs"/run["run_id"]).rglob("*")
                                if f.suffix in {".xlsx",".png",".csv",".html"}])
                    record={"ms":wall, "refresh_ms":refresh_ms, "open_ms":open_ms, "peak_mib":peak,
                            "through_persist_ms":plan.get("elapsed_ms"),
                            "compute_ms":plan.get("total_compute_ms"),"workers":plan.get("workers"),
                            "nodes":nodes,"input_documents":item["document_count"],"mode":mode,
                            "result_reused":bool(plan.get("result_reuse_source")),
                            "documents":run.get("processed_document_count"),"table_rows":sum(counts.values()),"files":nfiles,
                            "io":plan.get("io"),"reused":plan.get("reused_documents"),"sha256":digest}
                    if args.synthetic:
                        assert run["processed_document_count"] == args.synthetic
                        record.update(check_outputs(project/"runs"/run["run_id"]))
                        record.update(preview_ms=item["preview_ms"],import_ms=item["import_ms"],table_counts=counts,
                                      stages={k:plan.get(k) for k in ("preparation_ms","statistics_ms","vectors_ms")})
                        if mode.startswith("edit-"):
                            baseline = rows[item["name"]+" full"]
                            assert digest != baseline["sha256"]
                            assert record["export_sha256"] != baseline["export_sha256"]
                        if mode=="incremental":
                            loaded,ms=call("load-results",project_id=key,key="term_document_table",columnar=True)
                            assert loaded["rows"]==counts["term_document_table"]
                            assert loaded["packed"] or loaded["rows"] < 4096
                            record.update(loaded,view_wall_ms=ms)
                            if sys.platform=="win32":
                                record["peak_with_table_mib"]=peak_mib(int(proc._handle))
                        if args.archive and mode == modes[-1] and mode != "edit-full":
                            archive, elapsed = call("export-history", project_id=key, run_id=first_run,
                                                    from_snapshot=True, include_audit=True, formats=["csv", "xlsx"])
                            folder = Path(archive["export_dir"])
                            assert archive["run_id"] == first_run and archive["from_snapshot"] is True
                            assert folder.resolve().is_relative_to(project.resolve()) and not archive["missing_formats"]
                            before = rows[item["name"] + " full"]
                            stats = check_outputs(folder)
                            # After editing a document the regenerated files must match
                            # the original run, not the project's current result tables.
                            original = project / "runs" / first_run / "outputs"
                            common = sorted(p.name for p in original.glob("*.csv"))
                            for name in common:
                                assert filecmp.cmp(original / name, folder / name, shallow=False), name
                            stats["identical_csv"] = common
                            # Audit tables can add worksheets and shift the original page numbers.
                            assert Counter(before["sheet_sha256"]) <= Counter(stats["sheet_sha256"])
                            for table in ("term_document_table", "cooccurrence_table", "term_year_table"):
                                path = folder / (table + ".csv")
                                assert path.name in common
                                assert path.is_file() and path.stat().st_size > 0
                                # Synthetic IDs and terms contain no line breaks.
                                with path.open("rb") as f:
                                    lines = sum(chunk.count(b"\n") for chunk in iter(lambda: f.read(1 << 20), b""))
                                assert lines == before["table_counts"][table] + 1, table
                            stats["ms"] = elapsed
                            if sys.platform == "win32":
                                stats["peak_process_mib"] = peak_mib(int(proc._handle))
                            record["archive"] = stats
                    rows[item["name"]+" "+mode]=record
            if native:
                assert not (workspace / "cache/engine.log").exists()
        finally:
            proc.stdin.close()
        assert proc.wait(timeout=60)==0
    return {"startup_ms":startup_ms,"projects":rows}


def paired_trial(args, threads: int | None, full_first: bool):
    """Each edit needs the original latest DB projection, cold output targets and equal run history.

    Running the second mode on the first mode's saved results would skip rewriting the
    large SQLite blobs. Instead, initialize a fresh process and corpus on both sides.
    """
    if not args.edit_one:
        with tempfile.TemporaryDirectory(prefix="tf-workflow-probe-") as root:
            return trial(Path(root), args, threads)
    modes = ["edit-incremental", "edit-full"]
    if full_first:
        modes.reverse()
    pair = {}
    for mode in modes:
        with tempfile.TemporaryDirectory(prefix="tf-workflow-probe-") as root:
            pair[mode] = trial(Path(root), args, threads, mode)
    data = pair["edit-incremental"]
    data["edit_order"] = modes
    data["control_startup_ms"] = pair["edit-full"]["startup_ms"]
    for name, record in pair["edit-full"]["projects"].items():
        if record["mode"] == "edit-full":
            data["projects"][name] = record
        else:
            original = data["projects"][name]
            for metric in ["sha256", "export_sha256", "table_rows", "documents"]:
                assert original[metric] == record[metric], (name, metric)
    return data


def run(args):
    labels={str(i):i for i in args.threads}
    if args.compat:
        labels["compatibility"]=None
    result={"repeat":args.repeat,"os":platform.system(),"arch":platform.machine(),"logical_cpus":os.cpu_count(),
            "trials":{key:[] for key in labels},"median":{}}
    expected={}
    for i in range(args.repeat):
        for label in (labels if i%2==0 else reversed(labels)):
            data = paired_trial(args, labels[label], full_first=bool(i % 2))
            result["trials"][label].append(data)
            for key,r in data["projects"].items():
                if label!="compatibility":
                    version = "edited" if r["mode"].startswith("edit-") else "initial"
                    project=key.rsplit(" ",1)[0]
                    assert expected.setdefault((project,version),r["sha256"])==r["sha256"], (label,key)
                    if args.synthetic and not args.import_only:
                        assert expected.setdefault(("exports",version), r["export_sha256"])==r["export_sha256"]
                        if "archive" in r:
                            checksum = r["archive"]["export_sha256"]
                            assert expected.setdefault(("archive","initial"), checksum) == checksum
            print(i+1,label,[(key[:5],row["mode"],row["ms"]) for key,row in data["projects"].items()],flush=True)
            result["median"][label]={
                key:{field:round(statistics.median(item["projects"][key][field] for item in result["trials"][label]),3)
                     for field in ["ms","compute_ms","peak_mib","refresh_ms","preview_ms"] if row.get(field) is not None}
                for key,row in data["projects"].items()}
            args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n",encoding="utf8")
    return result


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe",type=Path,required=True)
    parser.add_argument("--package",type=Path,required=True)
    parser.add_argument("--compat",type=Path)
    parser.add_argument("--repeat",type=int,default=5)
    parser.add_argument("--synthetic",type=int,default=0,help="Measure a new native project with this many generated rows")
    parser.add_argument("--import-only",action="store_true",help="Measure CSV preview and import only and verify every ordered database row")
    parser.add_argument("--archive",action="store_true",help="Regenerate CSV and XLSX from the first saved synthetic run after all other actions")
    parser.add_argument("--edit-one",action="store_true",help="After the unchanged run, edit D000000 and verify both incremental and full executions")
    parser.add_argument("--threads",type=int,nargs="+",default=[1,6])
    parser.add_argument("--output",type=Path,required=True)
    params=parser.parse_args()
    if params.archive and (not params.synthetic or params.import_only):
        parser.error("--archive requires --synthetic and excludes --import-only.")
    if params.import_only and (params.edit_one or not params.synthetic):
        parser.error("--import-only requires --synthetic and excludes --edit-one.")
    if params.edit_one and not params.synthetic:
        parser.error("--edit-one requires --synthetic.")
    if params.synthetic<0 or (params.synthetic and params.compat):
        parser.error("Use a positive --synthetic count with native runs only.")
    if params.repeat<1 or not all(1<=n<=32 for n in params.threads):
        parser.error("Use a positive repeat count and 1 to 32 threads.")
    run(params)
