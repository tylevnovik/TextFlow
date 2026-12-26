from types import SimpleNamespace

import pytest

from app.analysis import keywords
from app.workflow.nodes import keyword_extraction, _support


def test_keyword_method_preserves_historical_defaults_and_respects_pins(monkeypatch):
    monkeypatch.setattr(keywords, "yake_keyword_rows", lambda *a: ["yake"])
    monkeypatch.setattr(keywords, "tfidf_keyword_rows", lambda *a: ["tfidf"])
    corpus = [{"filtered_tokens": ["word"]}]
    bundle = SimpleNamespace(empty=False)
    for cfg in ({}, {"keyword_method": "engine"}, {"keyword_method": "auto"}):
        assert keywords.extract_keyword_rows(corpus, cfg, bundle) == ["yake"]
        assert keywords.extract_keyword_rows(corpus * 2000, cfg, bundle) == ["tfidf"]
        assert keywords.extract_keyword_rows([{"filtered_tokens": ["word"] * 150000}], cfg, bundle) == ["tfidf"]
    assert keywords.extract_keyword_rows(corpus, {"keyword_method": "tfidf"}, bundle) == ["tfidf"]
    assert keywords.extract_keyword_rows(corpus * 2000, {"keyword_method": "yake"}, bundle) == ["yake"]
    with pytest.raises(ValueError):
        keywords.extract_keyword_rows(corpus, {"keyword_method": "unknown"}, bundle)


def test_keyword_method_participates_in_shared_result_key(monkeypatch):
    values = {}

    def once(group, key, factory):
        if (group, key) not in values:
            values[(group, key)] = factory()
        return values[(group, key)]

    ctx = SimpleNamespace(runtime_profile={}, compute_once=once)
    corpus = [{"doc_id": "1", "filtered_tokens": ["science", "data"]}]
    monkeypatch.setattr(keywords, "yake_keyword_rows", lambda *a: ["yake"])
    for method in ("tfidf", "yake", "tfidf"):
        rows = _support._keyword_payload(ctx, {}, corpus, {"keyword_method": method})["keyword_rows"]
        assert rows and (rows == ["yake"]) == (method == "yake")
    params = keyword_extraction.node_definition()["params"]
    choice = next(p for p in params if p["param_id"] == "keyword_method")
    assert choice["default_value"] == "engine"
    assert {opt["value"] for opt in choice["options"]} == {"tfidf", "auto", "engine", "yake"}
