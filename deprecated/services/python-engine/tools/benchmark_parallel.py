"""Differential CPU measurements for Studio's independent Rust executable.

Each run has one fresh --stdio process. Send one request and keep stdin open
until we can read the process's peak working set. Timing includes neither fixture
construction nor Python decoding in the reported analysis measurement.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path

from benchmark_similarity import fixture
from benchmark_statistics import corpus, peak_mib


def request(case):
    options = {}
    stage = "filtered"
    if case == "counts":
        documents = corpus(3000, 72)
    elif case == "rare":
        rng = random.Random(9413)
        documents = [{"doc_id": str(i), "filtered_tokens": [str(rng.randrange(12000)) for _ in range(48)]}
                     for i in range(900)]
        options = {"frequency": False, "term_year": False, "term_document": False}
    elif case in ("sparse", "shared"):
        documents = fixture(4000 if case == "sparse" else 2200)
        if case == "shared":
            for doc in documents:
                doc["filtered_tokens"].extend(f"common_{i}" for i in range(20))
        options = {"frequency": False, "cooccurrence": False, "term_document": False,
                   "term_year": False, "similarity": True}
    elif case == "raw":
        stage = "raw"
        documents = [{"doc_id": str(i),
                      "raw_text": ("城市交通规划中，轨道交通换乘与开放数据关联。知识共享影响数字图书馆的合作网络。" * 4)
                      + f"专题 {i % 31}."} for i in range(1200)]
    elif case in ("mixed", "small"):
        documents = corpus(2000 if case == "mixed" else 12, 48)
        for i, doc in enumerate(documents):
            doc["institution"] = f"研究所 {i % 12}"
        options = {name: True for name in ["similarity", "feature_terms", "keywords", "institution_keywords",
                                            "document_clusters", "keyword_clusters", "institution_topics"]}
        options["cluster_k"] = 6
    else:
        raise ValueError(case)
    return {"documents": documents, "stage": stage, "options": options}


def trial(binary: Path, threads: int, message: bytes):
    env = os.environ.copy()
    env["TEXTFLOW_THREADS"] = str(threads)
    with subprocess.Popen([str(binary.resolve()), "--stdio"], env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        try:
            start = time.perf_counter_ns()
            process.stdin.write(message)
            process.stdin.flush()
            raw = process.stdout.readline()
            wall = (time.perf_counter_ns() - start) / 1e6
            memory = peak_mib(int(process._handle)) if sys.platform == "win32" else None
        finally:
            process.stdin.close()
        assert process.wait(timeout=15) == 0
    response = json.loads(raw)
    report = response.get("result")
    if not report:
        raise RuntimeError(response.get("error"))
    stable = json.dumps([report["tables"], report["clusters"]], ensure_ascii=False,
                        allow_nan=False, sort_keys=True, separators=(",", ":")).encode()
    return {"ms": round(report["duration_ms"], 3), "wall_ms": round(wall, 3), "peak_mib": memory,
            "sha256": hashlib.sha256(stable).hexdigest(), "parallelism": report["parallelism"],
            "documents": report["document_count"], "tokens": report["token_count"]}


def run(args):
    result = {"repeat": args.repeat, "os": platform.system(), "arch": platform.machine(),
              "logical_cpus": os.cpu_count(), "cases": {}}
    targets = [(str(n), args.binary, n) for n in args.threads]
    if args.baseline:
        targets.insert(0, ("previous", args.baseline, 6))
    for case in args.cases:
        payload = json.dumps({"id": 1, "query": request(case)}, ensure_ascii=False).encode() + b"\n"
        digest = None
        data = {key: [] for key, _, _ in targets}
        for i in range(args.repeat):
            # Alternate which build or thread count gets to run first.
            for key, exe, n in (targets if i % 2 == 0 else reversed(targets)):
                sample = trial(exe, n, payload)
                digest = digest or sample["sha256"]
                if sample["sha256"] != digest:
                    raise RuntimeError(f"Output mismatch for {case} with {key} threads")
                data[key].append(sample)
        summary = {k: {metric: round(statistics.median(r[metric] for r in v), 3)
                       for metric in ("ms", "wall_ms", "peak_mib") if v[0][metric] is not None}
                   for k, v in data.items()}
        result["cases"][case] = {"median": summary, "records": data, "sha256": digest}
        print(case, summary, flush=True)
        if args.output:
            args.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--threads", type=int, nargs="+", default=[1, 6])
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--cases", nargs="+", default=["small", "counts", "sparse", "shared", "mixed", "rare", "raw"])
    config = parser.parse_args()
    if config.repeat < 1 or not all(1 <= n <= 32 for n in config.threads):
        parser.error("Choose a positive repeat count and 1 to 32 threads.")
    run(config)
