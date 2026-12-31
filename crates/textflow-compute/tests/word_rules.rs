use serde_json::{Value, json};
use textflow_compute::{Report, analyze};

fn run(value: Value) -> Report {
    analyze(serde_json::from_value(value).unwrap()).unwrap()
}

#[test]
fn script_modes_keep_numbers_and_marked_phrases() {
    for (mode, want) in [
        ("auto", vec!["北京", "city", "2026", "Rust_语言"]),
        ("mixed", vec!["北京", "city", "2026", "Rust_语言"]),
        ("zh", vec!["北京", "2026", "Rust_语言"]),
        ("en", vec!["city", "2026", "Rust_语言"]),
    ] {
        let r = run(
            json!({"documents":[{"doc_id":"X","raw_text":"北京 City 2026 Rust 语言"}],
        "rules":[{"kind":"phrase_lexicon","source":"Rust 语言","target":"Rust_语言"}],
        "options":{"language_mode":mode,"include_tokens":true}}),
        );
        assert_eq!(
            r.tables.filtered_documents[0].filtered_tokens, want,
            "{mode}"
        );
    }
}

#[test]
fn order_changes_only_after_ngrams_are_formed() {
    let r = run(
        json!({"documents":[{"doc_id":"X","raw_text":"zip cat cat"}],
        "options":{"enable_ngrams":true,"keep_original_order":false,"include_tokens":true}}),
    );
    assert_eq!(
        r.tables.filtered_documents[0].filtered_tokens,
        ["cat", "cat", "cat_cat", "zip", "zip_cat"]
    );
}

#[test]
fn first_match_uses_earliest_mapping_and_stops_before_stopwords() {
    let mut input = json!({"stage":"tokens","documents":[{"doc_id":"a","tokens":["T","The","mask"]}],
    "rules":[
        {"kind":"standard_terms","id":"s1","source":"T","target":"one"},
        {"kind":"standard_terms","id":"s2","source":"T","target":"two"},
        {"kind":"stopwords","id":"other","source":"one"},
        {"kind":"stopwords","id":"other2","source":"two"},
        {"kind":"stopwords","id":"common","source":"the"},
        {"kind":"exclusion_terms","id":"exclusion","source":"mask"}
    ],"options":{"conflict_resolution":"first_match","include_tokens":true,"audit":true}});
    let first = run(input.clone());
    assert_eq!(first.tables.filtered_documents[0].filtered_tokens, ["one"]);
    assert_eq!(
        first
            .tables
            .audit_table
            .iter()
            .map(|r| r.rule_entry_id.as_str())
            .collect::<Vec<_>>(),
        ["s1", "common", "exclusion"]
    );
    input["options"]["conflict_resolution"] = "priority".into();
    let priority = run(input);
    assert_eq!(priority.token_count, 0);
    assert_eq!(
        priority
            .tables
            .audit_table
            .iter()
            .map(|r| r.rule_entry_id.as_str())
            .collect::<Vec<_>>(),
        ["s2", "other2", "common", "exclusion"]
    );
    assert_ne!(first.input_sha256, priority.input_sha256);
}

#[test]
fn mapping_precedence_and_stopwords_after_a_rewrite_are_independent() {
    let mut request = json!({"stage":"tokens","documents":[{"doc_id":"a","tokens":["Alpha","Beta","Gamma","Block"]}],
        "rules":[
          {"id":"first","kind":"standard_terms","source":"Alpha","target":"Beta"},
          {"id":"last","kind":"standard_terms","source":"Alpha","target":"Gamma"},
          {"id":"copy","kind":"standard_terms","source":"Alpha","target":"Beta"},
          {"id":"beta","kind":"stopwords","source":"Beta"},
          {"id":"gamma","kind":"stopwords","source":"Gamma"},
          {"id":"exclude","kind":"exclusion_terms","source":"Block"},
          {"id":"ignored","kind":"standard_terms","source":"Block","target":"Other"}],
        "options":{"include_tokens":true,"audit":true}});
    let mut identities = std::collections::HashSet::new();
    for (order, id, word) in [
        ("first_match", "first", "Beta"),
        ("priority", "last", "Gamma"),
    ] {
        for check in [true, false] {
            request["options"]["conflict_resolution"] = order.into();
            request["options"]["check_rewritten_stopwords"] = check.into();
            let report = run(request.clone());
            assert!(identities.insert(report.input_sha256));
            let terms = &report.tables.filtered_documents[0].filtered_tokens;
            if check {
                assert!(terms.is_empty());
            } else {
                assert_eq!(terms, &[word]);
            }
            let mut audit = vec![id];
            if check {
                audit.push(if id == "first" { "beta" } else { "gamma" });
            }
            audit.extend(["beta", "gamma", "exclude"]);
            assert_eq!(
                report
                    .tables
                    .audit_table
                    .iter()
                    .map(|r| r.rule_entry_id.as_str())
                    .collect::<Vec<_>>(),
                audit
            );
        }
    }
}

#[test]
fn function_words_leave_an_audit_record_but_custom_important_terms_stay() {
    let mut input = json!({"stage":"tokens","documents":[{"doc_id":"X","tokens":["我们","在","北京","的","大学","Rust"]}],
        "rules":[{"kind":"custom_lexicon","source":"在"}],
        "options":{"filter_by_pos":true,"min_token_length":1,"include_tokens":true,"audit":true}});
    let r = run(input.clone());
    assert_eq!(
        r.tables.filtered_documents[0].filtered_tokens,
        ["在", "北京", "大学", "Rust"]
    );
    let hits = r.tables.audit_table;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].position, Some(0));
    assert_eq!(hits[1].position, Some(3));
    assert!(
        hits.iter()
            .all(|v| v.rule_type == "pos_filter" && v.action == "drop" && !v.rule_key.is_empty())
    );
    input["options"]["use_custom_lexicon"] = false.into();
    let disabled = run(input);
    assert_eq!(
        disabled.tables.filtered_documents[0].filtered_tokens,
        ["北京", "大学", "Rust"]
    );
    assert_eq!(disabled.tables.audit_table[1].position, Some(1));
}

#[test]
fn parallel_global_minimum_never_drops_a_term_repeated_in_other_chunks() {
    let docs = (0..128)
        .map(|i| {
            let mut tokens = (0..300).map(|n| format!("token_{n}")).collect::<Vec<_>>();
            tokens.push(format!("rare_{i}"));
            json!({"doc_id":format!("d{i}"),"tokens":tokens})
        })
        .collect::<Vec<_>>();
    let r = run(json!({"stage":"tokens","documents":docs,
        "options":{"min_term_frequency":128,"include_tokens":true,"term_document":false,"term_year":false,"cooccurrence":false}}));
    assert_eq!(r.token_count, 128 * 300);
    assert_eq!(r.tables.frequency_table.len(), 300);
    for (i, d) in r.tables.filtered_documents.iter().enumerate() {
        assert_eq!(&*d.doc_id, format!("d{i}"));
        assert_eq!(d.filtered_tokens.len(), 300);
        assert_eq!(d.filtered_tokens[299], "token_299");
    }
}
#[test]
fn phrase_aware_simplification_preserves_proper_names_and_tracks_changes() {
    let r = run(
        json!({"documents":[{"doc_id":"X","raw_text":"乾隆年間 瞭望 一目瞭然 反覆思維 環境保護"}],
        "options":{"convert_traditional_to_simplified":true,"preview_stages":true,"audit":true}}),
    );
    assert_eq!(
        r.stage_previews[0]["normalized_text"],
        "乾隆年间 瞭望 一目了然 反复思维 环境保护"
    );
    assert_eq!(
        r.tables.audit_table[0].rule_type,
        "traditional_to_simplified"
    );
    assert_eq!(r.tables.audit_table[0].occurrences, 6);
}
