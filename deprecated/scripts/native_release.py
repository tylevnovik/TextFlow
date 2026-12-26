"""Assemble a private staging tree, Windows installer and portable archives."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path

import pefile

from native_resources import pack_resources
from native_notices import ROOT, TARGET, write_notices


def release_directory() -> Path:
    return ROOT / (os.environ.get("CARGO_TARGET_DIR") or "target") / TARGET / "release"


def publish(artifact: Path, destination: Path) -> None:
    """Even when Cargo stages on a second drive, publish by a local rename."""
    if destination.drive.casefold() == artifact.drive.casefold():
        os.replace(artifact, destination)
        return
    with tempfile.NamedTemporaryFile(dir=destination.parent, prefix=".partial-", delete=False) as staged:
        partial = Path(staged.name)
    try:
        shutil.copyfile(artifact, partial)
        with artifact.open("rb") as src, partial.open("rb") as dst:
            if hashlib.file_digest(src, "sha256").digest() != hashlib.file_digest(dst, "sha256").digest():
                raise ValueError(f"Failed to verify {artifact.name} after copying to the release drive")
        os.replace(partial, destination)
    finally:
        partial.unlink(missing_ok=True)


def read_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def check_native(path: Path) -> None:
    with pefile.PE(str(path), fast_load=True) as pe:
        pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_IMPORT"]])
        imports = {item.dll.decode("ascii").lower() for item in pe.DIRECTORY_ENTRY_IMPORT}
        forbidden = ("python", "vcruntime", "msvcp", "webview", "node.")
        if pe.FILE_HEADER.Machine != 0x8664 or any(m.startswith(forbidden) for m in imports):
            raise ValueError(f"Expected an x64 native binary with system dependencies only: {path} {imports}")


def validate_engine(path: Path, version: str) -> None:
    internal = path / "_internal"
    app = internal / "app"
    sample = app / "bundled_sample_workspace"
    catalog = read_json(app / "native-catalog.json")
    manifest = read_json(sample / "bundled_workspace.json")
    if (manifest["source_set"] != "generated-teaching" or manifest["project_count"] != 3 or
            catalog["product_version"] != version or
            catalog["builtin_samples_revision"] != manifest["builtin_samples_revision"]):
        raise ValueError("Unexpected sample workspace or node catalog")
    for f in ("textflow-engine.exe", "_internal/textflow_kernels.pyd", "_internal/python3.dll",
              "_internal/python312.dll", "_internal/app/workflow/nodes/builtin-modules.json",
              "_internal/app/bundled_sample_workspace/blank/project.db.gz"):
        if not (path / f).is_file():
            raise ValueError(f"Missing packaged engine component: {f}")
    if list(sample.rglob("*.xlsx")) or list(sample.rglob("*.xls")):
        raise ValueError("Raw spreadsheet in the teaching template")


def archive(source: Path, target: Path) -> None:
    with zipfile.ZipFile(target, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as out:
        for file in sorted(source.rglob("*")):
            out.write(file, file.relative_to(source))
    with zipfile.ZipFile(target) as z:
        failure = z.testzip()
        if failure is not None:
            raise ValueError(f"Archive failed verification: {failure}")


def uninstall_list(stage: Path, target: Path) -> int:
    def safe_path(path: Path) -> str:
        relative = str(path.relative_to(stage))
        if any(ch in relative for ch in ('"', '\r', '\n')) or path.is_symlink():
            raise ValueError(f"Invalid installer entry: {path}")
        return relative.replace("$", "$$")

    files = list(stage.rglob("*"))
    size = 0
    lines = []
    for path in sorted(files):
        if path.is_file():
            size += path.stat().st_size
            lines.append(f'Delete "$INSTDIR\\{safe_path(path)}"')
    for path in sorted(files, key=lambda p: len(p.parts), reverse=True):
        if path.is_dir():
            lines.append(f'RMDir "$INSTDIR\\{safe_path(path)}"')
    target.write_text("\n".join(lines) + "\n", encoding="utf-8-sig")
    return (size + 1023) // 1024


def write_manuals(stage: Path, *, compute: bool, compatibility: bool) -> None:
    names = {"compute.md": "COMPUTE.md", "native-engine.md": "ENGINE.md", "current-status.md": "LIMITS.md",
             "model-center.md": "MODELS.md", "semantic.md": "SEMANTIC.md",
             "semantic-algorithms.md": "VECTORS.md", "semantic-research.md": "RESEARCH.md",
             "yake.md": "YAKE.md", "regex.md": "REGEX.md", "migration.md": "MIGRATION.md", "wasm.md": "WASM.md"}
    if not compute:
        names["native-start.md"] = "START.md"

    def link(match: re.Match[str]) -> str:
        label, filename, fragment = match.groups()
        if filename in names:
            return f"[{label}]({names[filename]}{fragment or ''})"
        if filename in {"architecture.md", "development.md", "benchmark.md", "benchmark-inference.md", "workflow-runtime.md", "native-start.md"}:
            return f"《{label}》（源码 docs/{filename}）"
        if filename.startswith("../") and (ROOT / filename[3:]).exists():
            return f"《{label}》（源码 {filename[3:]}）"
        raise ValueError(f"Unknown local manual: {filename}")

    for source, target in names.items():
        text = (ROOT / "docs" / source).read_text(encoding="utf8")
        if target == "START.md":
            edition = "兼容版，包含旧版计算引擎" if compatibility else "Rust 版，无需 Python"
            text = f"本包为 TextFlow Studio {edition}。\n\n" + text
        text = re.sub(r"\[([^\]\n]+)\]\(([\w-]+\.md|\.\./[\w./-]+)(#[^)\n]*)?\)", link, text)
        (stage / target).write_text(text, encoding="utf8")


def stage_files(stage: Path, binaries: Path, *, compute=False, engine: Path | None = None) -> None:
    stage.mkdir()
    programs = ["textflow-compute.exe", "textflow-infer.exe"]
    if not compute:
        programs.append("textflow-studio.exe")
    for binary in programs:
        check_native(binaries / binary)
        shutil.copyfile(binaries / binary, stage / binary)
    shutil.copyfile(ROOT / "LICENSE", stage / "LICENSE")
    shutil.copyfile(ROOT / "fixtures/native-smoke.csv", stage / "example.csv")
    shutil.copyfile(ROOT / "fixtures/compute-query.json", stage / "example.json")
    shutil.copyfile(ROOT / "fixtures/semantic-query.json", stage / "example-semantic.json")
    shutil.copyfile(ROOT / "target/plugin-sdk/wasm32-unknown-unknown/release/term_share.wasm", stage / "term-share.wasm")
    write_manuals(stage, compute=compute, compatibility=engine is not None)
    write_notices(stage / "THIRD-PARTY-NOTICES.txt", compute_only=compute, compatibility=engine is not None)
    if engine:
        shutil.copytree(engine, stage / "engine")


def build_studio(makensis: Path, version: str, work: Path, *, engine: Path | None,
                 catalog: Path, sample: Path) -> list[Path]:
    release = release_directory()
    edition = "-compat" if engine else ""
    stage = work / f"studio{edition}"
    stage_files(stage, release, engine=engine)
    if not engine:
        pack_resources(catalog, sample, stage / "resources")
        for item in stage.rglob("*"):
            if item.suffix.lower() in {".pyd", ".py", ".dll", ".pyc", ".js"} or item.name == "textflow-engine.exe":
                raise ValueError(f"Unexpected dependency in Rust-only package: {item}")
    include = work / f"owned-files{edition}.nsh"
    size_kb = uninstall_list(stage, include)
    icon = max((release / "build").rglob("textflow.ico"), key=lambda p: p.stat().st_mtime)
    name = f"TextFlow-Studio-{version}-windows-x64{edition}"
    installer = work / f"{name}-setup.exe"
    portable = work / f"{name}-portable.zip"
    print(f"Building {name} ({size_kb} KiB)", flush=True)
    defines = ["/DCOMPAT=1"] if engine else []
    subprocess.run([str(makensis), "/V3", "/INPUTCHARSET", "UTF8", *defines, f"/DVERSION={version}",
                    f"/DSTAGE={stage}", f"/DOUTPUT={installer}", f"/DICONFILE={icon}",
                    f"/DUNINSTALL_LIST={include}", f"/DSIZEKB={size_kb}",
                    str(ROOT / "scripts/installer-native.nsi")], check=True)
    archive(stage, portable)
    return [installer, portable]


def package(engine: Path | None, makensis: Path, work: Path, catalog: Path | None, sample: Path | None) -> None:
    version = read_json(ROOT / "textflow.config.json")["product"]["version"]
    if engine:
        validate_engine(engine, version)
        app = engine / "_internal/app"
        catalog = app / "native-catalog.json"
        sample = app / "bundled_sample_workspace"
    if not catalog or not sample or read_json(catalog)["product_version"] != version:
        raise ValueError("Expected a matching catalog and teaching workspace")
    data = read_json(sample / "bundled_workspace.json")
    if data["builtin_samples_revision"] != read_json(catalog)["builtin_samples_revision"]:
        raise ValueError("Unexpected teaching workspace version")
    release = release_directory()
    compute = work / "compute"
    stage_files(compute, release, compute=True)
    tool = work / f"TextFlow-Compute-{version}-windows-x64.zip"
    archive(compute, tool)
    files = build_studio(makensis, version, work, engine=None, catalog=catalog, sample=sample)
    if engine:
        files.extend(build_studio(makensis, version, work, engine=engine, catalog=catalog, sample=sample))
    files.append(tool)
    sums = work / "SHA256SUMS"
    with sums.open("x", encoding="ascii", newline="\n") as output:
        for file in files:
            with file.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            output.write(f"{digest}  {file.name}\n")
    destination = ROOT / ("dist/native" if engine else "dist/rust-only")
    destination.mkdir(parents=True, exist_ok=True)
    for file in [*files, sums]:
        if not file.is_file() or not file.stat().st_size:
            raise ValueError(f"Missing output: {file}")
        publish(file, destination / file.name)
        print(destination / file.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path)
    parser.add_argument("--catalog", type=Path)
    parser.add_argument("--sample", type=Path)
    parser.add_argument("--makensis", required=True, type=Path)
    parser.add_argument("--work", required=True, type=Path)
    args = parser.parse_args()
    package(args.engine.resolve(strict=True) if args.engine else None, args.makensis.resolve(strict=True),
            args.work.resolve(strict=True), args.catalog, args.sample)
