"""Build TextFlow's fixed Kokoro 1.1-zh CPU weights. Maintainer tool only.

Use numpy 2.6 and onnx 1.24 on the extracted sherpa-onnx tts-models archive.
No graph or source code is executed. Only reviewed initializers are accepted.
"""
import hashlib
import struct
import sys
from pathlib import Path

import numpy as np
import onnx

SOURCE = {
    "lexicon-us-en.txt": "7daaab53a181be9885b853a8582bf1838186317e5dadacbcef9c426d6fa0da14",
    "model.onnx": "99db0bc8fd0c5033d249fe922db16768b71b4a6b26cfd93d206fbf66c76efb5f",
    "voices.bin": "e64a5a581d8c2a350d848f51c3121657cd83aa07ed6109172177345874a7244c",
    "lexicon-zh.txt": "b8a5355d282c26b2e6b739c79dcf9a899f92abd7af3361f4039684b384da9486",
    "tokens.txt": "931ab2df2400cd65d580a22402024c2347ced8ae9ea300e545144b1aacc48e14",
}


def american_english(files):
    # Sorted keys plus byte-sized phone ids. Rust searches the blob in place,
    # avoiding 178k heap allocations on every cold start.
    symbols = dict(line.rsplit(" ", 1) for line in files["tokens.txt"].decode().splitlines())
    entries = {}
    for line in files["lexicon-us-en.txt"].decode().splitlines():
        word, *phones = line.split()
        entries[word.encode()] = bytes(int(symbols[p]) for p in phones)
    offsets = [0]
    blob = bytearray()
    for key, value in sorted(entries.items()):
        blob.extend(key + b"\0" + value)
        offsets.append(len(blob))
    return b"TFE1" + struct.pack("<I", len(entries)) + np.array(offsets, "<u4").tobytes() + blob


def pack(src, out):
    files = {name: (src / name).read_bytes() for name in SOURCE}
    for name, data in files.items():
        if hashlib.sha256(data).hexdigest() != SOURCE[name]:
            raise ValueError("unexpected source " + name)
    graph = onnx.load_model_from_string(files.pop("model.onnx")).graph
    values = {x.name: onnx.numpy_helper.to_array(x) for x in graph.initializer}
    tensors = {}

    def put(key, x, matrix=False):
        if key in tensors:
            raise ValueError("duplicate " + key)
        tensors[key] = (x if matrix else x.reshape(1, -1), matrix)

    for node in graph.node:
        op = node.op_type
        key = node.name[1:].rsplit("/", 1)[0]
        if op == "LSTM":
            w, r, b = [values.pop(i) for i in node.input[1:4]]
            for j in range(2):
                put(key + str(j) + ".w", w[j], True)
                put(key + str(j) + ".r", r[j], True)
                put(key + str(j) + ".b", b[j].reshape(2, -1).sum(axis=0))
        if op not in ("Conv", "ConvTranspose", "MatMul", "Gemm"):
            continue
        if node.input[1] not in values or ".stft." in node.input[1]:
            continue
        w = values.pop(node.input[1])
        if op == "MatMul":
            w = w.T
        if op == "Conv":
            w = w.transpose(0, 2, 1).reshape(w.shape[0], -1)
        if op == "ConvTranspose":
            if "/ups." in key:
                # Each upsample phase is two adjacent input vectors.
                w = w.transpose(1, 2, 0).reshape(w.shape[1], -1)
            else:
                w = w[:, 0, :]
        put(key + ".w", w, True)
        if len(node.input) == 3:
            put(key + ".b", values.pop(node.input[2]))
    for name, x in values.items():
        if not name.startswith("kmodel."):
            raise ValueError(name)
        put(name[7:], x)
    out.mkdir(parents=True, exist_ok=True)
    with (out / "kokoro.tfk").open("wb") as f:
        f.write(b"TFK1")
        for key, (x, matrix) in sorted(tensors.items()):
            rows, cols = x.shape
            quant = matrix and x.size >= 2048
            tag = key.encode("ascii")
            f.write(struct.pack("<HBII", len(tag), int(quant), rows, cols))
            f.write(tag)
            if quant:
                scale = np.maximum(np.abs(x).max(axis=1, keepdims=True) / 127, 1e-10)
                f.write(scale.astype("<f4").tobytes())
                x = np.rint(x / scale).clip(-127, 127).astype("i1")
            else:
                x = x.astype("<f4")
            f.write(x.tobytes())
    voices = np.frombuffer(files["voices.bin"], "<f4").reshape(103, 510, 256)
    (out / "voices.bin").write_bytes(voices[[20, 60, 0, 1]].tobytes())
    for name in ["tokens.txt", "lexicon-zh.txt"]:
        (out / name).write_bytes(files[name])
    (out / "lexicon-us-en.tfe").write_bytes(american_english(files))
    for name in ["kokoro.tfk", "voices.bin", "tokens.txt", "lexicon-zh.txt", "lexicon-us-en.tfe"]:
        data = (out / name).read_bytes()
        print(name, len(data), hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    pack(*map(Path, sys.argv[1:]))
