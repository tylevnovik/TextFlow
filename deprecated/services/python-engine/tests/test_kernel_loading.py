"""Loading a development kernel must leave the build output replaceable."""
import sys
from concurrent.futures import ThreadPoolExecutor

from app.workflow.runtime import kernels


def test_development_copy_keeps_live_bytes_stable_across_builds(tmp_path):
    lib = tmp_path / "release" / "textflow_kernels.dll"
    assert kernels._development_copy(lib) == lib and not lib.exists()
    lib.parent.mkdir()
    lib.write_bytes(b"first")
    with ThreadPoolExecutor(max_workers=6) as pool:
        paths = list(pool.map(kernels._development_copy, [lib] * 18))
    old = paths[0]
    assert old != lib and old.suffix == ".pyd" and set(paths) == {old}
    assert old.read_bytes() == b"first"
    lib.write_bytes(b"new")
    latest = kernels._development_copy(lib)
    assert latest != old and latest.read_bytes() == b"new" and old.read_bytes() == b"first"
    latest.write_bytes(b"stale")
    assert kernels._development_copy(lib).read_bytes() == b"new"


def test_packaged_engine_loads_only_the_bundle(tmp_path, monkeypatch):
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    monkeypatch.setattr(sys, "_MEIPASS", str(tmp_path), raising=False)
    extension = ".pyd" if sys.platform == "win32" else ".so"
    assert kernels._library_path() == tmp_path / f"textflow_kernels{extension}"
    assert list(tmp_path.iterdir()) == []
