from __future__ import annotations

from typing import Any

from ._common import analysis_passthrough_compiler, enum_param, number_param, port, runtime, string_param, field, graph, slot, ui
from ._support import (
    _analysis_ops,
    _analysis_params,
    _feature_term_payload,
    _report_node_progress,
    _scoped_corpus_from_inputs,
)


def node_definition(runtime_profile: dict[str, Any] | None = None) -> dict[str, Any]:
    analysis = (runtime_profile or {}).get("analysis") or {}
    return {
        "type": "similarity_analysis",
        "title": "相似度计算",
        "category": "analysis",
        "description": "基于词项表示计算文档间相似度，输出可审计的文档对得分。",
        "inputs": [
            port("token_corpus_in", "FilteredTokenCorpus", "分析词项")
        ],
        "outputs": [
            port("similarity_table", "AnyTable", "相似度表", result_bundle_key="similarity_table")
        ],
        "params": [
            enum_param("similarity_method", "相似度算法", analysis.get("similarity_method", "cosine"), [
                ("cosine", "Cosine"),
            ]),
            number_param("min_similarity", "最小相似度", float(analysis.get("min_similarity", 0.2))),
            number_param("similarity_top_k", "最多文档对", int(analysis.get("similarity_top_k", 200))),
            string_param("feature_term_count", "特征词数量", str(analysis.get("feature_term_count", "1000"))),
        ],
        "runtime": runtime(
            "analysis",
            "analysis.similarity",
            cacheable=True,
            previewable=True,
            parallel_safe=True,
        ),
        "graph": graph((340, 230), (4080, 40), toolbox_order=350),
        "ui": ui(
            [
                field("select", "similarity_method", "相似度算法"),
                field("number", "min_similarity", "最小相似度", step=1),
                field("number", "similarity_top_k", "最多文档对", step=1),
                field("text", "feature_term_count", "特征词数量"),
            ],
        ),
    }


def compile_node(context: Any, node: dict[str, Any]) -> None:
    analysis_passthrough_compiler(context, node)


def execute_node(context: Any, node: dict[str, Any], inputs: dict[str, Any]) -> dict[str, Any]:
    analysis_ops = _analysis_ops()
    corpus = _scoped_corpus_from_inputs(context, inputs)
    params = node.get("config") if isinstance(node.get("config"), dict) else {}
    analysis_params = _analysis_params(
        context,
        {
            "feature_term_count": params.get("feature_term_count"),
            "similarity_method": params.get("similarity_method"),
            "min_similarity": params.get("min_similarity"),
            "similarity_top_k": params.get("similarity_top_k"),
        },
    )
    _report_node_progress(context, node, 0.2, "相似度计算：准备 TF-IDF 特征")
    payload = _feature_term_payload(
        context,
        corpus,
        {"feature_term_count": analysis_params.get("feature_term_count")},
    )
    _report_node_progress(context, node, 0.62, "相似度计算：TF-IDF 特征已生成")
    from ...analysis.topics import document_similarity_rows
    from ..runtime.kernels import UnsupportedProjection, load_kernel, project_similarity

    bundle = payload["tfidf_bundle"]
    rows, reason = None, ""
    if (getattr(context, "execution_plan", {}).get("mode") == "auto" and not bundle.empty
            and analysis_ops.document_similarity_rows is document_similarity_rows):
        kernel, reason = load_kernel()
        if kernel is not None:
            try:
                rows = project_similarity(kernel, corpus, bundle, analysis_params)
            except UnsupportedProjection as exc:
                reason = str(exc)
            except (ValueError, TypeError, OverflowError, RuntimeError) as exc:
                reason = f"稀疏统计不适用 ({type(exc).__name__})"
    if rows is None:
        rows = analysis_ops.document_similarity_rows(corpus, bundle, analysis_params)
        if hasattr(context, "record_algorithm"):
            context.record_algorithm(node, "python", "分块文档相似度", reason)
    else:
        context.record_algorithm(node, "rust", "倒排索引与有界候选堆")
    _report_node_progress(context, node, 0.92, f"相似度计算：输出 {len(rows)} 个文档对")
    return {"similarity_table": rows}


def register_nodes(builder: Any, runtime_profile: dict[str, Any] | None = None) -> None:
    builder.register_node(
        node_definition(runtime_profile),
        compiler=compile_node,
        executor=execute_node,
    )
