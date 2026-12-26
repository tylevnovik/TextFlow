"""Measure request decoding and full JSON transfer with a fresh Compute process.

No Studio project is opened. Without --request the input is generated. With
--request, use only synthetic snapshots or data that may be used for testing.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from benchmark_parallel import peak_mib, request


def trial(binary: Path, mode: str, source: Path, payload: bytes, threads: int):
    command = [str(binary.resolve()), "--threads", str(threads)]
    message = None
    if mode == "stdio":
        command.append("--stdio")
        message = b'{"id":27,"query":' + payload + b'}\n'
    elif mode == "stdin":
        message = payload
    else:
        command.extend(["--input", str(source / f"request.{mode}")])
    start = time.perf_counter_ns()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        try:
            raw, _ = process.communicate(message, timeout=180)
        except BaseException:
            process.kill()
            process.communicate()
            raise
        wall = (time.perf_counter_ns() - start) / 1e6
        if process.returncode:
            raise RuntimeError(f"{binary.name} exited {process.returncode} reading {mode}")
        peak = peak_mib(int(process._handle)) if sys.platform == "win32" else None
    report = json.loads(raw)
    if mode == "stdio":
        if report.get("id") != 27 or "result" not in report:
            raise RuntimeError(report.get("error", "Invalid response"))
        report = report["result"]
    stable = json.dumps([report[key] for key in ("input_sha256", "options", "stage", "document_count",
                                                 "token_count", "clusters", "tables")],
                        ensure_ascii=False, sort_keys=True, allow_nan=False, separators=(",", ":")).encode()
    return {"analysis_ms": round(report["duration_ms"], 3), "wall_ms": round(wall, 3),
            "other_ms": round(wall - report["duration_ms"], 3), "peak_mib": peak,
            "bytes": len(raw), "sha256": hashlib.sha256(stable).hexdigest()}


def run(args):
    if args.request:
        read = gzip.open if args.request.suffix.lower() == ".gz" else open
        with read(args.request, "rb") as f:
            query = json.load(f)
    else:
        query = request("counts")
    payload = json.dumps(query, ensure_ascii=False, separators=(",", ":")).encode()
    compressed = gzip.compress(payload, compresslevel=1, mtime=0)
    report = {"repeat": args.repeat, "threads": args.threads, "input_bytes": len(payload),
              "gz_bytes": len(compressed), "documents": len(query["documents"]),
              "rules": len(query.get("rules", [])), "modes": {}}
    targets = [("current", args.binary)]
    if args.baseline:
        targets.insert(0, ("previous", args.baseline))
    digest = None
    with tempfile.TemporaryDirectory(prefix="tf-io-") as workspace:
        root = Path(workspace)
        (root / "request.json").write_bytes(payload)
        (root / "request.json.gz").write_bytes(compressed)
        for mode in ("json.gz", "json", "stdin", "stdio"):
            records = {key: [] for key, _ in targets}
            for i in range(args.repeat):
                for key, binary in (targets if i % 2 == 0 else reversed(targets)):
                    sample = trial(binary, mode, root, payload, args.threads)
                    digest = digest or sample["sha256"]
                    if digest != sample["sha256"]:
                        raise RuntimeError(f"Result changed in {mode} on {key}")
                    records[key].append(sample)
            summary = {key: {m: round(statistics.median(t[m] for t in samples), 3)
                             for m in ("analysis_ms", "wall_ms", "other_ms", "peak_mib", "bytes")
                             if samples[0][m] is not None} for key, samples in records.items()}
            print(mode, summary, flush=True)
            report["modes"][mode] = {"median": summary, "records": records}
    report["sha256"] = digest
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--request", type=Path)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--threads", type=int, default=6)
    parser.add_argument("--output", type=Path)
    config = parser.parse_args()
    if config.repeat <= 0 or not 1 <= config.threads <= 32:
        parser.error("Choose a positive repeat count and 1 to 32 threads.")
    run(config)
