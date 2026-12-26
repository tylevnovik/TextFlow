from __future__ import annotations

import os
import random
import threading
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import pytest
from scipy.sparse import csr_matrix

from app import analysis
from app.analysis.keywords import TfidfAnalysisBundle
from app.analysis.topics import similarity_rows_from_pairs
from app.workflow.nodes import _support, similarity_analysis
from app.workflow.runtime.context import WorkflowExecutionContext
from app.workflow.runtime.kernels import UnsupportedProjection, load_kernel, project_similarity


def native():
    kernel, reason = load_kernel()
    if kernel and hasattr(kernel, "csr_top_pairs"):
        return kernel
    if os.getenv("TEXTFLOW_REQUIRE_KERNEL") == "1":
        pytest.fail(reason or "Update the native extension")
    pytest.skip(reason or "Build the native extension")


def context(tmp_path):
    return WorkflowExecutionContext(project_dir=tmp_path, manifest={}, workflow_definition={},
                                    runtime_profile={}, full_corpus=[], logs=[], warnings=[], errors=[], run_id="t")


def dense_reference(corpus, bundle, params):
    ids = bundle.doc_ids
    matrix = (bundle.matrix @ bundle.matrix.T).toarray()
    pairs = [(i, j, round(float(matrix[i, j]), 6)) for i in range(len(ids))
             for j in range(i + 1, len(ids)) if matrix[i, j] >= params["min_similarity"]]
    pairs.sort(key=lambda pair: (-pair[2], ids[pair[0]], ids[pair[1]]))
    limit = params["similarity_top_k"]
    return similarity_rows_from_pairs(corpus, ids, pairs[:limit] if limit > 0 else pairs)


def fixture(count, seed=10):
    rng = random.Random(seed)
    return [{"doc_id": f"d-{count-i}", "title": f"文档 {i}", "year": 2023 if i % 3 else None,
             "institution": f"城市 {i % 3}",
             "filtered_tokens": [f"term_{rng.randrange(100)}" for _ in range(rng.randrange(27))] if i else []}
            for i in range(count)]


@pytest.mark.parametrize("min_score,limit", [(0, 200), (0.1, 3), (0.005, 888), (1, 1), (0.12, 99999)])
@pytest.mark.parametrize("features", ["all", 13])
def test_identical_to_full_multiplication(min_score, limit, features):
    corpus = fixture(103)
    params = {"min_similarity": min_score, "similarity_top_k": limit, "feature_term_count": features}
    _, bundle = analysis.tfidf_feature_bundle(corpus, params)
    expected = dense_reference(corpus, bundle, params)
    assert analysis.document_similarity_rows(corpus, bundle, params) == expected
    assert project_similarity(native(), corpus, bundle, params) == expected


def test_zeroes_unsorted_ids_threshold_and_unbounded_fallback():
    corpus = [{"doc_id": k, "title": k} for k in ("c", "a", "b", "e", "d")]
    matrix = csr_matrix([[1.], [0.4999999], [0.5000002], [0.0000025], [0.]])
    bundle = TfidfAnalysisBundle([row["doc_id"] for row in corpus], ["x"], matrix)
    for cap in (-1, 9):
        for cutoff in (0, 0.5):
            params = {"min_similarity": cutoff, "similarity_top_k": cap}
            expected = dense_reference(corpus, bundle, params)
            assert analysis.document_similarity_rows(corpus, bundle, params) == expected
            if cap > 0:
                assert project_similarity(native(), corpus, bundle, params) == expected
            else:
                with pytest.raises(UnsupportedProjection):
                    project_similarity(native(), corpus, bundle, params)


def test_malformed_and_float32_use_compatible_path():
    module = native()
    with pytest.raises(ValueError):
        module.csr_top_pairs(["a"], b"x", b"", b"", 0.1, 1)
    matrix = csr_matrix([[1], [0]], dtype=np.float32)
    bundle = TfidfAnalysisBundle(["a", "b"], ["x"], matrix)
    with pytest.raises(UnsupportedProjection):
        project_similarity(module, [], bundle, {})


def test_node_selects_native_or_independent_result(tmp_path):
    native()
    ctx = context(tmp_path)
    node = {"node_id": "similarity", "node_type": "similarity_analysis", "config": {"min_similarity": 0.02}}
    result = []
    for mode, expected in [("auto", "rust"), ("reference", "python")]:
        ctx.execution_plan = {"mode": mode}
        result.append(similarity_analysis.execute_node(ctx, node, {"token_corpus_in": fixture(120)}))
        assert ctx.execution_plan["algorithms"]["similarity"]["backend"] == expected
    assert result[0] and result[0] == result[1]


def test_different_branches_and_feature_limits_do_not_share_results(tmp_path, monkeypatch):
    ctx = context(tmp_path)
    corpus = [{"doc_id": "d", "title": "sample", "filtered_tokens": ["data", "cloud"]}]
    def emitted(items, params, bundle, **_):
        return list(bundle.terms)
    monkeypatch.setattr(analysis, "extract_keyword_rows", emitted)
    def keywords(count):
        return _support._keyword_payload(ctx, {}, corpus, {"feature_term_count": count})["keyword_rows"]
    assert sorted(keywords(2)) == ["cloud", "data"]
    assert len(keywords(1)) == 1
    corpus[0]["filtered_tokens"] = ["river", "lake"]
    assert sorted(keywords(2)) == ["lake", "river"]
    assert _support._token_frame(ctx, corpus)["title"].unique().tolist() == ["sample"]
    corpus[0]["title"] = "revised"
    assert _support._token_frame(ctx, corpus)["title"].unique().tolist() == ["revised"]


def test_one_tfidf_producer_per_input_with_concurrent_waiters_and_failed_retries(tmp_path, monkeypatch):
    ctx = context(tmp_path)
    calls = []
    corpus = fixture(75)
    barrier = threading.Barrier(5)
    original = analysis.tfidf_feature_bundle
    def counter(data, params):
        calls.append(len(data))
        return original(data, params)
    monkeypatch.setattr(analysis, "tfidf_feature_bundle", counter)
    def request(_):
        barrier.wait(timeout=10)
        return _support._feature_term_payload(ctx, corpus)["tfidf_bundle"]
    with ThreadPoolExecutor(max_workers=5) as pool:
        values = list(pool.map(request, range(5)))
    assert len(calls) == 1 and all(bundle is values[0] for bundle in values)
    assert ctx.execution_plan["shared_inputs"]["tfidf"] == 4
    with pytest.raises(ZeroDivisionError):
        ctx.compute_once("test", 1, lambda: 1 / 0)
    assert ctx.compute_once("test", 1, lambda: 17) == 17
    ctx.execution_plan = {"mode": "reference"}
    assert ctx.compute_once("test", 1, lambda: 18) == 18
