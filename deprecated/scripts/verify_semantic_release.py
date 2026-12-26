"""Exercise an installed TextFlow Compute with real, already provisioned models.

Uses the standard library. All projects, imports, deletions and vector caches are
confined to a new temporary directory. The only retained file is the requested
metrics report. It contains no source texts, model paths or embedding values.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import itertools
import json
import math
import os
import subprocess
import tempfile
import time
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree as XML
from zipfile import ZipFile

BGE = "bge-small-zh-v1.5"
E5 = "multilingual-e5-small"
INT8 = BGE + "-int8"
PACK = "ort-directml-x64"
MODELS = {
    BGE,
    INT8,
    E5,
    "bge-m3",
    "chinese-ner",
    "chinese-sentiment-bert",
    "mmarco-reranker",
    "minilm-xnli",
}
OPERATIONS = {
    "semantic_" + name
    for name in (
        "embedding",
        "neighbors",
        "duplicates",
        "search",
        "rerank",
        "clusters",
        "projection",
        "topics",
        "keywords",
        "research",
        "sentiment",
        "ner",
        "zero_shot",
        "stance",
    )
}
RESEARCH = {
    "research_" + name
    for name in (
        "novelty",
        "transfer",
        "convergence",
        "disciplines",
        "institutions",
        "routes",
        "emerging",
        "gaps",
        "drift",
    )
}


def check(value, message):
    if not value:
        raise AssertionError(message)


def digest(path: Path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def encode(data):
    return json.dumps(
        data, ensure_ascii=False, separators=(",", ":"), sort_keys=True, allow_nan=False
    ).encode()


class Release:
    def __init__(self, args, folder):
        self.args = args
        self.home = folder
        self.catalog = {}
        self.runs = {}
        self.used = set()

    def call(self, *flags, payload=b"", fail=False, store=None, cache_mib=None):
        env = {
            k: v
            for k, v in os.environ.items()
            if k.upper()
            in (
                "SYSTEMROOT",
                "WINDIR",
                "COMSPEC",
                "PROCESSOR_ARCHITECTURE",
                "NUMBER_OF_PROCESSORS",
                "LANG",
                "LC_ALL",
            )
        }
        if os.name == "nt":
            system = Path(os.environ["SystemRoot"])
            env["PATH"] = os.pathsep.join([str(system / "System32"), str(system)])
        else:
            env["PATH"] = "/usr/bin:/bin"
        for key in (
            "TEMP",
            "TMP",
            "TMPDIR",
            "LOCALAPPDATA",
            "APPDATA",
            "HOME",
            "USERPROFILE",
            "TEXTFLOW_WORKSPACE_ROOT",
        ):
            env[key] = str(self.home)
        env["TEXTFLOW_MODEL_DIR"] = str(store or self.args.model_dir)
        if cache_mib is not None:
            env["TEXTFLOW_VECTOR_CACHE_MIB"] = str(cache_mib)
        proc = subprocess.run(
            [self.args.exe, *flags],
            check=False,
            cwd=self.home,
            env=env,
            input=payload,
            capture_output=True,
            timeout=600,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        if fail:
            check(proc.returncode > 0 and proc.stderr, f"{flags[0]} should return a diagnostic")
        elif proc.returncode:
            raise RuntimeError(
                f"{flags[0]} exited with {proc.returncode}\n{proc.stderr.decode('utf8', 'replace')[-1400:]}"
            )
        return proc.stdout

    def models(self):
        inventory = json.loads(self.call("--models"))
        check(
            Path(inventory["directory"]).samefile(self.args.model_dir), "model directory override ignored"
        )
        self.catalog = {item["id"]: item for item in inventory["models"]}
        checked = {}
        for model in sorted(MODELS | ({PACK} if self.args.accelerated else set())):
            info = self.catalog[model]
            check(info["state"] == "ready", f"install and verify {model} before running this check")
            verified = json.loads(self.call("--model-verify", model))
            check(
                verified["status"]["state"] == "ready" and verified["status"]["bytes"] == info["bytes"],
                model,
            )
            check(verified["model_sha256"] == info["model_sha256"], model)
            checked[model] = {key: info[key] for key in ("bytes", "precision", "revision", "model_sha256")}
        check(checked["minilm-xnli"]["precision"] == "fp32", "need the FP32 NLI model")
        self.call("--model-verify", "not-a-textflow-model", fail=True)
        # Explicitly check the disposable store is in use before testing removal.
        store = self.home / "offline"
        store.mkdir()
        listing = json.loads(self.call("--models", store=store))
        check(Path(listing["directory"]).samefile(store), "offline isolation failed")
        key = "chinese-ner"
        source = self.args.model_dir / key
        self.call("--model-verify", key, store=store, fail=True)
        # Running a real plan in an empty store should fail without provisioning anything.
        self.call("--input", self.args.corpus, "--embed", BGE, store=store, fail=True)
        check(not (store / BGE).exists(), "opening a request installed a model")
        self.call("--model-import", key, source, store=store)
        test = json.loads(self.call("--model-verify", key, store=store))
        check(
            Path(test["status"]["path"]).samefile(store / key) and not (store / key).samefile(source),
            "unsafe path",
        )
        self.call("--model-remove", key, store=store)
        self.call("--model-verify", key, store=store, fail=True)
        self.call("--model-verify", key)
        return checked

    def run(self, name, docs, plan=None, *, flags=(), cache=None, export=False, stdio=False):
        print(f"Checking {name} ({len(docs)} documents)", flush=True)
        query = {"documents": docs}
        if plan:
            query["options"] = {"semantic": plan}
        request = self.home / (name + ".json")
        request.write_bytes(encode(query))
        command = ["--threads", str(self.args.threads)]
        if cache:
            command.extend(["--vector-cache", self.home / cache])
        started = time.perf_counter()
        if stdio:
            frames = [
                {
                    "id": 0,
                    "query": {
                        "options": {"semantic": {"embedding": {"model": "unknown"}}},
                        "documents": docs,
                    },
                },
                {
                    "id": "stale",
                    "query": {
                        "options": {
                            "semantic": {"embedding": {"model": BGE}, "model_versions": {BGE: "0" * 64}}
                        },
                        "documents": docs,
                    },
                },
                {"id": 1, "query": query},
            ]
            out = self.call(
                "--stdio", *command, payload=b"".join(encode(frame) + b"\n" for frame in frames)
            )
            first, stale, second = map(json.loads, out.splitlines())
            check(first.get("error") and first["id"] == 0 and second["id"] == 1, "stdio error recovery")
            check(stale.get("error") and stale["id"] == "stale", "model fingerprint mismatch accepted")
            result = second["result"]
        else:
            command.extend(["--input", request, *flags])
            if export:
                summary = json.loads(self.call(*command, "--export", self.home / name, "--reports"))
                check(summary["document_count"] == len(docs), "--export count")
                path = self.home / name / "report.json"
            else:
                path = self.home / (name + ".out.json")
                self.call(*command, "--output", path)
            result = json.loads(path.read_bytes())
        elapsed = time.perf_counter() - started
        check(result["document_count"] == len(docs), "document count")
        if export:
            check(OPERATIONS <= result["operations"].keys(), "incomplete semantic audit")
        details = result["operations"]["semantic_embedding"]["details"]
        opts = result["options"]["semantic"]
        check(details["backend"] == opts["backend"] == (plan or {}).get("backend", "rten"), "backend")
        check(1 <= details["threads"] <= self.args.threads, "semantic thread budget")
        check(result["parallelism"] == details["threads"], "report does not reflect model thread budget")
        if cache:
            check(0 < details["vector_cache_limit_bytes"] <= 1024**3, "missing vector cache budget")
        models = opts["model_versions"]
        for model, fingerprint in models.items():
            check(fingerprint == self.catalog[model]["model_sha256"], "bound model changed")
        totals = Counter()
        engines = set()
        for batch in details["batches"]:
            check(batch["model_sha256"] == models[batch["model"]], "worker uses unexpected weights")
            check(
                batch["inputs"] == batch["cache_hits"] + batch["inferred"] + batch["repeated"] + batch["truncated"],
                "batch accounting",
            )
            if batch["inferred"]:
                check(batch["engine"].split("/")[0] == opts["backend"], "wrong inference engine")
                self.used.add(batch["model"])
                engines.add(batch["engine"])
            totals.update(
                {key: batch[key] for key in ("inputs", "inferred", "repeated", "cache_hits", "truncated")}
            )
        tables = {
            key: rows
            for key, rows in result["tables"].items()
            if key.startswith(("research_", "semantic_"))
        }
        self.runs[name] = {
            "documents": len(docs),
            "threads": details["threads"],
            "engine_version": result["version"],
            "wall_seconds": round(elapsed, 3),
            "compute_ms": round(result["duration_ms"], 2),
            "backend": opts["backend"],
            "engines": sorted(engines),
            "models": sorted(models),
            "batches": dict(totals),
            "rows": {k: len(v) for k, v in tables.items()},
            "tables_sha256": hashlib.sha256(encode(tables)).hexdigest(),
        }
        if export:
            self.runs[name]["exports"] = validate_exports(self.home / name, tables)
        model = opts["embedding"]["model"]
        dim = self.catalog[model]["dimensions"]
        ids = {doc["doc_id"] for doc in docs}
        rows = tables["semantic_embedding"]
        check({row["doc_id"] for row in rows} == ids, "unmatched embeddings")
        for row in rows:
            vector = json.loads(row["vector"])
            check(row["model"] == model and len(vector) == row["dimensions"] == dim, "embedding dimensions")
            check(abs(math.hypot(*vector) - 1) < 1e-5, "non-unit vector")
        return tables, details


def validate_exports(folder, tables):
    counts = 0
    for name, rows in tables.items():
        if not rows:
            continue
        with (folder / (name + ".csv")).open(encoding="utf-8-sig", newline="") as handle:
            records = list(csv.DictReader(handle))
        check(len(records) == len(rows), name + " CSV count")
        for record, row in zip(records, rows, strict=True):
            for key in ("doc_id", "unit_id", "source_doc_id", "target_doc_id", "vector"):
                if key in row:
                    check(record[key] == str(row[key]), name + " CSV/JSON mismatch in " + key)
        counts += 1
    with ZipFile(folder / "tables.xlsx") as book:
        check(book.testzip() is None, "xlsx invalid")
        sheets = XML.fromstring(book.read("xl/workbook.xml")).findall(".//{*}sheet")
        check(len(sheets) >= counts, "missing spreadsheets")
        relationships = XML.fromstring(book.read("xl/_rels/workbook.xml.rels"))
        paths = {ref.get("Id"): ref.get("Target") for ref in relationships}
        row_counts = {}
        for sheet in sheets:
            rel = sheet.attrib["{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"]
            target = paths[rel]
            file = target.lstrip("/") if target.startswith("/") else "xl/" + target
            sheet_xml = XML.fromstring(book.read(file))
            row_counts[sheet.attrib["name"]] = len(sheet_xml.findall(".//{*}sheetData/{*}row")) - 1
        for field, name in (
            ("embedding", "文本向量"),
            ("ner", "命名实体识别"),
            ("projection", "语义地图"),
            ("rerank", "相关性重排"),
        ):
            check(row_counts[name] == len(tables["semantic_" + field]), name + " XLSX/JSON count")
    html = (folder / "report.html").read_text(encoding="utf8").lower()
    check("<html" in html and "语义地图" in html and "命名实体识别" in html, "semantic HTML report absent")
    for label in (BGE, "bm25", "hnsw", "因果", "近邻"):
        check(label in html, f"HTML missing recorded method or caveat: {label}")
    graphics = list(folder.glob("*.png"))
    check(graphics, "missing PNG charts")
    for path in graphics:
        data = path.read_bytes()
        check(data.startswith(b"\x89PNG\r\n\x1a\n") and data.endswith(b"IEND\xaeB\x60\x82"), "invalid PNG")
    return {"semantic_csv": counts, "sheets": len(sheets), "png": len(graphics), "html": True, "json": True}


def research_suite(app, docs):
    plan = {
        "embedding": {"model": E5, "window_chars": 448},
        "analysis": {
            "neighbors": True,
            "duplicates": True,
            "clusters": True,
            "projection": "pca",
            "topics": True,
            "search": True,
            "hybrid": True,
            "index": "exact",
            "top_k": 10,
        },
        "query": "lithium battery materials",
        "research": {},
    }
    original, details = app.run("e5", docs, plan, cache="multilingual")
    check(RESEARCH <= original.keys(), "research tables")
    check(
        all(
            original["research_" + key]
            for key in ("drift", "novelty", "transfer", "disciplines", "institutions", "routes")
        ),
        "missing research rows",
    )
    counts = Counter(doc["source"] for doc in docs)
    metrics = details["research"]
    check(
        metrics["papers"] == counts["paper"] and metrics["patents"] == counts["patent"],
        "paper/patent mapping",
    )
    check(details["analysis"]["projection"]["method"] == "pca", "PCA")
    check(details["analysis"]["neighbors"]["method"] == "exact", "exact neighbors")
    for row in original["research_novelty"]:
        if row["matched_year"] is not None:
            check(row["matched_year"] < row["year"], "future novelty match")
    for row in original["research_drift"]:
        check(row["source_year"] < row["target_year"] and math.isfinite(row["drift"]), "drift direction")
    warm, _ = app.run("e5_warm", docs, plan, cache="multilingual")
    check(warm == original, "cached E5 analysis changed")
    check(
        app.runs["e5"]["batches"]["inferred"] == app.runs["e5_warm"]["batches"]["cache_hits"] > 0,
        "E5 warm cache",
    )
    check(app.runs["e5_warm"]["batches"]["inferred"] == 0, "E5 recomputation")
    # Deliberately perturb one letter without changing the length sort or the corpus on disk.
    edited = list(docs)
    original_text = docs[0]["raw_text"]
    index = next(i for i, ch in enumerate(original_text) if ch.isascii() and ch.isalpha())
    new_text = (
        original_text[:index]
        + ("x" if original_text[index].lower() != "x" else "q")
        + original_text[index + 1 :]
    )
    edited[0] = dict(docs[0], raw_text=new_text)
    updated, _ = app.run("e5_one_edit", edited, plan, cache="multilingual")
    check(
        updated["semantic_embedding"][0]["vector"] != original["semantic_embedding"][0]["vector"],
        "stale E5 row",
    )
    audit = app.runs["e5_one_edit"]["batches"]
    check(audit["cache_hits"] > 0 and 0 < audit["inferred"] <= 16, "unexpected E5 batch invalidation")


def cache_suite(app, docs):
    # Use short titles from actual records so each title is exactly one window.
    titles = [dict(doc, raw_text=doc["title"]) for doc in docs[:32]]
    changed = list(titles)
    changed[0] = dict(changed[0], raw_text=docs[0]["raw_text"][:220])
    flags = ("--embed", BGE, "--search", "battery materials")
    before, _ = app.run("fp32", titles, flags=flags, cache="zh")
    warm, _ = app.run("fp32_warm", titles, flags=flags, cache="zh")
    after, _ = app.run("fp32_one_edit", changed, flags=flags, cache="zh")
    check(before == warm and before["semantic_search"], "FP32 repeat or search")
    count = app.runs["fp32"]["batches"]["inferred"]
    check(count == app.runs["fp32_warm"]["batches"]["cache_hits"] > 0, "FP32 warm cache")
    edit = app.runs["fp32_one_edit"]["batches"]
    check(edit["inferred"] == 1 and edit["cache_hits"] == count - 1, "one changed FP32 title")
    prev = before["semantic_embedding"]
    next_rows = after["semantic_embedding"]
    check(
        prev[0]["vector"] != next_rows[0]["vector"] and prev[1:] == next_rows[1:], "stale or unstable cache"
    )
    flags = ("--embed", INT8)
    app.run("int8", titles, flags=flags, cache="zh")
    edited, _ = app.run("int8_one_edit", changed, flags=flags, cache="zh")
    uncached, _ = app.run("int8_fresh", changed, flags=flags)
    check(edited == uncached, "INT8 batch cache after one edit differs from clean recomputation")
    check(app.runs["int8"]["batches"]["cache_hits"] == 0, "cross-model reuse")
    check(app.runs["int8_one_edit"]["batches"]["inferred"] > 0, "stale INT8 results")


def disk_and_example_suite(app):
    """Exercise a full, then disabled, SQLite cache and the exact packaged example."""
    payload = encode({
        "documents": [
            {"doc_id": str(i), "raw_text": f"研究编号 {i} 城市交通"}
            for i in range(640)
        ],
        "options": {"semantic": {"embedding": {"model": INT8, "export_vectors": True}}},
    })
    limited = app.home / "tiny-cache"
    database = limited / "textflow-vectors-v1.sqlite"
    flags = ("--threads", str(app.args.threads), "--vector-cache", limited)
    results = []
    for limit in (1, 1, 0):
        report = json.loads(app.call(*flags, payload=payload, cache_mib=limit))
        detail = report["operations"]["semantic_embedding"]["details"]
        check(detail.get("cache_warning"), "missing storage warning")
        check(database.stat().st_size <= 1024**2, "vector cache grew beyond its limit")
        results.append((report["tables"]["semantic_embedding"], detail["batches"][0]["cache_hits"]))
    first, warm, disabled = results
    check(first[0] == warm[0] == disabled[0], "cache limits changed embedding results")
    check(first[1] == disabled[1] == 0 and 0 < warm[1] < 640, "partial cache reuse")
    app.runs["bounded_cache"] = {
        "documents": len(first[0]), "database_bytes": database.stat().st_size,
        "partial_hits": warm[1], "identical_to_disabled": True,
    }
    path = app.args.exe.with_name("example-semantic.json")
    if not path.exists():
        path = Path(__file__).resolve().parents[1] / "fixtures" / "semantic-query.json"
    sample = json.loads(app.call("--input", path, "--threads", str(app.args.threads)))
    tables = sample["tables"]
    check(sample["document_count"] == 12, "example count")
    ids = [row["doc_id"] for row in tables["semantic_search"][:2]]
    check(set(ids) == {"A1", "A2"}, "example retrieval top two")
    pairs = tables["semantic_duplicates"]
    check(len(pairs) == 1 and {pairs[0]["source_doc_id"], pairs[0]["target_doc_id"]} == {"C3","C4"},
          "example duplicate pair")
    check(all(tables[name] for name in RESEARCH), "missing research output in example")
    app.runs["example"] = {
        "documents": 12, "example_sha256": digest(path), "first_results": ids, "duplicate_pairs": 1,
        "research_tables": len(RESEARCH),
    }


def chinese_suite(app, docs):
    zh = [x for x in docs if any("\u4e00" <= ch <= "\u9fff" for ch in x["raw_text"])]
    check(len(zh) >= 5, "need Chinese texts from scholarly.py")
    plan = {
        "embedding": {"model": BGE},
        "analysis": {
            "search": True,
            "hybrid": True,
            "neighbors": True,
            "duplicates": True,
            "clusters": True,
            "projection": "umap",
            "topics": True,
            "keywords": True,
            "top_k": 5,
            "keyword_k": 3,
            "candidate_limit": 6,
            "index": "hnsw",
            "min_similarity": 0.0,
        },
        "query": "机器学习",
        "rerank": True,
        "research": {},
        "sentiment": True,
        "ner": True,
        "labels": ["能源", "人工智能"],
        "stance": "人工智能可以提高效率",
    }
    tables, details = app.run("zh_all", zh, plan, export=True)
    check((OPERATIONS - {"semantic_research"}) <= tables.keys(), "missing semantic tables")
    for name in ("embedding", "sentiment", "stance", "zero_shot", "projection", "clusters", "topics"):
        check(len(tables["semantic_" + name]) == len(zh), "incomplete " + name)
    check(tables["semantic_ner"] and tables["semantic_keywords"], "empty Chinese extraction")
    raw = {d["doc_id"]: d["raw_text"].encode() for d in zh}
    for row in tables["semantic_ner"]:
        value = raw[row["doc_id"]][row["start_byte"] : row["end_byte"]].decode()
        check(value == row["entity"] and 0 <= row["score"] <= 1, "invalid entity offsets or score")
    for row in tables["semantic_sentiment"]:
        check(abs(row["positive_score"] + row["negative_score"] - 1) < 1e-5, "sentiment distribution")
    for row in tables["semantic_stance"]:
        check(
            abs(row["entailment"] + row["neutral"] + row["contradiction"] - 1) < 1e-5, "stance distribution"
        )
    for row in tables["semantic_zero_shot"]:
        pairs = dict(json.loads(row["label_scores"]))
        check(set(pairs) == set(plan["labels"]) and max(pairs, key=pairs.get) == row["label"], "NLI labels")
    ranked = tables["semantic_rerank"]
    check(
        len(ranked) == 5
        and {x["doc_id"] for x in ranked} == {x["doc_id"] for x in tables["semantic_search"]},
        "rerank candidates",
    )
    check(
        all(a["rerank_logit"] >= b["rerank_logit"] for a, b in itertools.pairwise(ranked)),
        "rerank ordering",
    )
    methods = details["analysis"]
    check(
        methods["neighbors"]["method"] == "hnsw" and methods["projection"]["method"] == "umap", "HNSW/UMAP"
    )
    check(methods["search"]["method"] == "bm25_rrf", "hybrid retrieval")
    pairs = zh[:2]
    app.run("m3_sentences", pairs, {"embedding": {"model": "bge-m3", "unit": "sentence"}}, stdio=True)
    app.run(
        "paragraphs", pairs, {"embedding": {"model": INT8, "unit": "paragraph", "source": "title_body"}}
    )
    app.run("terms", pairs, {"embedding": {"model": BGE, "source": "terms"}})
    if app.args.accelerated:
        baseline = [json.loads(row["vector"]) for row in tables["semantic_embedding"]][:2]
        for backend in ("ort", "directml"):
            test, _ = app.run(
                backend, pairs, {"embedding": {"model": BGE}, "backend": backend}, cache="accelerated"
            )
            check(app.runs[backend]["batches"]["cache_hits"] == 0, "cross-backend cache reuse")
            vectors = [json.loads(row["vector"]) for row in test["semantic_embedding"]]
            cosines = [
                sum(a * b for a, b in zip(v, w, strict=True))
                for v, w in zip(vectors, baseline, strict=True)
            ]
            check(min(cosines) > 0.9999, backend + " CPU/GPU disagreement")
            app.runs[backend]["min_cosine_rten"] = round(min(cosines), 7)


def fixture_suite(app):
    """Hand-written contract checks, separate from every real-corpus metric."""
    texts = {
        "positive": "服务热情，房间宽敞明亮，干净舒适，非常满意！",
        "negative": "房间非常脏，服务太差，糟糕的体验，下次不会再来了。",
        "agree": "一只猫坐在沙发上。",
        "disagree": "没有任何一只猫在沙发上。",
        "unknown": "天气晴朗。",
        "sports": "本场足球比赛中，中国队以三比零战胜对手，夺得冠军。",
        "cooking": "将西红柿切块，与打好的鸡蛋一起下锅翻炒，最后撒上葱花。",
        "unicode": "背景数据记录。" * 56 + "🚆 李明从北京出发，到达上海。",
        "duo": "上海的 Apple 公司和微软公司达成协议。",
        "short_negation": "沙发上没有猫。",
    }
    plan = {
        "embedding": {"model": BGE},
        "ner": True,
        "sentiment": True,
        "stance": texts["agree"],
        "labels": ["足球比赛", "美食烹饪"],
    }
    docs = [{"doc_id": key, "raw_text": text} for key, text in texts.items()]
    tables, _ = app.run("synthetic_contracts", docs, plan)
    for field, expected in [
        ("sentiment", {"positive": "正向", "negative": "负向"}),
        ("stance", {"agree": "支持", "disagree": "反对", "unknown": "未表明"}),
        ("label", {"sports": "足球比赛", "cooking": "美食烹饪"}),
    ]:
        key = "semantic_zero_shot" if field == "label" else "semantic_" + field
        for row in tables[key]:
            if row["doc_id"] in expected:
                check(row[field] == expected[row["doc_id"]], field + " class order")
        check({r["doc_id"] for r in tables[key]} == texts.keys(), "missing predictions")
    for doc_id, entity, label in [
        ("unicode", "李明", "PER"),
        ("unicode", "上海", "LOC"),
        ("duo", "Apple 公司", "ORG"),
    ]:
        raw = texts[doc_id].encode()
        start = raw.index(entity.encode())
        check(
            any(
                r["doc_id"] == doc_id
                and r["entity"] == entity
                and r["entity_type"] == label
                and r["start_byte"] == start
                and r["end_byte"] == start + len(entity.encode())
                for r in tables["semantic_ner"]
            ),
            "NER UTF-8 offsets or class",
        )
    # Keep the counterexample observable without freezing a wrong model answer in a test.
    negation = next(row for row in tables["semantic_stance"] if row["doc_id"] == "short_negation")
    app.runs["synthetic_contracts"]["short_negation_correct"] = negation["stance"] == "反对"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("exe", "model-dir", "corpus", "scratch", "report"):
        parser.add_argument("--" + key, type=lambda x: Path(x).resolve(), required=True)
    parser.add_argument("--threads", type=int, default=6)
    parser.add_argument(
        "--accelerated", action="store_true", help="also verify the installed ORT / DirectML pack"
    )
    args = parser.parse_args()
    check(not args.report.exists(), "choose a new report path")
    check(args.model_dir.is_dir(), "pass a provisioned model directory")
    docs = json.loads(args.corpus.read_bytes())["documents"]
    check(len(docs) >= 32 and len(docs) == len({d["doc_id"] for d in docs}), "use scholarly.py query.json")
    args.scratch.mkdir(parents=True, exist_ok=True)
    worker = args.exe.with_name("textflow-infer" + args.exe.suffix)
    with tempfile.TemporaryDirectory(prefix="semantic-", dir=args.scratch) as tmp:
        app = Release(args, Path(tmp))
        metrics = {
            "schema": 1,
            "threads": args.threads,
            "compute_sha256": digest(args.exe),
            "infer_sha256": digest(worker),
            "corpus": {
                "rows": len(docs),
                "sha256": digest(args.corpus),
                "sources": Counter(d["source"] for d in docs),
            },
            "models": app.models(),
            "offline_import_verify_remove": True,
        }
        cache_suite(app, docs)
        chinese_suite(app, docs)
        fixture_suite(app)
        research_suite(app, docs)
        disk_and_example_suite(app)
        check(app.used == MODELS, f"unexpected model coverage {app.used ^ MODELS}")
        check(
            metrics["compute_sha256"] == digest(args.exe) and metrics["infer_sha256"] == digest(worker),
            "build changed during test",
        )
        metrics["runs"] = app.runs
    args.report.parent.mkdir(parents=True, exist_ok=True)
    with args.report.open("x", encoding="utf8", newline="\n") as handle:
        json.dump(metrics, handle, ensure_ascii=False, sort_keys=True, indent=2, allow_nan=False)
        handle.write("\n")
    print(
        f"Passed {len(metrics['runs'])} scenarios across {len(MODELS)} models. Metrics saved to {args.report}"
    )


if __name__ == "__main__":
    main()
