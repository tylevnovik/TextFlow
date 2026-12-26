"""Verify the actual distribution. Every write goes into a fresh temporary directory."""
from __future__ import annotations

import argparse
import configparser
import hashlib
import json
import os
import re
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path
from native_resources import digest_tables

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "dist/native"


def load(path: Path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def check_archives(folder: Path, *, require_compat: bool = False) -> dict[str, str]:
    version = load(ROOT / "textflow.config.json")["product"]["version"]
    app = f"TextFlow-Studio-{version}-windows-x64"
    standard = {
        f"TextFlow-Compute-{version}-windows-x64.zip", f"{app}-setup.exe", f"{app}-portable.zip",
    }
    compat = {f"{app}-compat-setup.exe", f"{app}-compat-portable.zip"}
    allowed = standard | compat
    listed = {}
    for line in (folder / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        digest, _, name = line.partition("  ")
        if name not in allowed or name in listed or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError(f"Invalid or duplicate SHA256SUMS entry: {line!r}")
        listed[name] = digest
    # All top-level release archives must be covered. Keep older builds in
    # their own subdirectory, alongside any preview or validation directories.
    actual = {p.name for p in folder.iterdir() if p.is_file() and p.suffix.lower() in {".exe", ".zip"}}
    expected = allowed if require_compat or compat.intersection(actual | listed.keys()) else standard
    if actual != expected:
        raise ValueError(f"Invalid release files in {folder}: missing {sorted(expected - actual)}, "
                         f"unexpected {sorted(actual - expected)}. Keep older builds in a separate directory.")
    if listed.keys() != expected:
        raise ValueError(f"Missing SHA256SUMS entries: {sorted(expected - listed.keys())}")
    for name, digest in listed.items():
        with (folder / name).open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError(f"SHA-256 mismatch: {name}")
    return listed


def unpack(path: Path, destination: Path):
    with zipfile.ZipFile(path) as archive:
        for entry in archive.namelist():
            if not (destination / entry).resolve().is_relative_to(destination):
                raise ValueError(f"Archive path {entry} is outside its target")
        archive.extractall(destination)


def run(command, cwd: Path, *, raw=False, **kwargs):
    startup = subprocess.STARTUPINFO()
    startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    startup.wShowWindow = subprocess.SW_HIDE
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TEXTFLOW_", "PYTHON", "VIRTUAL_ENV"))}
    env["PATH"] = os.pathsep.join([str(Path(os.environ["SystemRoot"]) / "System32"), os.environ["SystemRoot"]])
    env["LOCALAPPDATA"] = str(cwd)
    env.update(kwargs.pop("env", {}))
    result = subprocess.run(command, cwd=cwd, env=env, shell=False, startupinfo=startup, timeout=180,
                            creationflags=subprocess.CREATE_NO_WINDOW, capture_output=True, **kwargs)
    if result.returncode and not raw:
        raise RuntimeError(f"{command} exited with {result.returncode}\n{result.stderr[-2000:]!r}")
    return result


def check_manuals(directory: Path, *, studio: bool) -> None:
    names = {"ENGINE.md", "COMPUTE.md", "LIMITS.md", "YAKE.md", "REGEX.md", "MIGRATION.md", "WASM.md"}
    names.update({"MODELS.md", "SEMANTIC.md", "VECTORS.md", "RESEARCH.md"})
    if studio:
        names.add("START.md")
    assert names <= {p.name for p in directory.iterdir() if p.is_file()}
    worker = directory / "textflow-infer.exe"
    assert worker.is_file()
    # Start the real packaged worker with only system DLLs on PATH. A failed
    # loader or broken executable must not pass the missing-model test.
    with tempfile.TemporaryDirectory(prefix="tf-empty-models-") as tmp:
        probe = run([worker, "--model", "bge-small-zh-v1.5", "--backend", "rten"],
                    Path(tmp), raw=True, input=b"", env={"TEXTFLOW_MODEL_DIR": tmp})
        assert probe.returncode == 1, (probe.returncode, probe.stderr)
        reply = json.loads(probe.stdout)
        assert reply["event"] == "error" and "尚未安装" in reply["message"], reply
        assert not list(Path(tmp).rglob("*.onnx"))
    example = load(directory / "example-semantic.json")
    assert len(example["documents"]) == 12 and example["options"]["semantic"]["analysis"]["search"]
    forbidden = {".onnx", ".safetensors", ".gguf", ".ort", ".rten"}
    assert not [p for p in directory.rglob("*") if p.suffix.lower() in forbidden or
                p.name.lower() in {"onnxruntime.dll", "directml.dll", "tokenizer.json"}]
    manuals = {name: (directory / name).read_text(encoding="utf8") for name in names}
    for source, body in manuals.items():
        assert body.strip()
        for link in re.findall(r"\]\(([^)\n]+)\)", body):
            if link.startswith("https://"):
                continue
            target, _, anchor = link.partition("#")
            assert target in manuals, (source, link)
            if anchor:
                headings = re.findall(r"^#{1,6}\s+(.+)$", manuals[target], re.M)
                assert anchor in {re.sub(r"[^\w -]", "", title).lower().replace(" ", "-")
                                  for title in headings}, (source, link)


def test_studio(directory: Path, root: Path, label: str, version: str) -> dict:
    check_manuals(directory, studio=True)
    workspace = root / f"workspace-{label}"
    start = time.perf_counter()
    run([directory / "textflow-studio.exe", "--self-check"], root,
        env={"TEXTFLOW_WORKSPACE_ROOT": str(workspace)})
    report = load(workspace / "self-check.json")
    assert "error" not in report and report["version"] == version, report
    assert report["projects"] == 3 and report["nodes"] == 63 and report["profiles"] == 7, report
    assert report["documents"] == 240 and report["stat_documents"] == 18 and report["token_count"] > 0, report
    for table in ("frequency_table", "term_document_table", "term_year_table", "similarity_table",
                  "selected_feature_terms", "keyword_result", "institution_keyword_cooccurrence", "filtered_documents",
                  "keyword_cluster_result", "topic_summary_table", "clustering_result","institution_topic_cooccurrence"):
        assert report["stat_tables"][table] > 0, (table, report)
    assert not report["started_sidecar"], report
    assert not (workspace / "cache/engine.log").exists()
    assert not list(workspace.rglob("seed.db"))
    assert len(list((workspace / "projects").glob("*.tfproj/project.db"))) == 3
    mode = "compat" if (directory / "engine").is_dir() else "rust"
    assert mode == ("compat" if "compat" in label else "rust")
    report["edition"] = mode
    if mode == "rust":
        assert (directory / "resources/bundled_sample_workspace/blank/project.db.gz").is_file()
        assert not [p for p in directory.rglob("*") if p.suffix.lower() in (".pyd", ".py", ".pyc", ".js", ".dll")]
        assert {p.name for p in directory.rglob("*.exe")} <= {"textflow-compute.exe", "textflow-infer.exe", "textflow-studio.exe", "Uninstall.exe"}
        assert "CPython 3." not in (directory / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf8")
    else:
        assert (directory / "engine/textflow-engine.exe").is_file()
    report["wall_seconds"] = round(time.perf_counter() - start, 3)
    print(label, json.dumps(report), flush=True)
    return report


def test_plugin(directory: Path) -> dict:
    exe = directory / "textflow-compute.exe"
    module = directory / "term-share.wasm"
    digest = hashlib.sha256(module.read_bytes()).hexdigest()
    info = json.loads(run([exe, "--plugin-info", module], directory).stdout)
    assert info["sha256"] == digest
    manifest = info["manifest"]
    assert manifest["id"] == "studio.term-share" and manifest["name"] == "词频占比"
    assert {p["key"] for p in manifest["params"]} == {"min_tf", "show_count"}

    query = {
        "stage": "filtered",
        "documents": [{"doc_id": "a", "filtered_tokens": ["河", "桥", "河", "河"]}],
        "options": {"table_steps": [{
            "inputs": {"table_in": "frequency_table"},
            "action": {"step": "wasm_table", "config": {
                "sha256": digest, "ordinal": 1, "label": "词频占比",
                "params": {"min_tf": 2, "show_count": True},
            }},
        }]},
    }
    payload = json.dumps(query).encode()
    denied = run([exe], directory, input=payload, raw=True)
    assert denied.returncode != 0 and digest.encode() in denied.stderr and b"--plugin" in denied.stderr
    command = [exe, "--plugin", module]
    result = json.loads(run(command, directory, input=payload).stdout)
    expected = [{"term": "河", "tf": 3, "share_percent": 75.0}]
    assert result["tables"]["wasm_table"] == expected

    frame = (json.dumps({"id": 42, "query": query}) + "\n").encode()
    rejected = json.loads(run([exe, "--stdio"], directory, input=frame).stdout)
    assert rejected["id"] == 42 and "error" in rejected and "result" not in rejected
    accepted = json.loads(run([*command, "--stdio"], directory, input=frame).stdout)
    assert accepted["id"] == 42 and accepted["result"]["tables"]["wasm_table"] == expected
    return {"id": manifest["id"], "sha256": digest, "explicit_only": True, "worker": True}


def test_native_examples(directory: Path) -> dict:
    """Use only data examples in the bundled manuals, with the same restricted PATH as end users."""
    exe = directory / "textflow-compute.exe"

    def example(name: str):
        body = (directory / name).read_text(encoding="utf8")
        return json.loads(body.split("```json\n", 1)[1].split("```", 1)[0])

    def evaluate(payload: dict):
        return json.loads(run([exe], directory, input=json.dumps(payload).encode()).stdout)

    keywords = evaluate(example("YAKE.md"))
    method = keywords["operations"]["keyword_extraction"]["details"]
    assert method["keyword_method"] == "yake" and method["fallback_documents"] == 0
    top = keywords["tables"]["keyword_result"][0]
    assert top["scope"] == "doc" and top["keyword"] == "blue sky" and top["score"] == 0.952922, top
    rules = example("REGEX.md")
    for first, marker in [(True, "id"), (False, "code")]:
        rules["options"]["first_match"] = first
        output = evaluate(rules)
        audit = output["tables"]["audit_table"]
        text = output["stage_previews"][0]["normalized_text"]
        assert text == f"编号 {marker}_123 号 编号 {marker}_7 号 其他32号", text
        assert {r["rule_entry_id"]: r["occurrences"] for r in audit} == (
            {"number": 2} if first else {"number": 2, "label": 2}
        ), audit
    return {"yake_top": top, "regex_first_match": True, "regex_chained": True}


def test_cli(directory: Path):
    check_manuals(directory, studio=False)
    exe = directory / "textflow-compute.exe"
    assert not list(directory.rglob("*.dll"))
    catalog = json.loads(run([exe, "--models"], directory).stdout)
    assert len(catalog["models"]) == 9
    assert all(m["state"] == "missing" for m in catalog["models"])
    trial = run([exe, "--input", "example.csv", "--embed", "bge-small-zh-v1.5"], directory, raw=True)
    assert trial.returncode and "尚未安装" in trial.stderr.decode("utf8"), trial.stderr
    assert not list(Path(catalog["directory"]).glob("*/model.onnx"))
    plugin = test_plugin(directory)
    examples = test_native_examples(directory)
    run([exe, "--input", directory / "example.json", "--export", "study"], directory)
    result = load(directory / "study/report.json")
    assert result["document_count"] == 2 and result["token_count"] > 0
    assert any(r["rule_entry_id"] == "synonym-01" for r in result["tables"]["audit_table"])
    assert any(r["term"] == "轨道交通" and r["tf"] == 3 for r in result["tables"]["frequency_table"])
    for name in ("similarity_table", "selected_feature_terms", "keyword_result", "institution_keyword_cooccurrence",
                 "keyword_cluster_result", "topic_summary_table", "clustering_result","institution_topic_cooccurrence"):
        assert result["tables"][name] and (directory / f"study/{name}.csv").is_file(), name
    assert result["tables"]["similarity_table"][0]["institution_b"] == "环境研究室"
    proc = run([exe, "--input", "example.csv"], directory)
    raw = json.loads(proc.stdout)
    assert raw["document_count"] == 18 and raw["token_count"] > 0
    assert not raw["tables"]["similarity_table"]
    run([exe, "--input", "example.csv", "--all", "--reports", "--export", "complete"], directory)
    with zipfile.ZipFile(directory / "complete/tables.xlsx") as book:
        assert book.testzip() is None and "xl/worksheets/sheet12.xml" in book.namelist()
    for chart in ("frequency", "cooccurrence", "clusters", "topics", "keyword_clusters", "project_keywords",
                  "keyword_wordcloud", "institution_topic_heatmap"):
        assert (directory / f"complete/{chart}.png").read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), chart
    html = (directory / "complete/report.html").read_text(encoding="utf8")
    assert "<svg" in html and "语料分析报告" in html and "<script" not in html
    frame = json.dumps({"id": 8, "query": {"stage": "filtered", "documents": [
        {"doc_id": "a", "filtered_tokens": ["city", "river", "city"]}]}})
    proc = run([exe, "--stdio"], directory, input=("oops\n" + frame + "\n").encode())
    failure, ok = map(json.loads, proc.stdout.splitlines())
    assert "error" in failure and ok["id"] == 8 and ok["result"]["tables"]["frequency_table"][0]["tf"] == 2
    # Execute the actual example installed next to the binary, including
    # its canonical digest and the unbound query after clearing the session.
    doc = (directory / "COMPUTE.md").read_text(encoding="utf8")
    example = doc.split("## 多次查询共用词表", 1)[1].split("```jsonl", 1)[1].split("```", 1)[0].strip()
    frames = [json.loads(line) for line in example.splitlines()]
    proc = run([exe, "--stdio"], directory, input=(example + "\n").encode())
    loaded, before, cleared, after = map(json.loads, proc.stdout.splitlines())
    assert loaded["rules_sha256"] == frames[1]["rules_sha256"] and loaded["rule_count"] == 1
    assert before["result"]["token_count"] == 3 and cleared["cleared"] is True
    assert after["result"]["token_count"] == 5
    print("Native CLI, opt-in model catalog, YAKE, regex, WASM plugin, CSV, JSON, XLSX, HTML, PNG, audit and worker recovery verified", flush=True)
    return {"documents": raw["document_count"], "tokens": raw["token_count"], "engine": raw["engine"],
            "example_json": {k:len(v) for k,v in result["tables"].items()}, "worker_recovery": True,
            "worker_dictionary": True, "plugin": plugin, "native_examples": examples,
            "optional_assets": len(catalog["models"]), "no_bundled_models": True}


def test_installer(installer: Path, root: Path, version: str, portable: Path, *, compat=False,
                   other: Path | None = None) -> dict:
    dest = root / "安装 验证"
    # NSIS /D= must be the last parameter, deliberately unquoted.
    command = f'"{installer}" /S /TEST /D={dest}'
    unowned = root / "unrelated"
    unowned.mkdir()
    sentinel = unowned / "user.txt"
    sentinel.write_text("retain", encoding="utf8")
    blocked = run(f'"{installer}" /S /TEST /D={unowned}', root, raw=True)
    assert blocked.returncode != 0 and list(unowned.iterdir()) == [sentinel] and sentinel.read_text() == "retain"
    dest.mkdir()
    run(command, root)
    marker = dest / ".textflow-install.ini"
    data = marker.read_bytes()
    config = configparser.ConfigParser()
    config.read_string(data.decode("utf-16" if data.startswith(b"\xff\xfe") else "ascii"))
    product = "native" if compat else "rust"
    assert config["Install"]["Regression"] == "1" and config["Install"]["Product"] == f"com.textflow.studio.{product}"
    if other:
        assert run(f'"{other}" /S /TEST /D={dest}', root, raw=True).returncode != 0
        assert marker.read_bytes() == data
    files = lambda p: {f.relative_to(p) for f in p.rglob("*") if f.is_file()}
    expected = files(portable)
    assert files(dest) == expected | {Path("Uninstall.exe"), Path(marker.name)}
    for filename in expected:
        assert (dest / filename).stat().st_size == (portable / filename).stat().st_size, filename
    label = "installed-compat" if compat else "installed"
    installed = test_studio(dest, root, label, version)
    unrelated = dest / "用户文件.txt"
    unrelated.write_text("sentinel", encoding="utf8")
    nested = dest / ("engine" if compat else "resources") / "keep.txt"
    nested.write_text("sentinel", encoding="utf8")
    # Exercise reinstall into a recognized installation and preserve user additions.
    run(command, root)
    assert (dest / "textflow-studio.exe").exists()
    run([dest / "Uninstall.exe", "/S"], root)
    deadline = time.monotonic() + 60
    while files(dest) != {unrelated.relative_to(dest), nested.relative_to(dest)} and time.monotonic() < deadline:
        time.sleep(0.25)
    left = files(dest)
    assert left == {unrelated.relative_to(dest), nested.relative_to(dest)}, sorted(left)[:10]
    assert unrelated.read_text(encoding="utf8") == nested.read_text(encoding="utf8") == "sentinel"
    assert (root / f"workspace-{label}/projects/workspace.json").is_file()
    installed.update(empty_directory=True, rejected_unrelated_directory=True, upgrade=True,
                     uninstall=True, retained_projects=True, retained_user_files=True, rejected_other_edition=bool(other))
    print("Verified installer, in-place upgrade, uninstall, project and file retention", flush=True)
    return installed


def verify(folder: Path, *, require_compat: bool = False):
    version = load(ROOT / "textflow.config.json")["product"]["version"]
    checksums = check_archives(folder, require_compat=require_compat)
    app = f"TextFlow-Studio-{version}-windows-x64"
    with tempfile.TemporaryDirectory(prefix="tf-release-") as scratch:
        root = Path(scratch).resolve()
        portable, compute = root / "portable", root / "compute"
        unpack(folder / f"TextFlow-Compute-{version}-windows-x64.zip", compute)
        unpack(folder / f"{app}-portable.zip", portable)
        setup = folder / f"{app}-setup.exe"
        alt = folder / f"{app}-compat-setup.exe"
        both = alt.name in checksums
        report = {"sha256": checksums, "cli": test_cli(compute),
                  "portable": test_studio(portable, root, "portable", version),
                  "installed": test_installer(setup, root, version, portable, other=alt if both else None)}
        assert hashlib.sha256((portable / "term-share.wasm").read_bytes()).hexdigest() == report["cli"]["plugin"]["sha256"]
        if both:
            second = root / "compat"
            second.mkdir()
            compat = second / "portable"
            unpack(folder / f"{app}-compat-portable.zip", compat)
            assert (compat / "term-share.wasm").read_bytes() == (portable / "term-share.wasm").read_bytes()
            report["portable_compat"] = test_studio(compat, second, "portable-compat", version)
            report["installed_compat"] = test_installer(alt, second, version, compat, compat=True, other=setup)
            verified = {}
            for path in sorted((root / "workspace-portable/projects").glob("*.tfproj")):
                db = path / "project.db"
                original = compat / "engine/_internal/app/bundled_sample_workspace/projects" / path.name / "project.db"
                left, right = digest_tables(db), digest_tables(original)
                assert left == right, (path.name, [table for table in left if left[table] != right[table]])
                verified[path.name] = left
            assert len(verified) == 3
            report["verified_seed_tables"] = verified
            print("Restored teaching databases match all eight original tables in each project", flush=True)
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=OUTPUT)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--require-compat", action="store_true",
                        help="Require both the standard and compatibility editions for a full release.")
    args = parser.parse_args()
    result = verify(args.dist.resolve(strict=True), require_compat=args.require_compat)
    if args.report:
        args.report.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf8")
