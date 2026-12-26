"""Multi-pattern filtering must preserve literal matching and policy order."""
import os
import random

import pytest

from app.analysis.text import TextResources, protect_phrases, tokenize_text
from app.workflow.nodes import tokenize
from app.workflow.runtime import kernels
from app.workflow.runtime.context import WorkflowExecutionContext


def dictionary(words):
    return {"sheets": {"phrase_lexicon": {"entries": [{"source": source, "target": target} for source, target in words]}}}


def index(resources):
    kernel, reason = kernels.load_kernel()
    if kernel and hasattr(kernel, "PhraseIndex"):
        return kernel.PhraseIndex([t for t, _ in resources.phrases])
    if os.getenv("TEXTFLOW_REQUIRE_KERNEL") == "1":
        pytest.fail(reason or "Rebuild the optional kernel")
    pytest.skip(reason or "Build the optional kernel")


@pytest.mark.parametrize("native", [False, True])
def test_no_later_rule_can_consume_a_protected_span(native):
    rules = dictionary([("rare earth", "mineral"), ("marker", "mark"), ("0", "zero"),
                        ("earth", "world"), ("ea", "x"), ("rare earth", "unreachable")])
    resources = TextResources(rules, {})
    if native:
        resources.phrase_index = index(resources)
    text = "RARE EARTH rare earth marker earth 0"
    assert tokenize_text(text, rules, {}, resources=resources) == (
        ["mineral", "mineral", "mark", "world", "zero"], ["mineral", "mark", "world", "zero"])


def test_overlap_priority_special_characters_and_randomized_equivalence():
    rules = dictionary([("AB", "short"), ("BCDE", "long"), ("BCDE", "tie"), ("iSk", "special"),
                        ("été", "summer"), ("锂电池", "battery"), ("锂电", "power"), ("C++", "cpp"), ("B.DE", "dot")])
    indexed, reference = TextResources(rules, {}), TextResources(rules, {})
    indexed.phrase_index = index(indexed)
    assert tokenize_text("abcde C++ ıſK ÉTÉ", rules, {}, resources=indexed) == (
        ["a", "long", "cpp", "special", "summer"], ["long", "special", "summer", "cpp"])
    rng = random.Random(341)
    for _ in range(64):
        text = "".join(rng.choices(["abcde", "bcde", "c++", "B.DE", "ıſK", "İSk", "ÉTÉ", "锂电池", "锂电", " ", "-"], k=18))
        assert protect_phrases(text, rules, True, indexed) == protect_phrases(text, rules, True, reference)
    assert protect_phrases("ABC", rules, False, indexed) == ("ABC", {}, [])


def test_matching_prefixes_must_verify_the_complete_literal():
    start = "verylong" * 30
    rules = dictionary([(start + "A", "first"), (start + "B", "second"), ("城市" * 30, "city")])
    indexed, reference = TextResources(rules, {}), TextResources(rules, {})
    indexed.phrase_index = index(indexed)
    for text in (start, start + "X", start.upper() + "B", "城市" * 29, "城市" * 31):
        assert protect_phrases(text, rules, True, indexed) == protect_phrases(text, rules, True, reference)


def test_compiled_node_uses_index_and_reference_or_unavailable_extension_does_not(tmp_path, monkeypatch):
    rules = dictionary([(f"term {i}", f"output_{i}") for i in range(115)])
    index(TextResources(rules, {}))

    def execute(mode):
        ctx = WorkflowExecutionContext(project_dir=tmp_path, manifest={"dictionary_set": rules}, workflow_definition={},
                                       runtime_profile={}, full_corpus=[], logs=[], warnings=[], errors=[], run_id="test")
        ctx.execution_plan["mode"] = mode
        rows = [{"doc_id": "d", "normalized_text": "TERM 102 and term 1"}]
        outputs = tokenize.execute_node(ctx, {"node_id": "a", "node_type": "tokenize"}, {"corpus_in": rows})
        assert "tokens" not in rows[0]
        return outputs["token_corpus"][0], ctx.execution_plan.get("algorithms", {})

    fast, algorithms = execute("auto")
    reference, ignored = execute("reference")
    assert fast == reference and fast["tokens"] == ["output_102", "and", "output_1"]
    assert algorithms["a"]["backend"] == "rust" and not ignored
    monkeypatch.setattr(kernels, "load_kernel", lambda: (None, "组件未安装"))
    fallback, notes = execute("auto")
    assert fallback == reference
    assert notes["a"]["backend"] == "python" and notes["a"]["reason"] == "组件未安装"
