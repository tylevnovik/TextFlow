from __future__ import annotations

import gzip
import hashlib
import json
import pickle
import re
from tempfile import NamedTemporaryFile
from pathlib import Path
from typing import Any

from ...domain.common import utc_now_iso
from .previews import _json_ready

CORPUS_PORT_TYPES = {
    "CorpusTable",
    "ProjectCorpus",
    "ScopedCorpus",
    "CleanCorpus",
    "NormalizedCorpus",
    "TokenCorpus",
    "FilteredTokenCorpus",
}


def _stable_hash(value: Any) -> str:
    encoded = json.dumps(_json_ready(value), ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def _read_json_file(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def _hash_port_value(port_type: str, value: Any) -> str:
    if port_type in CORPUS_PORT_TYPES and isinstance(value, list):
        # Keep arbitrary metadata (including plugin fields) in the digest. Derived
        # fields from an earlier run do not belong to the input of earlier stages.
        fields = ["clean_text", "normalized_text", "tokens", "phrase_hits", "filtered_tokens"]
        available = {"CleanCorpus": 1, "NormalizedCorpus": 2, "TokenCorpus": 4, "FilteredTokenCorpus": 5}
        exclude = set(fields[available.get(port_type, 0):])
        if exclude:
            value = [
                {k: v for k, v in row.items() if k not in exclude} if isinstance(row, dict) else row
                for row in value
            ]
    encoded = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def _cache_payload_path(project_dir: Path, node_id: str, cache_key: str) -> Path:
    part = node_id if re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", node_id) else _stable_hash(node_id)
    if not re.fullmatch(r"[0-9a-f]{64}", cache_key):
        raise ValueError("无效的节点缓存编号")
    return project_dir / "cache" / "nodes" / part / f"{cache_key}.pkl"


class _DataOnlyCacheReader(pickle.Unpickler):
    def find_class(self, module: str, name: str) -> Any:
        raise pickle.UnpicklingError("仅允许读取数据缓存")


def _write_cache_payload(project_dir: Path, node_id: str, cache_key: str, outputs: dict[str, Any], output_hashes: dict[str, str]) -> str:
    cache_path = _cache_payload_path(project_dir, node_id, cache_key)
    payload = {
        "node_id": node_id,
        "cache_key": cache_key,
        "created_at": utc_now_iso(),
        "outputs": outputs,
        "output_hashes": output_hashes,
    }
    cache_path.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(dir=cache_path.parent, delete=False) as handle:
        temp = Path(handle.name)
        try:
            pickle.dump(payload, handle, protocol=pickle.HIGHEST_PROTOCOL)
        except Exception:
            handle.close()
            temp.unlink(missing_ok=True)
            raise
    try:
        temp.replace(cache_path)
    finally:
        temp.unlink(missing_ok=True)
    return str(cache_path)


def _read_cache_payload(project_dir: Path, node_id: str, cache_key: str) -> tuple[dict[str, Any], dict[str, str], str] | None:
    cache_path = _cache_payload_path(project_dir, node_id, cache_key)
    try:
        if cache_path.is_file():
            with cache_path.open("rb") as handle:
                payload = _DataOnlyCacheReader(handle).load()
        elif cache_path.with_suffix(".json").is_file():
            cache_path = cache_path.with_suffix(".json")
            payload = _read_json_file(cache_path)
        else:
            cache_path = cache_path.with_suffix(".json.gz")
            if not cache_path.is_file():
                return None
            with gzip.open(cache_path, "rt", encoding="utf-8") as handle:
                payload = json.load(handle)
    except (OSError, EOFError, ValueError, pickle.UnpicklingError, OverflowError, TypeError):
        # Interrupted writes and obsolete data are ordinary cache misses.
        return None
    if not isinstance(payload, dict) or payload.get("node_id") != node_id or payload.get("cache_key") != cache_key:
        return None
    outputs, output_hashes = payload.get("outputs"), payload.get("output_hashes")
    if not isinstance(outputs, dict) or not isinstance(output_hashes, dict) or outputs.keys() != output_hashes.keys():
        return None
    return outputs, {str(key): str(value) for key, value in output_hashes.items()}, str(cache_path)


def _node_cache_enabled(node: dict[str, Any], definition: dict[str, Any]) -> bool:
    runtime = definition.get("runtime") if isinstance(definition.get("runtime"), dict) else {}
    if not bool(runtime.get("cacheable", False)):
        return False
    runtime_meta = node.get("runtime_meta") if isinstance(node.get("runtime_meta"), dict) else {}
    cache_override = runtime_meta.get("cache_enabled")
    if cache_override is None:
        return True
    return bool(cache_override)


def _node_cache_key(
    scope: dict[str, Any],
    node: dict[str, Any],
    executor_id: str,
    input_hashes: dict[str, Any],
) -> str:
    payload = {
        # Version six isolates protected phrase spans from subsequent rules.
        "epoch": 6,
        "scope": scope,
        "node_id": node.get("node_id"),
        "node_type": node.get("node_type"),
        "node_impl_version": ((node.get("runtime_meta") or {}).get("node_impl_version")),
        "executor_id": executor_id,
        "config": node.get("config") or {},
        "inputs": input_hashes,
    }
    return _stable_hash(payload)
