"""Optional in-process Rust kernels. Import only from a known build or bundle."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import math
import sys
import tempfile
from functools import lru_cache
from hashlib import sha256
from pathlib import Path
from types import ModuleType
from typing import Any

from ... import analysis
from ...analysis import statistics
from ..nodes import cooccurrence_analysis, frequency_statistics, term_document_analysis, term_year_analysis


# Entry point *identities* matter. A custom executor or injected analysis
# function must still run under its original scheduling and tracing semantics.
_PROJECTIONS = {
    "frequency_statistics": (frequency_statistics.execute_node, "frequency_table", statistics.frequency_table),
    "term_document_analysis": (term_document_analysis.execute_node, "term_document_table", statistics.term_document_table),
    "term_year_analysis": (term_year_analysis.execute_node, "term_year_table", statistics.term_year_table),
    "cooccurrence_analysis": (cooccurrence_analysis.execute_node, "cooccurrence_table", statistics.cooccurrence_table),
}
_EXPLODE = statistics.explode_tokens


def supported_executor(node_type: str, executor: Any) -> bool:
    spec = _PROJECTIONS.get(node_type)
    return bool(
        spec and spec[0] is executor and getattr(analysis, spec[1], None) is spec[2]
        and analysis.explode_tokens is _EXPLODE
    )


def _development_copy(source: Path) -> Path:
    """The Windows loader locks imported DLLs. Never map a Cargo output."""
    if not source.is_file():
        return source
    data = source.read_bytes()
    root = source.parent.parent / "loaded" / sha256(data).hexdigest()
    dest = root / "textflow_kernels.pyd"
    if dest.is_file() and dest.read_bytes() == data:
        return dest
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as scratch:
        staged = Path(scratch) / dest.name
        staged.write_bytes(data)
        try:
            staged.replace(dest)
        except OSError:
            # Another test worker may have published and loaded the same file.
            if not dest.is_file() or dest.read_bytes() != data:
                raise
    return dest


def _library_path() -> Path:
    if getattr(sys, "frozen", False):
        return Path(sys._MEIPASS) / ("textflow_kernels.pyd" if sys.platform == "win32" else "textflow_kernels.so")
    target = Path(__file__).resolve().parents[5] / "target"
    if sys.platform == "win32":
        return _development_copy(target / "python-kernels" / "release" / "textflow_kernels.dll")
    library = "libtextflow_kernels.dylib" if sys.platform == "darwin" else "libtextflow_kernels.so"
    return target / "release" / library


@lru_cache(maxsize=1)
def load_kernel() -> tuple[ModuleType | None, str]:
    try:
        path = _library_path()
        if not path.is_file():
            return None, "未安装 Rust 统计模块"
        loader = importlib.machinery.ExtensionFileLoader("textflow_kernels", str(path))
        spec = importlib.util.spec_from_file_location(loader.name, path, loader=loader)
        if spec is None:
            return None, "无法识别 Rust 统计模块"
        module = importlib.util.module_from_spec(spec)
        loader.exec_module(module)
        if getattr(module, "ABI_VERSION", None) != 1:
            return None, "Rust 统计模块接口版本不匹配"
        return module, ""
    except (ImportError, OSError, RuntimeError, ValueError) as error:
        return None, f"无法载入 Rust 统计模块 ({type(error).__name__})"


class UnsupportedProjection(ValueError):
    """The reference executor can handle more metadata shapes than the kernel."""


def project_similarity(kernel: ModuleType, corpus: list[dict], bundle: Any, params: dict) -> list[dict]:
    from ...analysis.topics import similarity_rows_from_pairs

    matrix = bundle.matrix
    k = int(params.get("similarity_top_k", 200) or 200)
    threshold = float(params.get("min_similarity", 0.2) or 0.0)
    if k <= 0 or not math.isfinite(threshold):
        raise UnsupportedProjection("完整文档对或非标准阈值使用分块计算")
    if (getattr(matrix, "format", None) != "csr" or matrix.dtype.name != "float64" or
            matrix.shape[0] != len(bundle.doc_ids) or matrix.shape[1] >= 2**32 or
            matrix.nnz >= 2**32 or not hasattr(kernel, "csr_top_pairs")):
        raise UnsupportedProjection("特征矩阵格式或扩展版本需要分块计算")
    # bytes are immutable across the detached extension call. CSR storage order
    # is intentionally preserved, even when selected TF-IDF columns are unsorted.
    pairs = kernel.csr_top_pairs(
        bundle.doc_ids, matrix.indptr.astype("<u4", copy=False).tobytes(),
        matrix.indices.astype("<u4", copy=False).tobytes(),
        matrix.data.astype("<f8", copy=False).tobytes(), threshold, k,
    )
    return similarity_rows_from_pairs(corpus, bundle.doc_ids, pairs)


def project_tables(kernel: ModuleType, corpus: list[dict[str, Any]], configs: dict[str, dict[str, Any]]) -> dict[str, dict[str, Any]]:
    docs = []
    seen = set()
    for row in corpus:
        if not isinstance(row, dict):
            raise UnsupportedProjection("语料类型不兼容")
        doc_id, year, tokens = row.get("doc_id"), row.get("year"), row.get("filtered_tokens")
        if not isinstance(doc_id, str) or doc_id in seen:
            raise UnsupportedProjection("文档编号缺失、重复或类型不兼容")
        if year is not None and (type(year) is not int or abs(year) >= 2**53):
            raise UnsupportedProjection("年份字段需要通用计算")
        if not isinstance(tokens, list) or "title" not in row:
            raise UnsupportedProjection("词项或标题字段需要通用计算")
        if any(row.get(k) is not None and not isinstance(row[k], str) for k in ("title", "source")):
            raise UnsupportedProjection("元数据字段需要通用计算")
        seen.add(doc_id)
        docs.append((doc_id, year, tokens))

    cooc = configs.get("cooccurrence_analysis")
    window = None
    if cooc is not None:
        window = int(cooc.get("cooccurrence_window", 5) or 5), int(cooc.get("min_cooccurrence", 2) or 2)
        if window[0] < 1 or window[1] < 0:
            raise UnsupportedProjection("共现窗口参数需要通用计算")

    freq, documents, years, pairs = kernel.aggregate(
        docs, "frequency_statistics" in configs, "term_document_analysis" in configs,
        "term_year_analysis" in configs, window,
    )
    total = sum(row[1] for row in freq)
    table_rows = {
        "frequency_table": [
            {"term": term, "tf": tf, "df": df, "first_year": first if first is not None else "",
             "last_year": last if last is not None else "", "ratio": tf / total,
             "word_length": len(term), "avg_per_doc": tf / df}
            for term, tf, df, first, last in freq
        ],
        "term_document_table": [
            {"term": term, "doc_id": docs[i][0], "title": corpus[i]["title"] or "",
             "year": docs[i][1] if docs[i][1] is not None else "", "source": corpus[i].get("source") or "",
             "term_count_in_doc": count}
            for term, i, count in documents
        ],
        "term_year_table": [
            {"term": term, "year": year, "tf_in_year": tf, "df_in_year": df, "ratio_in_year": tf / size}
            for term, year, tf, df, size in years
        ],
        "cooccurrence_table": [
            {"term_a": a, "term_b": b, "cooccurrence_count": count, "score": round(math.log(count + 1), 4)}
            for a, b, count in pairs
        ],
    }
    return {
        node_type: {spec[1]: table_rows[spec[1]]}
        for node_type, spec in _PROJECTIONS.items() if node_type in configs
    }
