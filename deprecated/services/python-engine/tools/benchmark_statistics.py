"""Four-table differential benchmark. CLI timings include JSON and cold process I/O."""
from __future__ import annotations

import argparse
import hashlib
import json
import platform
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path


def peak_mib(handle: int = -1) -> float:
    if sys.platform == "win32":
        from ctypes import Structure, byref, c_size_t, c_ulong, sizeof, windll
        from ctypes.wintypes import HANDLE

        class Counters(Structure):
            _fields_ = [("cb", c_ulong), ("faults", c_ulong)] + [
                (key, c_size_t) for key in ("peak", "working", "peak_paged", "paged", "peak_nonpaged",
                                             "nonpaged", "file", "peak_file")
            ]
        counters = Counters()
        if not windll.psapi.GetProcessMemoryInfo(HANDLE(handle), byref(counters), sizeof(counters)):
            raise RuntimeError("Cannot read peak working set")
        return round(counters.peak / 2**20, 2)
    import resource
    return round(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / (2**20 if sys.platform == "darwin" else 1024), 2)


def corpus(documents: int, width: int):
    rng = random.Random(25041)
    vocabulary = [f"术语{i}" if i % 3 else f"phrase_{i}" for i in range(350)]
    return [
        {"doc_id": f"d-{i}", "title": f"示例 {i}", "source": "模拟" if i % 5 else None,
         "year": 2017 + (i % 9) if i % 7 else None,
         "filtered_tokens": rng.choices(vocabulary[(i % 17) * 18:][:38], k=width)}
        for i in range(documents)
    ]


def worker(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from app import analysis
    from app.workflow.runtime.kernels import load_kernel, project_tables

    data = corpus(args.documents, args.tokens)
    config = {"frequency_statistics": {}, "term_document_analysis": {},
              "term_year_analysis": {}, "cooccurrence_analysis": {}}
    if args.worker == "rust":
        kernel, why = load_kernel()
        if not kernel:
            raise RuntimeError(why)
    start = time.perf_counter()
    engine_ms = None
    if args.worker == "standalone":
        request = json.dumps({"stage": "filtered", "documents": data}, ensure_ascii=False, separators=(",", ":")).encode()
        proc = subprocess.run([args.standalone], input=request, capture_output=True, check=True)
        report = json.loads(proc.stdout)
        engine_ms = report["duration_ms"]
        tables = {k: v for k, v in report["tables"].items() if k in {
            "frequency_table", "term_document_table", "term_year_table", "cooccurrence_table"}}
    elif args.worker == "rust":
        outputs = project_tables(kernel, data, config)
        tables = {k: v for payload in outputs.values() for k, v in payload.items()}
    else:
        frame = analysis.explode_tokens(data)
        tables = {
            "frequency_table": analysis.frequency_table(frame),
            "term_document_table": analysis.term_document_table(frame),
            "term_year_table": analysis.term_year_table(frame),
            "cooccurrence_table": analysis.cooccurrence_table(data, 5, 2),
        }
    duration_ms = (time.perf_counter() - start) * 1000
    memory = peak_mib() if args.worker != "standalone" else None
    # JSON equality includes the exact row and column order, numeric types, and null handling.
    digests = {k: hashlib.sha256(json.dumps(v, ensure_ascii=False, allow_nan=False,
                separators=(",", ":")).encode("utf-8")).hexdigest() for k, v in tables.items()}
    print(json.dumps({"ms": round(duration_ms, 3), "peak_mib": memory, "standalone_internal_ms": engine_ms,
                      "rows": {k: len(v) for k, v in tables.items()}, "sha256": digests}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", choices=["python", "rust", "standalone"], help=argparse.SUPPRESS)
    parser.add_argument("--standalone", type=Path, help="Also measure JSON encoding, cold process start, compute, output, and decoding")
    parser.add_argument("--documents", type=int, default=3000)
    parser.add_argument("--tokens", type=int, default=72)
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if min(args.documents, args.tokens, args.repeat) < 1:
        parser.error("Positive document, token and repeat counts required")
    if args.worker:
        worker(args)
        return
    runs = {"rust": [], "python": []}
    if args.standalone:
        runs["standalone"] = []
    result = {"python_version": platform.python_version(), "platform": platform.system(),
              "documents": args.documents, "tokens_per_document": args.tokens, "runs": runs}
    for i in range(args.repeat):
        modes = list(runs.keys())
        for mode in modes[i % len(modes):] + modes[:i % len(modes)]:
            cmd = [sys.executable, str(Path(__file__).resolve()), "--worker", mode,
                   "--documents", str(args.documents), "--tokens", str(args.tokens)]
            if args.standalone:
                cmd += ["--standalone", str(args.standalone.resolve())]
            details = json.loads(subprocess.check_output(cmd, text=True))
            for key in ("sha256", "rows"):
                value = details.pop(key)
                if result.setdefault(key, value) != value:
                    raise RuntimeError(f"{key} mismatch, iteration {i + 1}, {mode}")
            runs[mode].append(details)
    result["median_ms"] = medians = {k: statistics.median(r["ms"] for r in v) for k, v in runs.items()}
    result["speedup"] = round(medians["python"] / medians["rust"], 2)
    if "standalone" in runs:
        result["standalone_speedup"] = round(medians["python"] / medians["standalone"], 2)
        result["standalone_internal_ms"] = statistics.median(r["standalone_internal_ms"] for r in runs["standalone"])
    result["median_peak_mib"] = {k: statistics.median(r["peak_mib"] for r in v) for k, v in runs.items() if k != "standalone"}
    report = json.dumps(result, ensure_ascii=False, indent=2)
    if args.output:
        args.output.write_text(report + "\n", encoding="utf-8")
    print(report)


if __name__ == "__main__":
    main()
