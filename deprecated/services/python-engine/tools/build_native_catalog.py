"""Export the built-in desktop catalog without running user plugins or touching a workspace."""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if __name__ == "__main__":
    sys.path.insert(0, str(ROOT))


def build_catalog() -> dict:
    from app.api.native import PROFILES
    from app.domain.import_profiles import default_import_template
    from app.samples.projects import BUILTIN_SAMPLE_PROJECT_DATA_REVISION
    from app.workflow.nodes.loader import register_builtin_node_modules
    from app.workflow.registry import NodeRegistryBuilder
    from app.workflow.schema import port_compatibility_from_definitions

    builder = NodeRegistryBuilder()
    register_builtin_node_modules(builder)
    registry = builder.build()
    config = json.loads((ROOT.parents[1] / "textflow.config.json").read_text(encoding="utf-8"))
    return {
        "schema_version": "1.0",
        "product_version": config["product"]["version"],
        "builtin_samples_revision": BUILTIN_SAMPLE_PROJECT_DATA_REVISION,
        "node_definitions": registry.definitions,
        "plugin_errors": [],
        "port_compatibility": port_compatibility_from_definitions(registry.definitions),
        "profiles": [default_import_template(k) for k in PROFILES],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    catalog = build_catalog()
    args.output.write_text(json.dumps(catalog, ensure_ascii=False, allow_nan=False, separators=(",", ":")), encoding="utf8")
    print(f"Built native catalog with {len(catalog['node_definitions'])} nodes and {len(catalog['profiles'])} profiles")
