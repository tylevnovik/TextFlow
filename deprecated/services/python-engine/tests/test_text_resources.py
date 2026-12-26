from app.analysis.text import TextResources, apply_dictionary, apply_normalization, tokenize_text
from app.workflow.experiments import run_experiment_matrix


def _dictionary():
    kinds = ("custom_lexicon", "phrase_lexicon", "standard_terms", "synonym_map", "near_synonym_map",
             "stopwords", "regex_rules", "exclusion_terms")
    return {"version": "2.0.0", "sheets": {k: {"entries": []} for k in kinds}}


def test_project_vocabulary_isolation_in_a_persistent_worker():
    first, second = _dictionary(), _dictionary()
    word = "文本流星河教学实验台"
    first["sheets"]["custom_lexicon"]["entries"] = [{"source": word}]
    first_vocab = TextResources(first, {})
    assert word in tokenize_text(word, first, {}, resources=first_vocab)[0]
    assert first_vocab.tokenizer.FREQ[word] > 0
    other = TextResources(second, {})
    assert word not in other.tokenizer.FREQ
    assert word not in tokenize_text(word, second, {}, resources=other)[0]
    assert word in tokenize_text(word, first, {}, resources=first_vocab)[0]


def test_same_version_rule_edits_recompile_and_record_actual_hits():
    dictionary = _dictionary()
    rules = dictionary["sheets"]["regex_rules"]["entries"]
    rules.append({"id": "regex", "source": "x+", "target": "y"})
    text, audit = apply_normalization("x xx xxx", dictionary, {})
    assert text == "y y y" and audit[0]["occurrences"] == 3 and audit[0]["rule_entry_id"] == "regex"
    rules[0]["target"] = None
    assert apply_normalization("x abc", dictionary, {})[0] == "abc"
    phrases = dictionary["sheets"]["phrase_lexicon"]["entries"]
    phrases.append({"source": "rare earth", "target": "first"})
    tokens, _ = tokenize_text("phrase_marker_0 rare earth", dictionary, {})
    assert tokens == ["phrase_marker_0", "first"]
    phrases[0]["target"] = "second"
    assert tokenize_text("rare earth", dictionary, {})[0] == ["second"]
    dictionary["sheets"]["synonym_map"]["entries"] = [{"id": "map", "source": "x", "target": "y"}]
    dictionary["sheets"]["stopwords"]["entries"] = [{"id": "stop", "source": "y"}]
    tokens, audit = apply_dictionary("d", ["X"], dictionary, {})
    assert tokens == []
    assert [a["rule_entry_id"] for a in audit] == ["map", "stop"]


def test_variants_are_independent_even_if_a_node_changes_the_source(monkeypatch, tmp_path):
    observed = []
    def fake_run(_, project, corpus, progress_callback=None, run_options=None):
        observed.append((len(corpus), run_options["execution_mode"]))
        corpus.clear()
        return project, corpus, {"run_id": f"r-{len(observed)}"}
    monkeypatch.setattr("app.workflow.experiments.run_project_workflow", fake_run)
    manifest = {
        "workflow_definitions": [{"workflow_id": "wf", "nodes": []}],
        "experiment_specs": [{"experiment_id": "exp", "name": "测试", "workflow_id": "wf", "variant_matrix": [
            {"label": "first", "node_overrides": {}}, {"label": "second", "node_overrides": {}}]}],
    }
    run_experiment_matrix(tmp_path, manifest, [{"doc_id": "a"}], "exp", execution_mode="reference")
    assert observed == [(1, "reference"), (1, "reference")]
