"""Collect local dependency identifiers and license files for the packaged binaries."""
from __future__ import annotations

import hashlib
import json
import subprocess
import sys
import tomllib
from collections import defaultdict
from importlib import metadata
from pathlib import Path

from packaging.requirements import Requirement
from packaging.utils import canonicalize_name

ROOT = Path(__file__).resolve().parents[1]
PYTHON = ROOT / "services/python-engine"
TARGET = "x86_64-pc-windows-msvc"
MODEL_MANIFESTS = ROOT / "crates/textflow-models/src"
# The published .crate files omit their repository-level MIT texts. The
# pinned jieba-rs and taffy LICENSE files have the same body as ureq's MIT
# license. Preserve their exact attributions without fetching during a build.
JIEBA_MIT = ("https://github.com/messense/jieba-rs/blob/29fc82bf60d4787cdff292ce7f99c0e46726129f/LICENSE",
             "Copyright (c) 2018 - 2019 messense\nCopyright (c) 2019 Paul Meng")
MIT_NOTICES = {
    "jieba-rs 0.12.1": JIEBA_MIT,
    "jieba-macros 0.12.1": JIEBA_MIT,
    "taffy 0.16.1": ("https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE",
                     "Copyright (c) 2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors"),
    "seahash 4.1.0": ("https://docs.rs/crate/seahash/4.1.0/source/Cargo.toml",
                      "Package authors listed in Cargo.toml: ticki and Tom Almeida"),
}


def runtime_packages(compute_only: bool, compatibility: bool):
    """Use the release roots and normal edges for this edition, not workspace-wide features."""
    roots = ["textflow-compute", "textflow-infer"]
    if not compute_only:
        roots.append("textflow-studio")
    features = []
    if compatibility:
        roots.append("textflow-kernels")
        features = ["--features", "textflow-kernels/python"]
    tree = ["cargo", "tree", "--locked", "--target", TARGET, "--edges", "normal",
            "--prefix", "none", "--format", "{p}", "--color", "never", *features]
    for root in roots:
        tree.extend(["--package", root])
    output = subprocess.check_output(tree, cwd=ROOT, encoding="utf-8")
    identities = set()
    for line in output.splitlines():
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) < 2 or not parts[1].startswith("v"):
            raise ValueError(f"Unrecognized cargo tree entry: {line!r}")
        identities.add((parts[0], parts[1][1:]))
    missing = {*roots, "textflow-models"} - {name for name, _ in identities}
    if missing:
        raise ValueError(f"Missing release components in cargo tree: {sorted(missing)}")
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET, *features]
    data = json.loads(subprocess.check_output(command, cwd=ROOT))
    packages = defaultdict(list)
    for package in data["packages"]:
        packages[(package["name"], package["version"])].append(package)
    for key in sorted(identities):
        if len(packages[key]) != 1:
            raise ValueError(f"Missing or ambiguous Cargo package for notices: {key}")
        package = packages[key][0]
        if package["id"] not in data["workspace_members"]:
            yield package


def rust_dependencies(compute_only: bool, compatibility: bool):
    packages = list(runtime_packages(compute_only, compatibility))
    # Several Apache-licensed crates, including RTen, omit the common text
    # from their .crate archives. Tokenizers ships the standard Apache text.
    apache = next(Path(p["manifest_path"]).parent / "LICENSE" for p in packages if p["name"] == "tokenizers")
    if not apache.read_text(encoding="utf-8").strip().startswith("Apache License"):
        raise ValueError("Expected the standard Apache License 2.0 text from tokenizers")
    shared = {(p["repository"], p["version"]): Path(p["manifest_path"]).parent / "LICENSE"
              for p in packages if p["license"] == "MIT" and p["repository"]
              and (Path(p["manifest_path"]).parent / "LICENSE").is_file()}
    for package in packages:
        folder = Path(package["manifest_path"]).parent
        paths = [p for p in folder.iterdir() if p.name.lower().startswith(("license", "licence", "copyright", "notice", "copying"))]
        if package["license_file"]:
            paths.append(folder / package["license_file"])
        for sub in ["licenses", "LICENSES", "license"]:
            if (folder / sub).is_dir():
                paths.extend((folder / sub).glob("*"))
        if package["name"] == "zhhz":
            paths.append(folder / "data/UPSTREAM")
        if package["name"] == "gpui-liquid-glass":
            paths.append(folder / "docs/LICENSE-LUCIDE")
        source = package["repository"] or f"https://crates.io/crates/{package['name']}/{package['version']}"
        if package["name"] in {"gpui-liquid-glass", "gpui_renderer_d3d11"}:
            repo, _, revision = package["source"].removeprefix("git+").partition("#")
            source = f"{repo.split('?')[0]}/tree/{revision}"
            if package["name"] == "gpui_renderer_d3d11":
                source += "/vendor/gpui_renderer_d3d11"
                paths.append(folder / "README.md")
                required = [folder / "README.md", folder / "LICENSE-APACHE"]
            else:
                required = [folder / "NOTICE", folder / "docs/LICENSE-LUCIDE"]
            if len(revision) != 40 or any(not p.is_file() for p in required):
                raise ValueError(f"Missing patched renderer or icon notice in {folder}")
        license_spec = package["license"] or ""
        if license_spec == "MIT" and not paths:
            common = shared.get((package["repository"], package["version"]))
            if common:
                paths.append(common)
        if "Apache-2.0" in license_spec and not any(
            p.is_file() and p.name.lower() in {"license", "license-apache", "license-apache.txt"} for p in paths
        ):
            paths.append(apache)
        yield f"{package['name']} {package['version']}", package["license"] or "See license file", source, paths


def optional_downloads() -> list[str]:
    """Render catalog provenance offline. Never access a downloaded model or DLL."""
    lines = [
        "Optional downloads / 按需下载", "-" * 76,
        "模型权重和 Microsoft 加速库由用户按需安装。原模型卡与转换仓库分别列出，请查阅相应许可。",
        "The installer and portable archives contain no model weights or Microsoft inference DLLs.",
        "Original model card license identifiers describe the original models. See the linked repositories",
        "for conversion provenance and applicable terms. Each URL identifies the exact catalog revision.",
        "",
    ]
    models = json.loads((MODEL_MANIFESTS / "catalog.json").read_text(encoding="utf-8"))
    for model in models:
        origin = (model["repository"], model["revision"])
        lines.append(f"{model['id']}   Original model card license: {model['license']}")
        lines.append(f"  https://huggingface.co/{origin[0]}/tree/{origin[1]}")
        sources = {(f["repository"], f["revision"]) for f in model["files"]}
        for repo, revision in sorted(sources - {origin}):
            lines.append(f"  Conversion: https://huggingface.co/{repo}/tree/{revision}")

    pack = json.loads((MODEL_MANIFESTS / "acceleration.json").read_text(encoding="utf-8"))
    lines.extend([
        "", f"{pack['id']}   {pack['license']}",
        "The optional Windows acceleration package carries separate Microsoft terms. Read the",
        "DirectML software license, including its data collection section, before use.",
        "The following files accompany the libraries in the installed acceleration directory.",
    ])
    for archive in pack["archives"]:
        name, revision = archive["repository"], archive["revision"]
        notices = sorted(f["name"] for f in pack["files"] if f["repository"] == name
                         and f["revision"] == revision and f["name"].lower().endswith(".txt"))
        if not any("LICENSE" in n for n in notices) or not any("ThirdPartyNotices" in n for n in notices):
            raise ValueError(f"Acceleration package {name} {revision} is missing its legal notices")
        lines.append(f"  https://www.nuget.org/packages/{name}/{revision}")
        lines.append("  " + ", ".join(notices))
    return [*lines, ""]


def python_dependencies():
    manifest = tomllib.loads((PYTHON / "pyproject.toml").read_text(encoding="utf-8"))
    seen = {"fastapi", "uvicorn"}
    queue = list(manifest["project"]["dependencies"])
    yield "CPython " + sys.version.split()[0], "PSF-2.0", "https://www.python.org", [Path(sys.base_prefix) / "LICENSE.txt"]
    queue.append("pyinstaller")
    while queue:
        req = Requirement(queue.pop())
        if req.marker and not req.marker.evaluate():
            continue
        name = canonicalize_name(req.name)
        if name in seen:
            continue
        seen.add(name)
        dist = metadata.distribution(name)
        if name != "pyinstaller":
            queue.extend(dist.requires or [])
        info = dist.metadata
        license_text = (info.get("License-Expression") or info.get("License") or "See license file").strip()
        if name == "yake" and dist.version == "0.7.3":
            license_text = "See bundled YAKE! License Agreement (AGPLv3 text, package metadata says LGPLv3)"
        licenses = [Path(dist.locate_file(file)) for file in dist.files or [] if
                    file.name.lower().startswith(("license", "licence", "copyright", "copying", "notice"))
                    and file.suffix.lower() in {"", ".md", ".txt", ".rst", ".rtf"}]
        yield f"{info['Name']} {dist.version}", license_text, f"https://pypi.org/project/{name}/{dist.version}/", licenses


def write_notices(path: Path, *, compute_only: bool, compatibility: bool = False) -> None:
    contents: dict[str, list[str]] = defaultdict(list)
    lines = ["TextFlow Studio — Third-party software", "",
             "The application license applies to TextFlow code. Third-party components retain their own licenses.",
             "This inventory includes runtime dependencies and license notices available in source distributions.",
             "Source links refer to packages, including packages with multiple licensing options.",
             "Both editions ship textflow-compute and textflow-infer. The latter includes RTen and",
             "the Rust ort bindings. The local model manager uses pinned download manifests.", ""]
    if not compute_only:
        lines.extend([
            "Desktop rendering / 桌面渲染", "-" * 76,
            "TextFlow Studio uses GPUI Liquid Glass with a modified GPUI Direct3D 11 renderer.",
            "The exact renderer revision, patch description, upstream license and Lucide/Feather",
            "icon notices are included below. References in upstream notices to demo artwork",
            "or the optional Web view describe the upstream library's other distribution targets.", "",
        ])
    lines.extend(optional_downloads())
    for title, groups in [("Rust", rust_dependencies(compute_only, compatibility)),
                          ("Python", python_dependencies() if compatibility else [])]:
        entries = []
        for label, license_text, source, filenames in groups:
            if title == "Rust" and label in MIT_NOTICES:
                source, _ = MIT_NOTICES[label]
            if len(license_text) > 130 or "\n" in license_text:
                contents[license_text].append(label)
                license_text = "See license text"
            entries.append(f"{label}   {license_text}   {source}")
            for file in sorted(set(filenames)):
                if file.is_file() and file.stat().st_size < 2_000_000:
                    data = file.read_text(encoding="utf8", errors="replace").strip()
                    if data and "\x00" not in data and label not in contents[data]:
                        contents[data].append(label)
        if entries:
            lines.extend([title, "-" * 76, *sorted(entries, key=str.casefold), ""])
        if title == "Rust":
            missing = {entry.partition("   ")[0] for entry in entries}.intersection(MIT_NOTICES)
            if missing:
                template = next(t for t, labels in contents.items() if t.startswith("MIT License")
                                and any(label.startswith("ureq ") for label in labels))
                start = "Permission is hereby granted"
                body = template.partition(start)[2]
                if hashlib.sha256(body.encode()).hexdigest() != "681b9ca823c63ec86ac27cb3557ca4e077a3696b7e9765ffe638b54742769d60":
                    raise ValueError("MIT license template changed; recheck repository license texts")
                for label in sorted(missing):
                    _, attribution = MIT_NOTICES[label]
                    contents[f"MIT License\n\n{attribution}\n\n{start}{body}"].append(label)
    if not compute_only:
        lines.extend(["Dictionary source files", "-" * 76])
        manifest = PYTHON / "app/builtin_dictionary_sources/manifest.json"
        for entry in json.loads(manifest.read_text(encoding="utf-8-sig"))["files"]:
            lines.append(f"{entry['relative_path']}   {entry['source_url']}")
    for text, packages in sorted(contents.items(), key=lambda p: (p[1][0].casefold(), p[0])):
        lines.extend(["", "=" * 76, ", ".join(sorted(packages, key=str.casefold)), "-" * 76, text])
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{path.name}: {len(contents)} distinct notices.", flush=True)
