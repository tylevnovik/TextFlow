"""Measure XNLI three-class accuracy and batch sensitivity on a local verified worker.

Run once for each pinned model/worker pair. Never bypass the production model
store. Keep raw examples and per-example outputs out of the metrics report.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import time
from hashlib import sha256
from pathlib import Path

import numpy as np
import pyarrow.parquet as pq
from prepare import ASSETS, fetch

ROOT = "https://huggingface.co/datasets/facebook/xnli/resolve/b8dd5d7af51114dbda02c0e3f6133f332186418e/"
CHECKSUMS = {
    "zh": "0588db7da3ed00a677dc6ac521e9b3e1c8ecf286ea0c2182b9a6a346b22c4645",
    "en": "8f0fd1e105091e0f11cd37f9b2bc382f16de9949aa9471e1366b2605ba037167",
}
LABELS = ["entailment", "neutral", "contradiction"]


def read_data(root, lang, n):
    filename = lang + ".parquet"
    ASSETS[filename] = (ROOT + lang + "/test-00000-of-00001.parquet", CHECKSUMS[lang])
    fetch(root, filename)
    table = pq.read_table(root / filename)
    info = json.loads(table.schema.metadata[b"huggingface"])["info"]
    if info["features"]["label"]["names"] != LABELS or not 1 <= n <= len(table):
        raise ValueError("invalid XNLI labels or example count")
    selected = sorted(range(len(table)), key=lambda i: sha256(f"textflow-v1/xnli/{i}".encode()).digest())[
        :n
    ]
    rows = table.take(selected).to_pylist()
    inputs = [{"text": item["premise"], "pair": item["hypothesis"]} for item in rows]
    return inputs, np.array([item["label"] for item in rows], dtype=np.int64)


def measure(proc, records, width, ordered):
    order = list(range(len(records)))
    if ordered:
        order.sort(key=lambda i: len(records[i]["text"]) + len(records[i]["pair"]))
    values = np.empty((len(records), 3))
    tokens = np.empty(len(records), dtype=np.int64)
    truncated = 0
    start = time.perf_counter()
    for i in range(0, len(records), width):
        indices = order[i : i + width]
        frame = {"items": [records[j] for j in indices]}
        proc.stdin.write(json.dumps(frame, ensure_ascii=False).encode() + b"\n")
        proc.stdin.flush()
        reply = json.loads(proc.stdout.readline())
        if reply["event"] != "predictions":
            raise ValueError(reply)
        for index, row in zip(indices, reply["rows"], strict=True):
            values[index] = row["values"]
            tokens[index] = row["tokens"]
            truncated += int(row["truncated"])
    duration = time.perf_counter() - start
    if not np.isfinite(values).all() or truncated or np.any(tokens > 512):
        raise ValueError("truncation or invalid numbers")
    return values, tokens, duration


def evaluate(proc, records, y, mode, reference):
    logits, tokens, duration = measure(proc, records, 1 if mode == "single" else 16, mode == "by_length")
    predicted = logits.argmax(axis=1)
    counts = np.bincount(y * 3 + predicted, minlength=9).reshape(3, 3)
    result = {
        "mode": mode,
        "pairs_per_second": len(y) / duration,
        "seconds": duration,
        "confusion": counts.tolist(),
        "accuracy": float((predicted == y).mean()),
        "max_tokens": int(tokens.max()),
    }
    if reference is not None:
        other, n = reference
        if not np.array_equal(n, tokens):
            raise ValueError("token count changed across modes")
        changed = predicted != other.argmax(axis=1)
        result.update(
            changed_from_single=int(changed.sum()), max_logit_delta=float(np.abs(logits - other).max())
        )
    return result, (logits, tokens)


def run(args, tests, backend):
    command = [
        args.exe.resolve(),
        "--model",
        args.model,
        "--backend",
        backend,
        "--threads",
        str(args.threads),
    ]
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("TEXTFLOW_", "ORT_", "VIRTUAL_", "PYTHON"))
    }
    if os.name == "nt":
        env["PATH"] = os.pathsep.join([os.environ["SystemRoot"] + r"\System32", os.environ["SystemRoot"]])
    env.update(
        TEXTFLOW_MODEL_DIR=str(args.model_root.resolve()),
        TOKENIZERS_PARALLELISM="false",
        RTEN_NUM_THREADS=str(args.threads),
        RAYON_NUM_THREADS=str(args.threads),
    )
    with subprocess.Popen(
        command,
        env=env,
        stdout=subprocess.PIPE,
        stdin=subprocess.PIPE,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    ) as process:
        try:
            ready = json.loads(process.stdout.readline())
            if ready["event"] != "ready":
                raise ValueError(ready)
            record = {"engine": ready["engine"], "fingerprint": ready["fingerprint"], "results": {}}
            for lang, (inputs, labels) in tests.items():
                measure(process, inputs[:16], 16, False)
                single = None
                rows = []
                modes = ("by_length",) if args.packed_only else ("single", "batched", "by_length")
                for mode in modes:
                    result, scores = evaluate(process, inputs, labels, mode, single)
                    if single is None:
                        single = scores
                    rows.append(result)
                    print(
                        backend,
                        lang,
                        mode,
                        round(result["accuracy"], 5),
                        result.get("changed_from_single", 0),
                        round(result["pairs_per_second"], 1),
                        flush=True,
                    )
                record["results"][lang] = rows
            return record
        finally:
            process.stdin.close()
            process.wait(timeout=60)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("exe", type=Path)
    parser.add_argument("model_root", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--model", default="minilm-xnli")
    parser.add_argument("--threads", type=int, default=6)
    parser.add_argument("--pairs", type=int, default=512)
    parser.add_argument(
        "--packed-only", action="store_true", help="evaluate only stable length-sorted batches of 16"
    )
    parser.add_argument("--backends", nargs="+", default=["rten", "ort", "directml"])
    args = parser.parse_args()
    if args.output.exists():
        raise FileExistsError(args.output)
    tests = {lang: read_data(args.scratch, lang, args.pairs) for lang in CHECKSUMS}
    if not np.array_equal(tests["zh"][1], tests["en"][1]):
        raise ValueError("XNLI parallel examples are not aligned")
    results = {
        "model": args.model,
        "threads": args.threads,
        "pairs_per_language": args.pairs,
        "labels": LABELS,
        "worker_sha256": sha256(args.exe.read_bytes()).hexdigest(),
        "runs": [],
    }
    for backend in args.backends:
        results["runs"].append(run(args, tests, backend))
        args.output.write_text(json.dumps(results, indent=2, allow_nan=False) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
