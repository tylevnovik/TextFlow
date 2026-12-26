"""Drive isolated Rust subprocesses. Quality metrics are computed outside timed forwards."""

import argparse
import json
import os
import subprocess
import time
from pathlib import Path

import psutil


def run_one(root, exe, name, threads, batch, passes, path):
    env = dict(os.environ)
    for var in ("RAYON_NUM_THREADS", "RTEN_NUM_THREADS"):
        env[var] = str(threads)
    env.update(OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", TOKENIZERS_PARALLELISM="false")
    if os.name == "nt":
        folder = root / ("dml" if name == "dml" else "cpu")
        env["ORT_DYLIB_PATH"] = str(folder / "onnxruntime.dll")
        env["PATH"] = str(folder) + os.pathsep + env["PATH"]
    dest = path / f"{name}-{threads}-{batch}.f32"
    texts = root / ("short.json" if batch == 1 else "texts.json")
    command = [exe, root / "bge", texts, name, str(threads), str(batch), str(passes), dest]
    start = time.perf_counter()
    with (
        (path / (dest.stem + ".log")).open("wb") as log,
        subprocess.Popen(
            command,
            env=env,
            cwd=root,
            stdout=subprocess.PIPE,
            stderr=log,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        ) as proc,
    ):
        handle = psutil.Process(proc.pid)
        peak = 0
        while proc.poll() is None:
            if time.perf_counter() - start > 240:
                proc.kill()
                raise TimeoutError(name)
            try:
                mem = handle.memory_info()
                peak = max(peak, getattr(mem, "peak_wset", mem.rss))
            except psutil.NoSuchProcess:
                break
            time.sleep(0.02)
        out, _ = proc.communicate()
    if proc.returncode:
        return {"backend": name, "threads": threads, "batch": batch, "error": proc.returncode}
    result = json.loads(out.strip().splitlines()[-1])
    result["peak_rss_mib"] = peak / (1 << 20)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("scratch", type=Path)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--backends",
        nargs="+",
        default=["candle", "rten", "ort", "rten-quantized", "ort-quantized", "rten-int8", "ort-int8"],
    )
    parser.add_argument("--threads", nargs="+", type=int, default=[1, 6])
    parser.add_argument("--batch", nargs="+", type=int, default=[16, 1])
    parser.add_argument("--passes", type=int, default=3)
    args = parser.parse_args()
    root, exe, path = args.scratch.resolve(), args.exe.resolve(), args.output.resolve()
    path.mkdir(exist_ok=True, parents=True)
    for batch in args.batch:
        for threads in args.threads:
            for backend in args.backends:
                if backend == "dml" and threads != 6:
                    continue
                result = run_one(root, exe, backend, threads, batch, args.passes, path)
                tag = f"{backend}-{threads}-{batch}"
                (path / (tag + ".json")).write_text(json.dumps(result, indent=2), encoding="utf8")
                print(tag, round(result.get("texts_per_second", 0), 2), result.get("error", ""), flush=True)


if __name__ == "__main__":
    main()
