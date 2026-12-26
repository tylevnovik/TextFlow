"""Fetch public benchmark inputs into a scratch directory. Never required by Studio."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
from pathlib import Path
from zipfile import ZipFile

import numpy as np
import onnx
import pyarrow.parquet as pq
from safetensors.numpy import load_file

HF = "https://huggingface.co/"
BGE = HF + "BAAI/bge-small-zh-v1.5/resolve/7999e1d3359715c523056ef9478215996d62a620/"
XEN = HF + "Xenova/bge-small-zh-v1.5/resolve/75c43b069aac4d136ba6bc1122f995fedcfd2781/onnx/"
MTEB = HF + "datasets/C-MTEB/"
ORT = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/"
NUGET = "https://api.nuget.org/v3-flatcontainer/"
ASSETS = {
    "bge/model.safetensors": (
        BGE + "model.safetensors",
        "354763b9b1357bc9c44f62c6be2276321081ed2567773608c0d0785b61d5a026",
    ),
    "bge/config.json": (
        BGE + "config.json",
        "3853a7979202c348751b753e36f579c41d8da7d36af617d3d907e1fc9b441f2a",
    ),
    "bge/tokenizer.json": (
        BGE + "tokenizer.json",
        "48cea5d44424912a6fd1ea647bf4fe50b55ab8b1e5879c3275f80e339e8fae26",
    ),
    "bge/model.onnx": (
        XEN + "model.onnx",
        "69a0b846f4f116b5e6aabf9546ea6754d02264f3211a13a1bd69b31b8040749a",
    ),
    "bge/model_int8.onnx": (
        XEN + "model_int8.onnx",
        "b9837c19ce154ff0726d398ee77abbc03a7faf0476c6f93016c84e531be7ebb5",
    ),
    "bge/model_quantized.onnx": (
        XEN + "model_quantized.onnx",
        "15b717c382bcb518ba457b93ea6850ede7f4f1cd8937454aa06972366cd19bcc",
    ),
    "atec.parquet": (
        MTEB
        + "ATEC/resolve/0f319b1142f28d00e055a6770f3f726ae9b7d865/data/test-00000-of-00001-4628426553e5fece.parquet",
        "cbea374a0b4f1ec5ce32824d703a4d2eadf0b30357ccd1f8152385c1d6b74c0a",
    ),
    "lcqmc.parquet": (
        MTEB
        + "LCQMC/resolve/17f9b096f80380fce5ed12a9be8be7784b337daf/data/test-00000-of-00001-cb3f2553acbb3663.parquet",
        "6c1edcf03915b8a31e0d2bf5269286724ce3ef05d1f9412a15f76837004cd133",
    ),
    "ort.zip": (
        ORT + "onnxruntime-win-x64-1.32.0.zip",
        "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
    ),
    "microsoft.ml.onnxruntime.directml.nupkg": (
        NUGET + "microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg",
        "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681",
    ),
    "microsoft.ai.directml.nupkg": (
        NUGET + "microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg",
        "4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9",
    ),
}


def fetch(root: Path, name: str):
    url, expected = ASSETS[name]
    target = root / name
    target.parent.mkdir(parents=True, exist_ok=True)
    if not target.is_file():
        partial = target.with_suffix(target.suffix + ".part")
        subprocess.run(
            [
                "curl.exe" if os.name == "nt" else "curl",
                "-fsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--retry",
                "2",
                "--max-time",
                "300",
                "-o",
                partial,
                url,
            ],
            check=True,
        )
        if hashlib.sha256(partial.read_bytes()).hexdigest() != expected:
            raise ValueError(f"Bad checksum for {name}")
        partial.replace(target)
    if hashlib.sha256(target.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Unexpected input {target}. Use a clean scratch directory.")


def check_weights(root):
    onnx_model = onnx.load(root / "bge/model.onnx", load_external_data=False)
    original = load_file(root / "bge/model.safetensors")
    unused = set(original)
    for t in onnx_model.graph.initializer:
        v = onnx.numpy_helper.to_array(t)
        found = [
            k for k in sorted(unused) if np.array_equal(v, original[k]) or np.array_equal(v.T, original[k])
        ]
        if not found:
            raise ValueError(f"Unmatched ONNX initializer {t.name}")
        unused.remove(t.name if t.name in found else found[0])
    if unused != {"pooler.dense.weight", "pooler.dense.bias", "embeddings.position_ids"}:
        raise ValueError(f"Unexpected weight mapping: {unused}")
    return len(onnx_model.graph.initializer)


def sample(root: Path, count: int):
    """Select records by a stable ordering of hashed row numbers, independent of labels."""
    selected = []
    for source in ("atec", "lcqmc"):
        table = pq.read_table(root / f"{source}.parquet")

        def key(i, source=source):
            return hashlib.sha256(f"textflow-v1/{source}/{i}".encode()).digest()

        indices = sorted(range(len(table)), key=key)[:count]
        for i, row in zip(indices, table.take(indices).to_pylist(), strict=True):
            selected.append(dict(dataset=source, index=i, **row))
    texts = [p[k] for p in selected for k in ("sentence1", "sentence2")]
    (root / "pairs.json").write_text(json.dumps(selected, ensure_ascii=False), encoding="utf8")
    (root / "texts.json").write_text(json.dumps(texts, ensure_ascii=False), encoding="utf8")
    (root / "short.json").write_text(
        json.dumps(texts[:32] + texts[len(texts) // 2 : len(texts) // 2 + 32], ensure_ascii=False),
        encoding="utf8",
    )
    return len(texts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--pairs", type=int, default=128)
    parser.add_argument("--dml", action="store_true")
    args = parser.parse_args()
    root = args.scratch
    for name in ASSETS:
        if name.endswith(".nupkg") and not args.dml:
            continue
        fetch(root, name)
    if os.name == "nt":
        libs = [("ort.zip", "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll", "cpu")]
        if args.dml:
            libs += [
                (
                    "microsoft.ml.onnxruntime.directml.nupkg",
                    "runtimes/win-x64/native/onnxruntime.dll",
                    "dml",
                ),
                ("microsoft.ai.directml.nupkg", "bin/x64-win/DirectML.dll", "dml"),
            ]
        for archive, member, group in libs:
            target = root / group / Path(member).name
            target.parent.mkdir(exist_ok=True)
            with ZipFile(root / archive) as package:
                target.write_bytes(package.read(member))
    print("Matched ONNX tensors:", check_weights(root))
    print("Sentences:", sample(root, args.pairs))


if __name__ == "__main__":
    main()
