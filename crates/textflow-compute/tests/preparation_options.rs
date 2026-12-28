//! Public request and replay behavior of the optional preprocessing settings.
use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Options, Report, analyze};

fn run(documents: Value, options: Value) -> Result<Report> {
    let mut input = json!({"documents": documents, "options": options});
    input["options"]["include_tokens"] = true.into();
    analyze(serde_json::from_value(input)?)
}

fn ids(documents: &Value, steps: Value) -> Result<Vec<String>> {
    let report = run(documents.clone(), json!({"corpus_stages":steps}))?;
    Ok(report
        .tables
        .filtered_documents
        .into_iter()
        .map(|doc| doc.doc_id.to_string())
        .collect())
}

#[test]
fn deduplication_and_sampling_retain_original_document_order() -> Result<()> {
    let docs = json!([
        {"doc_id":"a","raw_text":"中国","title":"A"},
        {"doc_id":"b","raw_text":"first","title":"B"},
        {"doc_id":"c","raw_text":"abc","title":"A"},
        {"doc_id":"d","raw_text":"other","title":"B"},
        {"doc_id":"e","raw_text":"x","title":"A"},
        {"doc_id":"f","raw_text":"end","title":"C"}
    ]);
    for (strategy, expected) in [
        ("keep_first", ["a", "b", "f"]),
        ("keep_last", ["d", "e", "f"]),
        // The 3-character Latin text beats 2 Han characters. Equal lengths
        // keep the original B even though the second B occurs after c.
        ("longest_text", ["b", "c", "f"]),
    ] {
        let steps = json!([{"step":"deduplicate_documents","config":{
            "dedupe_keys_text":"title","strategy":strategy
        }}]);
        assert_eq!(ids(&docs, steps)?, expected);
    }
    for (mode, expected) in [
        ("first", ["a", "b"]),
        ("last", ["e", "f"]),
        ("systematic", ["b", "e"]),
    ] {
        let steps = json!([{"step":"sample_corpus","config":{"sample_mode":mode,"sample_size":2}}]);
        assert_eq!(ids(&docs, steps)?, expected);
    }
    assert!(
        ids(
            &docs,
            json!([{"step":"sample_corpus","config":{"sample_mode":"unknown"}}])
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn metadata_comparisons_use_the_first_value_and_skip_non_numbers() -> Result<()> {
    let docs = json!([
        {"doc_id":"a","raw_text":"alpha","metadata":{"rating":"2"}},
        {"doc_id":"b","raw_text":"beta","metadata":{"rating":10}},
        {"doc_id":"c","raw_text":"gamma","metadata":{"rating":"unknown"}},
        {"doc_id":"d","raw_text":"delta","metadata":{"rating":12}}
    ]);
    for (operator, expected) in [
        ("gt", vec!["d"]),
        ("gte", vec!["b", "d"]),
        ("lt", vec!["a"]),
        ("lte", vec!["a", "b"]),
        ("neq", vec!["a", "c", "d"]),
    ] {
        let steps = json!([{"step":"filter_by_metadata","config":{
            "field":"rating","operator":operator,"values_text":"10,2"
        }}]);
        assert_eq!(ids(&docs, steps)?, expected);
    }
    let invalid = ids(
        &docs,
        json!([{"step":"filter_by_metadata","config":{
            "field":"rating","operator":"gt","values_text":"not a number"
        }}]),
    );
    assert!(invalid.is_err_and(|e| e.to_string().contains("数字")));
    Ok(())
}

#[test]
fn split_assignments_follow_input_or_publication_order_with_missing_years_last() -> Result<()> {
    let docs = json!([
        {"doc_id":"a","raw_text":"alpha","year":2023},
        {"doc_id":"b","raw_text":"beta"},
        {"doc_id":"c","raw_text":"gamma","year":2021},
        {"doc_id":"d","raw_text":"delta","year":2021}
    ]);
    for (strategy, expected) in [
        ("ordered", ["one", "two", "two", "three"]),
        ("chronological", ["two", "three", "one", "two"]),
    ] {
        let options = json!({"corpus_graph":{
            "root":"source",
            "stages":[{"id":"split","inputs":[{"node":"source"}],
                "action":{"step":"split_corpus","config":{
                    "split_strategy":strategy, "splits_text":"one:1\ntwo:2\nthree:1"
                }}
            }],
            "output":{"node":"source"}
        }});
        let report = run(docs.clone(), options)?;
        let rows = report.tables.view("split_assignments", 4)?.1;
        assert_eq!(
            rows.iter()
                .map(|row| row["split_name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
    Ok(())
}

#[test]
fn different_chinese_tokenizers_keep_protected_phrases_and_english_case() -> Result<()> {
    for (backend, expected) in [
        (
            "jieba_exact",
            vec!["中国", "Project", "Name", "cloud_service"],
        ),
        (
            "character",
            vec!["中", "国", "Project", "Name", "cloud_service"],
        ),
    ] {
        let query = json!({
            "documents":[{"doc_id":"a","raw_text":"中国 ProjectName 云服务"}],
            "rules":[{"kind":"phrase_lexicon","source":"云服务","target":"cloud_service"}],
            "options":{"tokenizer_backend":backend,"min_token_length":1,
                "include_tokens":true,"preserve_english_case":true,"lowercase_english":false}
        });
        let report = analyze(serde_json::from_value(query)?)?;
        assert_eq!(
            report.tables.filtered_documents[0].filtered_tokens,
            expected
        );
    }
    Ok(())
}

#[test]
fn filtering_counts_documents_separately_from_tokens_and_validates_limits() -> Result<()> {
    let docs = json!([
        {"doc_id":"a","raw_text":"alpha beta beta beta"},
        {"doc_id":"b","raw_text":"alpha"}
    ]);
    let count = run(docs.clone(), json!({"min_term_frequency":2}))?;
    assert_eq!(count.token_count, 5);
    let separate = run(docs.clone(), json!({"min_document_frequency":2}))?;
    assert_eq!(separate.token_count, 2);
    let short = run(docs.clone(), json!({"max_token_length":4}))?;
    assert_eq!(
        short.tables.filtered_documents[0].filtered_tokens,
        ["beta", "beta", "beta"]
    );
    assert!(run(docs.clone(), json!({"min_document_frequency":0})).is_err());
    assert!(run(docs, json!({"min_token_length":5,"max_token_length":4})).is_err());
    Ok(())
}

#[test]
fn default_preparation_remains_wire_compatible_and_explicit_focus_must_match() -> Result<()> {
    let old = serde_json::to_value(Options::default())?;
    for field in [
        "tokenizer_backend",
        "normalization_order",
        "preserve_english_case",
        "strip_control_chars",
        "max_token_length",
        "min_document_frequency",
    ] {
        assert!(
            old.get(field).is_none(),
            "{field} changed the original request digest"
        );
    }
    let docs = json!([{"doc_id":"a","raw_text":"alpha beta"}]);
    let mut settings =
        json!({"keywords":true,"focus":{"from":"keywords","term_source":"feature_terms"}});
    assert!(run(docs.clone(), settings.clone()).is_err_and(|e| e.to_string().contains("来源")));
    settings["focus"]["term_source"] = "keywords".into();
    settings["focus"]["term_field"] = "keyword".into();
    run(docs, settings)?;
    Ok(())
}
