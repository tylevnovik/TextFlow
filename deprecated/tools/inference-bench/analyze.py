"""Analyze the Rust vectors without storing source sentences in the report."""

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np


def auc(scores, labels):
    """Probability of a higher score for a random positive than a random negative."""
    positive, negative = scores[labels == 1], np.sort(scores[labels == 0])
    if not len(positive) or not len(negative):
        raise ValueError("Need positive and negative pairs")
    left = np.searchsorted(negative, positive, side="left")
    right = np.searchsorted(negative, positive, side="right")
    return float((left + right).mean() / (2 * len(negative)))


def normalized(path):
    values = np.fromfile(path, dtype="<f4").reshape((-1, 512)).astype(np.float64)
    norms = np.linalg.norm(values, axis=1)
    if not np.isfinite(norms).all() or np.max(np.abs(norms - 1)) > 0.00001:
        raise ValueError(f"Invalid normalized embedding in {path.name}")
    return values / norms[:, None]


def analyze(scratch, folder):
    pairs = json.loads((scratch / "pairs.json").read_text("utf8"))
    labels = np.array([row["score"] for row in pairs])
    source = np.array([row["dataset"] for row in pairs])
    ref = normalized(folder / "candle-1-16.f32")
    rows = []
    for path in sorted(folder.glob("*.json")):
        record = json.loads(path.read_text("utf8"))
        if "error" in record:
            rows.append(record)
            continue
        values = normalized(path.with_suffix(".f32"))
        base = (
            ref
            if record["batch"] > 1
            else np.concatenate([ref[:32], ref[len(ref) // 2 : len(ref) // 2 + 32]])
        )
        cosine = (base * values).sum(axis=1)
        record["mean_cosine_to_candle"] = float(cosine.mean())
        record["min_cosine_to_candle"] = float(cosine.min())
        record["max_absolute_error"] = float(np.abs(base - values).max())
        if record["batch"] > 1:
            scores = np.sum(values[::2] * values[1::2], axis=1)
            # O(n) paired scores. No quadratic materialization of the full corpus.
            record["pair_auc"] = {
                k: auc(scores[source == k], labels[source == k]) for k in sorted(set(source))
            }
            record["pair_auc"]["pooled"] = auc(scores, labels)
            right = values[1::2].T
            rank = np.zeros(len(labels), np.int64)
            # Each pair's right sentence is a *known* candidate only when score=1.
            for start in range(0, len(labels), 128):
                block = values[::2][start : start + 128] @ right
                block_ranks = (-block).argsort(kind="stable", axis=1).argsort(axis=1)
                idx = np.arange(len(block))
                rank[start : start + len(block)] = block_ranks[idx, idx + start] + 1
            record["known_positive_rank1"] = float(np.mean(rank[labels == 1] == 1))
            record["known_positive_mrr"] = float((1 / rank[labels == 1]).mean())
        rows.append(record)
    return {
        "pairs": {
            k: {"n": int((source == k).sum()), "positives": int(labels[source == k].sum())}
            for k in sorted(set(source))
        },
        "texts_sha256": hashlib.sha256((scratch / "texts.json").read_bytes()).hexdigest(),
        "runs": rows,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("scratch", type=Path)
    parser.add_argument("results", type=Path)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    output = analyze(args.scratch, args.results)
    args.report.write_text(json.dumps(output, indent=2, allow_nan=False) + "\n", encoding="utf8")
    print(output["pairs"])
    for row in output["runs"]:
        print(
            row["backend"],
            row["threads"],
            row["batch"],
            *(
                round(row.get(k, 0), 4)
                for k in (
                    "texts_per_second",
                    "peak_rss_mib",
                    "mean_cosine_to_candle",
                    "known_positive_rank1",
                )
            ),
            {k: round(v, 4) for k, v in row.get("pair_auc", {}).items()},
        )
