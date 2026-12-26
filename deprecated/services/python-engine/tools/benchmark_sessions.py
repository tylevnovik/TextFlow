"""Alternate self-contained queries and a bound dictionary over a single pipe.

Only the rules from the supplied test request are used. Each pair contains
one new short document. Client JSON encoding and decoding are outside timings.
"""
import argparse
import gzip
import hashlib
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path

from benchmark_parallel import peak_mib


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def run(args):
    read = gzip.open if args.request.suffix.lower() == ".gz" else open
    with read(args.request, "rb") as source:
        rules = json.load(source)["rules"]
    report = {"rules": len(rules), "repeat": args.repeat, "threads": args.threads}
    records = {"inline": [], "bound": []}
    digest = hashlib.sha256()
    command = [str(args.binary.resolve()), "--threads", str(args.threads), "--stdio"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        counter = 0

        def send(**kwargs):
            nonlocal counter
            counter += 1
            payload = encode({"id": counter, **kwargs}) + b"\n"
            start = time.perf_counter_ns()
            proc.stdin.write(payload)
            proc.stdin.flush()
            line = proc.stdout.readline()
            ms = (time.perf_counter_ns() - start) / 1e6
            response = json.loads(line)
            if response["id"] != counter or "error" in response:
                raise RuntimeError(response.get("error", "Mismatched request ID"))
            return response, {"ms": round(ms, 4), "input_bytes": len(payload), "output_bytes": len(line)}

        try:
            # Separate process startup from the dictionary transfer and first analysis.
            send(clear_rules=True)
            loaded, report["bind"] = send(bind_rules=rules)
            assert loaded["rule_count"] == len(rules)
            for i in range(args.repeat + 1):
                query = {"documents": [{"doc_id": "D000000", "raw_text":
                          f"沿海城市的绿色交通与可持续发展。长江流域治理、技术创新与知识传播。 case{i}"}]}
                pair = {"inline": {"query": dict(query, rules=rules)},
                        "bound": {"query": query, "rules_sha256": loaded["rules_sha256"]}}
                values = []
                for name in (pair if i % 2 == 0 else reversed(pair)):
                    response, durations = send(**pair[name])
                    result = response["result"]
                    durations["compiled_hit"] = "reused_rule_program" in result["batches"]
                    records[name].append(durations)
                    values.append([result[k] for k in ("input_sha256", "options", "enabled_rules",
                                                       "document_count", "token_count", "clusters", "tables")])
                if values[0] != values[1]:
                    raise RuntimeError(f"Bound dictionary changed results in round {i}")
                digest.update(encode(values[0]))
            send(clear_rules=True)
            proc.stdin.close()
            if proc.wait(timeout=60):
                raise RuntimeError("Compute exited with an error")
            if sys.platform == "win32":
                report["peak_mib"] = peak_mib(int(proc._handle))
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

    report["sha256"] = digest.hexdigest()
    for mode, rows in records.items():
        first = rows.pop(0)
        report[mode] = {"first": first, "trials": rows,
                        "median_ms": round(statistics.median(row["ms"] for row in rows), 4),
                        "compiled_hits": sum(row["compiled_hit"] for row in rows)}
        print(mode, "first", first, "median_ms", report[mode]["median_ms"], "hits", report[mode]["compiled_hits"])
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--request", type=Path, required=True)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--threads", type=int, default=6)
    parser.add_argument("--output", type=Path, required=True)
    config = parser.parse_args()
    if config.repeat <= 0 or not 1 <= config.threads <= 32:
        parser.error("Choose a positive repeat count and 1 to 32 threads.")
    run(config)
