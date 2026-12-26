"""Time the actual verified TextFlow worker including tokenization and NDJSON."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import time
from pathlib import Path
from statistics import median

import numpy as np
import psutil
import pyarrow.parquet as pq
from analyze import auc
from prepare import ASSETS, MTEB, fetch


def passages(root: Path):
    """Take a deterministic length-controlled subsample. Keep all corpus text local."""
    ASSETS["t2.parquet"] = (
        MTEB
        + "T2Retrieval/resolve/8731a845f1bf500a4f111cf1070785c793d10e64/data/corpus-00000-of-00001-8afe7b7a7eca49e3.parquet",
        "d4a207a9277eb1cf31f68ab6a7236cbf3e8fbf9493e0e2b577a34660929fcd17",
    )
    fetch(root, "t2.parquet")
    candidates = []
    for block in pq.ParquetFile(root / "t2.parquet").iter_batches(batch_size=4096):
        for item in block.to_pylist():
            if 100 <= len(item["text"]) <= 180:
                candidates.append((hashlib.sha256(item["id"].encode()).digest(), item["text"]))
    return [item for _, item in sorted(candidates)[:64]]


def measure(exe, model_root, engine, name, texts, threads, batch, repeats):
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("TEXTFLOW_", "PYTHON", "ORT_", "VIRTUAL_"))
    }
    if os.name == "nt":
        env["PATH"] = os.pathsep.join([os.environ["SystemRoot"] + r"\System32", os.environ["SystemRoot"]])
    env.update(
        TEXTFLOW_MODEL_DIR=str(model_root),
        RTEN_NUM_THREADS=str(threads),
        RAYON_NUM_THREADS=str(threads),
        TOKENIZERS_PARALLELISM="false",
    )
    command = [exe, "--model", name, "--backend", engine, "--threads", str(threads)]
    batches = [
        json.dumps({"items": [{"text": s} for s in texts[i : i + batch]]}, ensure_ascii=False).encode()
        + b"\n"
        for i in range(0, len(texts), batch)
    ]
    start = time.perf_counter()
    with subprocess.Popen(
        command,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    ) as proc:
        process = psutil.Process(proc.pid)

        def read(event):
            reply = json.loads(proc.stdout.readline())
            if reply["event"] != event:
                raise RuntimeError(reply)
            return reply

        try:
            ready = read("ready")
            startup = time.perf_counter() - start
            timing = []
            for _ in range(repeats + 1):
                start = time.perf_counter()
                rows = []
                for frame in batches:
                    proc.stdin.write(frame)
                    proc.stdin.flush()
                    rows.extend(read("predictions")["rows"])
                timing.append(time.perf_counter() - start)
            peak = process.memory_info()
        finally:
            proc.stdin.close()
            proc.wait(timeout=30)
    if proc.returncode or any(r["truncated"] for r in rows):
        raise ValueError("Unexpected termination or truncation")
    vectors = np.array([r["values"] for r in rows], dtype=np.float64)
    norms = np.linalg.norm(vectors, axis=1)
    if (
        vectors.shape != (len(texts), 512)
        or not np.isfinite(norms).all()
        or np.max(np.abs(norms - 1)) > 0.00001
    ):
        raise ValueError("Invalid embedding")
    result = {
        "model": name,
        "fingerprint": ready["fingerprint"],
        "engine": ready["engine"],
        "texts": len(texts),
        "tokens": sum(r["tokens"] for r in rows),
        "threads": threads,
        "batch": batch,
        "startup_ms": startup * 1000,
        "warmup_seconds": timing[0],
        "passes_seconds": timing[1:],
        "texts_per_second": len(texts) / median(timing[1:]),
        "peak_rss_mib": getattr(peak, "peak_wset", peak.rss) / (1 << 20),
    }
    return result, vectors / norms[:, None]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("exe", type=Path)
    parser.add_argument("model_root", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--threads", type=int, default=6)
    parser.add_argument("--batch", type=int, default=16)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--backends", nargs="+", default=["rten", "ort", "directml"])
    args = parser.parse_args()
    scratch = args.scratch.resolve()
    groups = {
        "ATEC+LCQMC": json.loads((scratch / "texts.json").read_bytes()),
        "T2Retrieval": passages(scratch),
    }
    pairs = json.loads((scratch / "pairs.json").read_bytes())
    labels = np.array([p["score"] for p in pairs])
    metrics = []
    reference = {}
    for name in ["bge-small-zh-v1.5", "bge-small-zh-v1.5-int8"]:
        for backend in args.backends:
            for corpus, texts in groups.items():
                result, vectors = measure(
                    args.exe.resolve(),
                    args.model_root.resolve(),
                    backend,
                    name,
                    texts,
                    args.threads,
                    args.batch,
                    args.repeats,
                )
                ref = reference.setdefault(corpus, vectors)
                result["corpus"] = corpus
                result["mean_cosine_to_first"] = float((ref * vectors).sum(axis=1).mean())
                if corpus == "ATEC+LCQMC":
                    scores = (vectors[::2] * vectors[1::2]).sum(axis=1)
                    result["auc"] = auc(scores, labels)
                print(
                    name,
                    backend,
                    corpus,
                    round(result["texts_per_second"], 2),
                    round(result["peak_rss_mib"], 1),
                    round(result["mean_cosine_to_first"], 5),
                    flush=True,
                )
                metrics.append(result)
                args.report.write_text(
                    json.dumps(metrics, indent=2, allow_nan=False) + "\n", encoding="utf8"
                )


if __name__ == "__main__":
    main()
