"""A per-project, content-addressed PNG cache. Runs always own independent copies."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import Any, Callable

import matplotlib
import PIL
import wordcloud


def _chart_digest(name: str, inputs: tuple[Any, ...], config: dict[str, Any], font: str | None) -> str:
    face = None
    if font:
        stat = Path(font).stat()
        face = font, stat.st_size, stat.st_mtime_ns
    key = [2, name, inputs, config, face, matplotlib.__version__, PIL.__version__, wordcloud.__version__]
    return hashlib.sha256(json.dumps(key, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()


def render_chart(
    root: Path, output: Path, renderer: Callable[..., None], inputs: tuple[Any, ...],
    config: dict[str, Any], font: str | None, *, reuse: bool,
) -> bool:
    if not reuse:
        renderer(*inputs, output, config)
        return False
    try:
        key = _chart_digest(output.name, inputs, config, font)
    except (OSError, TypeError, ValueError):
        renderer(*inputs, output, config)
        return False
    cache = root / "cache" / "charts" / f"{key}.bin"
    try:
        if cache.is_file() and 40 < cache.stat().st_size < 64 * 1024 * 1024:
            with cache.open("rb") as handle:
                digest, image = handle.read(32), handle.read()
            if image.startswith(b"\x89PNG\r\n\x1a\n") and hashlib.sha256(image).digest() == digest:
                output.write_bytes(image)
                return True
    except OSError:
        pass
    renderer(*inputs, output, config)
    if not output.is_file():
        return False
    try:
        image = output.read_bytes()
        cache.parent.mkdir(parents=True, exist_ok=True)
        with NamedTemporaryFile(dir=cache.parent, delete=False) as handle:
            temp = Path(handle.name)
            handle.write(hashlib.sha256(image).digest())
            handle.write(image)
        try:
            temp.replace(cache)
        finally:
            temp.unlink(missing_ok=True)
    except OSError:
        # A read-only cache must not prevent a valid export.
        pass
    return False
