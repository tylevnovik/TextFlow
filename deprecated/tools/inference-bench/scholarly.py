"""Make a local, unbundled CLI smoke corpus from public bibliographic metadata.

Preserve original dates, labels, identifiers and first available named institution.
Only the script and aggregated counts belong in git. Do not redistribute the
downloaded records or treat their model scores as a validated science metric.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import subprocess
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode

OPENALEX = "https://api.openalex.org/works?"
FIELDS = "id,title,doi,authorships,publication_year,primary_topic,abstract_inverted_index,language"
TERMS = {
    "battery": "lithium battery",
    "solar": "solar cell",
    "learning": "machine learning",
    "intelligence": "artificial intelligence",
    "china": "机器学习",
}
PATENTS = "https://huggingface.co/datasets/AiMasterful/uspto-patents-sample/resolve/94f1bf5ea9325855a6a07733d58acd7e7bc41c86/data.csv"
PATENT_SHA = "41d208c6ea3ed04c5325d68e7f3e2981f43abef7117935840afcdd289ae895b4"


def acquire(filename: Path, url: str, provenance: dict):
    if not filename.exists():
        subprocess.run(
            [
                "curl.exe" if os.name == "nt" else "curl",
                "--compressed",
                "-fsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-time",
                "30",
                url,
                "-o",
                filename,
            ],
            check=True,
        )
    digest = hashlib.sha256(filename.read_bytes()).hexdigest()
    provenance[filename.name] = {"url": url, "sha256": digest}
    return digest


def papers(root, seen, provenance):
    for key, title in TERMS.items():
        lang = "zh" if key == "china" else "en"
        params = {
            "filter": f"title.search:{title},from_publication_date:2017-01-01,to_publication_date:2024-12-31,language:{lang},type:article,has_abstract:true,is_oa:true",
            "per_page": "100",
            "select": FIELDS,
            "sort": "cited_by_count:desc",
        }
        file = root / f"{key}.json"
        acquire(file, OPENALEX + urlencode(params), provenance)
        by_year = Counter()
        for item in json.loads(file.read_bytes())["results"]:
            topic = item.get("primary_topic")
            authors = item.get("authorships") or []
            institution = next(
                (
                    org.get("display_name")
                    for a in authors
                    for org in a["institutions"]
                    if org.get("display_name")
                ),
                None,
            )
            if not institution or not topic or not topic.get("field") or not item["title"]:
                continue
            year = item["publication_year"]
            key_id = item["doi"] or item["id"]
            if key_id in seen or by_year[year] >= (20 if lang == "zh" else 8):
                continue
            inverted = item.get("abstract_inverted_index") or {}
            words = sorted((p, w) for w, positions in inverted.items() for p in positions)
            if not words or [p for p, _ in words] != list(range(len(words))):
                continue
            text = " ".join(w for _, w in words)
            if len(text) < 100:
                continue
            seen.add(key_id)
            by_year[year] += 1
            yield {
                "doc_id": item["id"].split("/")[-1],
                "raw_text": text,
                "title": item["title"],
                "source": "paper",
                "year": year,
                "institution": institution,
                "metadata": {
                    "discipline": topic["field"]["display_name"],
                    "language": item["language"],
                    "topic": topic["display_name"],
                    "openalex": item["id"],
                    "doi": item["doi"] or "",
                    "date_basis": "publication",
                    "record_type": "openalex_article",
                    "sample": key,
                },
            }


def patents(root, seen, provenance):
    file = root / "data.csv"
    if acquire(file, PATENTS, provenance) != PATENT_SHA:
        raise ValueError("Unexpected patent CSV checksum")
    counts = Counter()
    with file.open(encoding="utf-8-sig", newline="") as handle:
        for item in csv.DictReader(handle):
            ident = item["publicationNumber"]
            title = item["patentTitle"].strip()
            if ident in seen or not title or not item["assignee"] or not item["filingDate"]:
                continue
            codes = json.loads(item["cpcCodes"])
            if not codes:
                continue
            year = int(item["filingDate"][:4])
            if counts[year] >= 64:
                continue
            counts[year] += 1
            seen.add(ident)
            # No abstracts in this sample. Use just the supplied title.
            yield {
                "doc_id": ident,
                "raw_text": title,
                "title": title,
                "source": "patent",
                "year": year,
                "institution": item["assignee"],
                "metadata": {
                    "discipline": "CPC " + codes[0][:4],
                    "cpc": codes[0],
                    "record_type": "us_application_title",
                    "source_url": item["sourceUrl"],
                    "date_basis": "filing",
                    "filing_date": item["filingDate"],
                    "publication_date": item["publicationDate"],
                },
            }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    args = parser.parse_args()
    root = args.scratch.resolve()
    root.mkdir(exist_ok=True, parents=True)
    seen = set()
    provenance = {}
    ranked = list(papers(root, seen, provenance)) + list(patents(root, seen, provenance))
    docs = sorted(ranked, key=lambda r: (r["year"], r["source"], r["doc_id"]))
    if len(docs) != len({r["doc_id"] for r in docs}) or not all(
        r["metadata"]["discipline"] and r["institution"] and r["raw_text"] and r["year"] for r in docs
    ):
        raise ValueError("Incomplete or duplicate records")
    result = {"documents": docs}
    data = (json.dumps(result, ensure_ascii=False, indent=2) + "\n").encode()
    target = root / "query.json"
    if target.exists() and target.read_bytes() != data:
        raise FileExistsError("The output differs from this sample. Please use another scratch folder.")
    target.write_bytes(data)
    stats = {
        "n": len(docs),
        "by_source": Counter(r["source"] for r in docs),
        "by_year": Counter(r["year"] for r in docs),
        "openalex_languages": Counter(r["metadata"]["language"] for r in docs if r["source"] == "paper"),
        "institution_names": len({r["institution"] for r in docs}),
        "field_or_cpc_labels": len({r["metadata"]["discipline"] for r in docs}),
        "sha256": hashlib.sha256(data).hexdigest(),
    }
    print(stats)
    (root / "provenance.json").write_text(
        json.dumps({"statistics": stats, "inputs": provenance}, indent=2) + "\n", encoding="utf8"
    )


if __name__ == "__main__":
    main()
