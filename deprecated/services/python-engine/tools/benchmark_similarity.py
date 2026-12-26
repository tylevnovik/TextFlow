"""Compare identical TF-IDF matrices. Timing excludes feature preparation and imports."""
from __future__ import annotations

import argparse
import hashlib
import json
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path

from benchmark_statistics import peak_mib

MODES = ("dense", "blocked", "rust")
PARAMS = {"min_similarity": 0.2, "similarity_top_k": 200, "feature_term_count": "all"}


def fixture(count):
    rng = random.Random(441)
    vocabulary = [f"研究{i}" for i in range(12000)]
    return [{"doc_id": f"d-{count-i}", "title": f"文献 {i}", "institution": f"单位 {i%30}",
             "year": 2010 + i % 12, "filtered_tokens": rng.choices(vocabulary[i%60*185:][:210], k=30)}
            for i in range(count)]


def dense(corpus, bundle):
    # Reproduce the previous algorithm including its full matrix and sorted row list.
    matrix = (bundle.matrix @ bundle.matrix.T).toarray()
    ids = bundle.doc_ids
    rows = []
    for i, left in enumerate(ids):
        for j in range(i + 1, len(ids)):
            score = float(matrix[i, j])
            if score < PARAMS["min_similarity"]:
                continue
            a, b = corpus[i], corpus[j]
            rows.append({"doc_id_a": left, "doc_id_b": ids[j], "title_a": a["title"], "title_b": b["title"],
                         "year_a": a["year"], "year_b": b["year"], "institution_a": a["institution"],
                         "institution_b": b["institution"], "similarity": round(score, 6), "similarity_method": "cosine"})
    rows.sort(key=lambda r: (-r["similarity"], r["doc_id_a"], r["doc_id_b"]))
    return rows[:PARAMS["similarity_top_k"]]


def worker(mode, n):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from app import analysis
    from app.workflow.runtime.kernels import load_kernel, project_similarity

    corpus = fixture(n)
    _, bundle = analysis.tfidf_feature_bundle(corpus, PARAMS)
    kernel, reason = load_kernel()
    if not kernel:
        raise RuntimeError(reason)
    start = time.perf_counter()
    if mode == "dense":
        rows = dense(corpus, bundle)
    elif mode == "blocked":
        rows = analysis.document_similarity_rows(corpus, bundle, PARAMS)
    else:
        rows = project_similarity(kernel, corpus, bundle, PARAMS)
    ms = (time.perf_counter() - start) * 1000
    memory = peak_mib()
    digest = hashlib.sha256(json.dumps(rows, ensure_ascii=False, allow_nan=False).encode()).hexdigest()
    print(json.dumps({"ms": round(ms, 3), "peak_mib": memory, "rows": len(rows),
                      "nonzero": int(bundle.matrix.nnz), "sha256": digest}))


def standalone(binary: Path, docs, expected):
    # This separate timing includes request serialization, a fresh process, IDF
    # construction, search and decoding. Only the token lists are precomputed.
    options = {k: False for k in ("frequency", "term_document", "term_year", "cooccurrence")}
    options.update(similarity=True, min_similarity=PARAMS["min_similarity"], similarity_top_k=PARAMS["similarity_top_k"])
    start = time.perf_counter()
    request = json.dumps({"stage": "filtered", "documents": docs, "options": options},
                         ensure_ascii=False, separators=(",", ":")).encode()
    output = json.loads(subprocess.check_output([str(binary.resolve())], input=request))
    ms = (time.perf_counter() - start) * 1000
    rows = output["tables"]["similarity_table"]
    digest = hashlib.sha256(json.dumps(rows, ensure_ascii=False, allow_nan=False).encode()).hexdigest()
    if digest != expected:
        raise ValueError(f"Standalone similarity mismatch: {digest} vs {expected}")
    return {"ms": round(ms, 3), "internal_ms": round(output["duration_ms"], 3)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", choices=MODES, help=argparse.SUPPRESS)
    parser.add_argument("--documents", type=int, default=4000)
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--standalone", type=Path, help="Include an end-to-end measurement starting from filtered tokens")
    args = parser.parse_args()
    if args.repeat < 1 or not 2 <= args.documents <= 10000:
        parser.error("The dense baseline needs 2 to 10000 documents and at least one run")
    if args.worker:
        worker(args.worker, args.documents)
        return
    runs = {key: [] for key in MODES}
    stats = {"documents": args.documents, "tokens_per_document": 30, "params": PARAMS, "runs": runs}
    if args.standalone:
        docs = fixture(args.documents)
        stats["from_tokens"] = []
    for i in range(args.repeat):
        turn = i % len(MODES)
        for mode in MODES[turn:] + MODES[:turn]:
            cmd = [sys.executable, str(Path(__file__).resolve()), "--worker", mode, "--documents", str(args.documents)]
            results = json.loads(subprocess.check_output(cmd))
            for key in ("nonzero", "rows", "sha256"):
                value = results.pop(key)
                if stats.setdefault(key, value) != value:
                    raise ValueError(f"{mode} mismatch: {key}")
            runs[mode].append(results)
        if args.standalone:
            stats["from_tokens"].append(standalone(args.standalone, docs, stats["sha256"]))
    if args.standalone:
        for metric in ("ms", "internal_ms"):
            stats[f"median_from_tokens_{metric}"] = statistics.median(r[metric] for r in stats["from_tokens"])
    for metric in ("ms", "peak_mib"):
        stats[f"median_{metric}"] = {k: statistics.median(r[metric] for r in rows) for k, rows in runs.items()}
    data = json.dumps(stats, indent=2)
    if args.output:
        args.output.write_text(data + "\n", encoding="utf-8")
    print(data)


if __name__ == "__main__":
    main()
