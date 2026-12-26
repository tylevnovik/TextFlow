"""License inventory regressions. Run using services/python-engine/.venv Python."""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import native_notices as notices
else:
    import native_notices as notices


class NativeNotices(unittest.TestCase):
    def test_native_archives_cover_the_locked_release_tree(self):
        for compute_only in (True, False):
            with self.subTest(compute_only=compute_only), tempfile.TemporaryDirectory() as scratch:
                output = Path(scratch) / "THIRD-PARTY-NOTICES.txt"
                # A nonexistent model store is sufficient. The package builder must
                # neither provision assets nor read a developer's own model cache.
                store = Path(scratch) / "unprovisioned"
                with patch.dict(os.environ, {"TEXTFLOW_MODEL_DIR": str(store)}):
                    notices.write_notices(output, compute_only=compute_only)
                self.assertEqual(list(Path(scratch).iterdir()), [output])
                text = output.read_text(encoding="utf-8")
                self.assertNotIn("CPython 3.", text)
                self.assertNotIn("pyo3 0.", text)
                self.assertIn("Apache License", text)
                self.assertIn("rten 0.", text)
                self.assertIn("rten-gemm 0.", text)
                self.assertIn("tokenizers 0.", text)
                self.assertIn("ureq 3.", text)
                self.assertIn("ort-sys 2.", text)
                self.assertIn("Copyright (c) 2019 Paul Meng", text)
                self.assertEqual("Copyright (c) 2026 Taffy Authors" in text, not compute_only)
                self.assertEqual("Direct3D 11 renderer patch" in text, not compute_only)
                self.assertEqual("GPUI Liquid Glass contributors" in text, not compute_only)
                self.assertEqual("Lucide Icons and Contributors" in text, not compute_only)
                roots = ["textflow-compute", "textflow-infer"]
                if not compute_only:
                    roots.append("textflow-studio")
                command = ["cargo", "tree", "--locked", "--target", notices.TARGET, "-e", "normal",
                           "--prefix", "none", "--color", "never"]
                for root in roots:
                    command.extend(["-p", root])
                tree = subprocess.check_output(command, cwd=notices.ROOT, encoding="utf-8")
                expected = set()
                for line in tree.splitlines():
                    if line.strip():
                        name, version, *_ = line.split()
                        if not name.startswith("textflow-"):
                            expected.add(f"{name} {version.removeprefix('v')}")
                actual = {line.partition("   ")[0] for line in text.splitlines() if "   http" in line}
                self.assertFalse(expected - actual, sorted(expected - actual))

    def test_compatibility_edition_covers_the_native_python_bridge(self):
        packages = {p["name"] for p in notices.runtime_packages(False, True)}
        self.assertTrue({"rten", "ort", "tokenizers", "ureq", "pyo3", "pyo3-ffi"} <= packages)

    def test_download_sources_and_extracted_notices_follow_the_catalog(self):
        rendered = "\n".join(notices.optional_downloads())
        manifests = notices.MODEL_MANIFESTS
        for m in json.loads((manifests / "catalog.json").read_text(encoding="utf-8")):
            self.assertIn(f"{m['id']}   Original model card license: {m['license']}", rendered)
            for asset in m["files"]:
                self.assertIn(f"https://huggingface.co/{asset['repository']}/tree/{asset['revision']}", rendered)
        pack = json.loads((manifests / "acceleration.json").read_text(encoding="utf-8"))
        for archive in pack["archives"]:
            self.assertIn(f"https://www.nuget.org/packages/{archive['repository']}/{archive['revision']}", rendered)
        for asset in pack["files"]:
            if asset["name"].endswith(".txt"):
                self.assertIn(asset["name"], rendered)
        self.assertIn("DirectML-LICENSE-CODE.txt", rendered)
        self.assertIn("ORT-ThirdPartyNotices.txt", rendered)


if __name__ == "__main__":
    unittest.main()
