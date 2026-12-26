"""Compare literal phrase protection, including per-node setup, on a generated sample."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sqlite3
import statistics
import sys
import time
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from app.analysis.text import TextResources, protect_phrases
from app.workflow.runtime.kernels import load_kernel


def fixture(workspace: Path, all_tables: bool = False, add_terms: int = 0) -> tuple[list[str], dict]:
    manifest = json.loads((workspace / "bundled_workspace.json").read_text(encoding="utf-8"))
    if manifest.get("source_set") != "generated-teaching":
        raise ValueError("Select a generated teaching workspace")
    sample = sorted((workspace / "projects").glob("*.tfproj/project.db"))[-1]
    with closing(sqlite3.connect(sample.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        texts = [r[0] for r in db.execute("SELECT raw_text FROM corpus_documents ORDER BY doc_id")]
        terms = [{"source": source, "target": json.loads(target)} for source, target in db.execute(
            """SELECT e.source,e.target_json FROM dictionary_entries e JOIN dictionary_tables t USING (kind,table_id)
               WHERE e.kind='phrase_lexicon' AND (t.enabled=1 OR ?) AND e.enabled=1
               ORDER BY t.table_order,e.entry_order,e.entry_pk""", (int(all_tables),))]
    if not terms or not texts:
        raise ValueError("Empty teaching project")
    if add_terms:
        texts = [text + " " + " ".join(terms[(i * 23 + j * 71) % len(terms)]["source"] for j in range(add_terms))
                 for i, text in enumerate(texts)]
    return texts, {"sheets": {"phrase_lexicon": {"entries": terms}}}


def measure(texts, rules, kernel):
    re.purge()
    start = time.perf_counter()
    resources = TextResources(rules, {})
    if kernel:
        resources.phrase_index = kernel.PhraseIndex([t for t, _ in resources.phrases])
    output = [protect_phrases(text, rules, True, resources) for text in texts]
    duration = (time.perf_counter() - start) * 1000
    digest = hashlib.sha256(json.dumps(output, ensure_ascii=False).encode()).hexdigest()
    return {"ms": round(duration, 3), "compiled": len(resources._literals),
            "hits": sum(len(hits) for _, _, hits in output), "sha256": digest}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--all-tables", action="store_true", help="Include entries in normally disabled tables, in memory only")
    parser.add_argument("--add-terms", type=int, default=0, help="Append this many deterministic dictionary matches per document")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("repeat must be positive")
    kernel, problem = load_kernel()
    if kernel is None or not hasattr(kernel, "PhraseIndex"):
        raise RuntimeError(problem or "Rebuild extension")
    texts, rules = fixture(args.workspace, args.all_tables, args.add_terms)
    modes = [("reference", None), ("indexed", kernel)]
    runs = {name: [] for name, _ in modes}
    result = {"all_tables": args.all_tables, "added_terms_per_document": args.add_terms,
              "documents": len(texts), "phrases": len(rules["sheets"]["phrase_lexicon"]["entries"]), "runs": runs}
    for i in range(args.repeat):
        for name, backend in modes[::1 if i % 2 == 0 else -1]:
            stats = measure(texts, rules, backend)
            for field in ("hits", "sha256"):
                value = stats.pop(field)
                if result.setdefault(field, value) != value:
                    raise ValueError(f"Mismatched {field} between runs")
            runs[name].append(stats)
    result["median_ms"] = {k: statistics.median(row["ms"] for row in v) for k, v in runs.items()}
    result["speedup"] = round(result["median_ms"]["reference"] / result["median_ms"]["indexed"], 2)
    data = json.dumps(result, indent=2)
    if args.output:
        args.output.write_text(data + "\n", encoding="utf-8")
    print(data)


if __name__ == "__main__":
    main()
