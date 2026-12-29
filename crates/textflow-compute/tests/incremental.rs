use serde_json::{Value, json};
use std::collections::HashMap;
use textflow_compute::{RowCache, analyze, analyze_with_cache};

#[derive(Default)]
struct Memory(HashMap<String, ([u8; 32], Vec<u8>)>);
impl RowCache for Memory {
    fn load(&mut self, id: &str, key: &[u8; 32]) -> Option<Vec<u8>> {
        self.0
            .get(id)
            .filter(|(k, _)| k == key)
            .map(|v| v.1.clone())
    }
    fn put(&mut self, id: &str, key: &[u8; 32], record: &[u8]) {
        self.0.insert(id.into(), (*key, record.to_vec()));
    }
}

fn check(v: &Value, cache: &mut Memory, hits: usize) -> textflow_compute::Report {
    let a = analyze(serde_json::from_value(v.clone()).unwrap()).unwrap();
    let b = analyze_with_cache(
        serde_json::from_value(v.clone()).unwrap(),
        Some(cache),
        |_, _| {},
    )
    .unwrap();
    assert_eq!(a.input_sha256, b.input_sha256);
    assert_eq!(a.enabled_rules, b.enabled_rules);
    assert_eq!(a.preparation, b.preparation);
    assert_eq!(a.phrase_labels, b.phrase_labels);
    assert_eq!(a.stage_previews, b.stage_previews);
    assert_eq!(
        serde_json::to_value(a.tables).unwrap(),
        serde_json::to_value(&b.tables).unwrap()
    );
    assert_eq!(b.reuse.as_ref().unwrap().hits, hits);
    b
}

#[test]
fn trial_drop_reasons_are_rebuilt_on_a_threshold_only_cache_hit() {
    let mut cache = Memory::default();
    let mut q = json!({
        "documents":[{"doc_id":"a","raw_text":"贵 the 🚢"},{"doc_id":"b","raw_text":"train AI"}],
        "rules":[{"kind":"phrase_lexicon","id":"p","source":"AI"},{"kind":"stopwords","id":"s","source":"the"}],
        "options":{"tokenizer_backend":"character","preview_stages":true}
    });
    let fresh = check(&q, &mut cache, 0);
    assert_eq!(fresh.preparation.min_length, 1);
    assert_eq!(fresh.preparation.stopwords, 1);
    assert_eq!(fresh.preparation.unrecognized, 1);
    q["options"]["min_token_length"] = 1.into();
    let kept = check(&q, &mut cache, 2);
    assert_eq!(kept.preparation.min_length, 0);
    assert_eq!(kept.preparation.stopwords, 1);
    assert_eq!(kept.stage_previews[0]["filtered_tokens"], json!(["贵"]));
    q["options"]["phrase_matching"] = "legacy".into();
    let old = check(&q, &mut cache, 0);
    assert_eq!(old.tables.audit_table.len(), 3);
}

#[test]
fn disabled_mappings_supply_neither_source_nor_target_to_jieba() {
    let mut cache = Memory::default();
    let mut q = json!({
        "documents":[{"doc_id":"1","raw_text":
            "星桥光谱路由装置 云岚信号转换组件 秋山岩土测试平台 南川地质研究系统 明月信息识别芯片 江城序列编码模块"
        }],
        "rules":[
            {"kind":"standard_terms","source":"星桥光谱路由装置","target":"云岚信号转换组件"},
            {"kind":"synonym_map","source":"秋山岩土测试平台","target":"南川地质研究系统"},
            {"kind":"near_synonym_map","source":"明月信息识别芯片","target":"江城序列编码模块"}
        ],
        "options":{"tokenizer_backend":"jieba_exact","include_tokens":true,"preview_stages":true,"audit":true}
    });
    let enabled = check(&q, &mut cache, 0);
    assert_eq!(enabled.enabled_rules, 3);
    assert_eq!(enabled.tables.audit_table.len(), 3);
    assert_eq!(
        enabled.tables.filtered_documents[0].filtered_tokens,
        [
            "云岚信号转换组件",
            "云岚信号转换组件",
            "南川地质研究系统",
            "南川地质研究系统",
            "江城序列编码模块",
            "江城序列编码模块"
        ]
    );
    for kind in ["standard_terms", "synonym_map", "near_synonym_map"] {
        q["options"][format!("apply_{kind}")] = false.into();
    }
    let disabled = check(&q, &mut cache, 0);
    assert_eq!(disabled.enabled_rules, 0);
    assert!(disabled.tables.audit_table.is_empty());
    assert_ne!(enabled.stage_previews, disabled.stage_previews);
    q["rules"] = json!([]);
    let absent = analyze(serde_json::from_value(q).unwrap()).unwrap();
    assert_eq!(disabled.stage_previews, absent.stage_previews);
    assert_eq!(
        disabled.tables.filtered_documents[0].filtered_tokens,
        absent.tables.filtered_documents[0].filtered_tokens
    );
}

#[test]
fn singleton_protection_respects_dictionary_switches_on_cold_and_warm_rows() {
    let mut cache = Memory::default();
    let mut q = json!({
        "documents":[{"doc_id":"1","raw_text":"锂的 data"}],
        "rules":[{"kind":"custom_lexicon","source":"锂"},
                 {"kind":"custom_lexicon","source":"的","enabled":false}],
        "options":{"tokenizer_backend":"character","include_tokens":true,"preview_stages":true,
                   "min_token_length":2,"audit":true}
    });
    for (custom, important, pos, hits, expected) in [
        (true, true, false, 0, vec!["锂", "data"]),
        (true, true, true, 1, vec!["锂", "data"]),
        (true, false, true, 1, vec!["data"]),
        (false, true, true, 0, vec!["data"]),
        (false, true, false, 1, vec!["data"]),
        (true, true, false, 0, vec!["锂", "data"]),
    ] {
        q["options"]["use_custom_lexicon"] = custom.into();
        q["options"]["keep_single_char_important_terms"] = important.into();
        q["options"]["filter_by_pos"] = pos.into();
        let r = check(&q, &mut cache, hits);
        assert_eq!(r.enabled_rules, usize::from(custom));
        assert_eq!(r.tables.filtered_documents[0].filtered_tokens, expected);
    }
}

#[test]
fn keyword_method_and_metadata_changes_reuse_tokens_but_rerank_keywords() {
    let mut cache = Memory::default();
    let mut data = json!({"documents":[{"doc_id":"a","raw_text":"alpha beta","metadata":{"keyword_field":"gamma"}}],
        "options":{"keywords":true,"enable_ngrams":false}});
    let first = check(&data, &mut cache, 0);
    data["options"]["keyword_method"] = "yake".into();
    let second = check(&data, &mut cache, 1);
    assert_ne!(first.input_sha256, second.input_sha256);
    assert_eq!(&*second.tables.keyword_result[0].keyword, "alpha beta");
    assert!(
        second
            .tables
            .keyword_result
            .iter()
            .any(|r| r.keyword.as_ref() == "gamma" && r.source_fields == "keyword_field")
    );
    assert!(
        !second
            .tables
            .keyword_result
            .iter()
            .any(|r| r.keyword.contains("beta gamma"))
    );
    data["documents"][0]["metadata"]["keyword_field"] = "delta".into();
    let third = check(&data, &mut cache, 1);
    assert_eq!(&*third.tables.keyword_result[0].keyword, "alpha beta");
    assert!(
        third
            .tables
            .keyword_result
            .iter()
            .any(|r| r.keyword.as_ref() == "delta" && r.source_fields == "keyword_field")
    );
    assert!(
        !third
            .tables
            .keyword_result
            .iter()
            .any(|r| r.keyword.contains("gamma") || r.keyword.contains("beta delta"))
    );
    assert_ne!(second.input_sha256, third.input_sha256);
    data["documents"][0]["title"] = "feedback".into();
    data["documents"][0]["metadata"]["extra_metadata"] = json!({"_title_origin":"filename"});
    let renamed = check(&data, &mut cache, 1);
    assert_eq!(
        json!(renamed.tables.keyword_result),
        json!(third.tables.keyword_result)
    );
    data["documents"][0]["metadata"]["extra_metadata"]["_title_origin"] = json!("field");
    let real = check(&data, &mut cache, 1);
    assert!(
        real.tables
            .keyword_result
            .iter()
            .any(|r| r.keyword.as_ref() == "feedback" && r.source_fields == "title")
    );
}

#[test]
fn switching_similarity_reuses_preparation_but_not_pair_scores() {
    let mut cache = Memory::default();
    let mut data = json!({
        "documents":[{"doc_id":"a","raw_text":"solar solar energy"},
                     {"doc_id":"b","raw_text":"solar wind"}],
        "options":{"similarity":true,"min_similarity":0.0}
    });
    let baseline = check(&data, &mut cache, 0);
    let cosine = baseline.tables.similarity_table[0].similarity;
    let mut previous = baseline.input_sha256.clone();
    for (method, score) in [("jaccard", 0.333333), ("dice", 0.5), ("cosine", cosine)] {
        data["options"]["similarity_method"] = method.into();
        let report = check(&data, &mut cache, 2);
        assert_ne!(report.input_sha256, previous);
        previous = report.input_sha256;
        let pair = &report.tables.similarity_table[0];
        assert_eq!(pair.similarity_method, method);
        assert_eq!(pair.similarity, score);
    }
    assert_eq!(previous, baseline.input_sha256);
}

#[test]
fn keyword_rankers_restore_source_boundaries_even_when_cached_by_tfidf() {
    let mut cache = Memory::default();
    let mut data = json!({
        "documents":[{"doc_id":"a","raw_text":"solar energy. wind power"},
                     {"doc_id":"b","raw_text":"solar energy and wind power"}],
        "rules":[{"kind":"stopwords","source":"and"}],
        "options":{"keywords":true,"include_tokens":true}
    });
    let original = check(&data, &mut cache, 0);
    for method in [
        "textrank",
        "positionrank",
        "topicrank",
        "multipartiterank",
        "c_value",
        "nc_value",
        "rake",
    ] {
        data["options"]["keyword_method"] = method.into();
        let report = check(&data, &mut cache, 2);
        let details = &report.operations["keyword_extraction"].details;
        assert_eq!(details["keyword_method"], method);
        assert_eq!(details["boundaries"]["source_checked_documents"], 2);
        assert_eq!(details["boundaries"]["gap_count"], 2);
        assert!(!report.tables.keyword_result.is_empty());
        assert!(
            report
                .tables
                .keyword_result
                .iter()
                .all(|r| !r.keyword.contains("energy wind"))
        );
    }
    // Removing the full stop changes one row's source but neither token sequence.
    data["documents"][0]["raw_text"] = "solar energy wind power".into();
    let edited = check(&data, &mut cache, 1);
    assert_eq!(edited.reuse.unwrap().changed, ["a"]);
    assert_eq!(
        edited.operations["keyword_extraction"].details["boundaries"]["gap_count"],
        1
    );
    for (before, after) in original
        .tables
        .filtered_documents
        .iter()
        .zip(&edited.tables.filtered_documents)
    {
        assert_eq!(before.filtered_tokens, after.filtered_tokens);
    }
    assert!(edited.tables.keyword_result.iter().any(|r| {
        r.doc_id.as_deref() == Some("a") && r.keyword.as_ref() == "solar energy wind power"
    }));
    check(&data, &mut cache, 2);
}

#[test]
fn cached_ngram_prefix_survives_global_filter_changes_and_legacy_reranking() {
    let mut cache = Memory::default();
    let mut data = json!({
        "documents":[{"doc_id":"a","raw_text":"of wind energy。solar"}],
        "options":{"keywords":true,"enable_ngrams":true,"include_tokens":true}
    });
    let original = check(&data, &mut cache, 0);
    data["options"]["keyword_method"] = "nc_value".into();
    data["options"]["min_token_length"] = 3.into();
    let filtered = check(&data, &mut cache, 1);
    assert_eq!(
        filtered.tables.filtered_documents[0].filtered_tokens,
        [
            "wind",
            "energy",
            "solar",
            "of_wind",
            "wind_energy",
            "energy_solar"
        ]
    );
    let bounds = &filtered.operations["keyword_extraction"].details["boundaries"];
    assert_eq!(bounds["excluded_appended_ngrams"], 3);
    assert_eq!(bounds["gap_count"], 1);
    assert_eq!(filtered.tables.keyword_result.len(), 2);
    assert!(
        filtered
            .tables
            .keyword_result
            .iter()
            .all(|r| r.keyword.as_ref() == "wind energy")
    );
    // This filter keeps only generated n-grams. A zero-length prefix must
    // remain empty rather than falling back to all supplied tokens.
    data["options"]["min_token_length"] = 7.into();
    let empty = check(&data, &mut cache, 1);
    assert_eq!(
        empty.tables.filtered_documents[0].filtered_tokens,
        ["of_wind", "wind_energy", "energy_solar"]
    );
    assert!(empty.tables.keyword_result.is_empty());
    data["options"]["keyword_method"] = "tfidf".into();
    data["options"]["min_token_length"] = 2.into();
    let restored = check(&data, &mut cache, 1);
    assert_eq!(
        serde_json::to_value(original.tables).unwrap(),
        serde_json::to_value(restored.tables).unwrap()
    );
}

#[test]
fn ordered_ngram_cache_rebuilds_only_rows_missing_a_valid_split() {
    use sha2::{Digest, Sha256};
    let mut cache = Memory::default();
    let data = json!({
        "documents":[{"doc_id":"a","raw_text":"solar。power"},{"doc_id":"b","raw_text":"wind energy"}],
        "options":{"keywords":true,"keyword_method":"c_value","enable_ngrams":true,"include_tokens":true}
    });
    check(&data, &mut cache, 0);
    for replacement in [None, Some(json!(100))] {
        // Simulate an older, correctly checksummed row, then a malformed
        // split. Both are cache misses, not empty or truncated documents.
        let (key, payload) = cache.0.get_mut("a").unwrap();
        let mut row: Value = serde_json::from_slice(&payload[32..]).unwrap();
        assert_eq!(row["keyword_end"], 2);
        if let Some(end) = replacement {
            row["keyword_end"] = end;
        } else {
            row.as_object_mut().unwrap().remove("keyword_end");
        }
        payload.truncate(32);
        serde_json::to_writer(&mut *payload, &row).unwrap();
        let mut hash = Sha256::new();
        hash.update(*key);
        hash.update(&payload[32..]);
        payload[..32].copy_from_slice(&hash.finalize());
        let repaired = check(&data, &mut cache, 1);
        assert_eq!(repaired.reuse.unwrap().changed, ["a"]);
        assert!(
            repaired
                .tables
                .keyword_result
                .iter()
                .all(|r| r.keyword.as_ref() == "wind energy")
        );
        check(&data, &mut cache, 2);
    }
}

#[test]
fn filtering_realigns_cached_tokens_and_reordered_tokens_skip_source_matching() {
    let mut cache = Memory::default();
    let mut data = json!({
        "documents":[{"doc_id":"a","raw_text":"solar energy of wind power"}],
        "options":{"keywords":true,"keyword_method":"rake","include_tokens":true}
    });
    let before = check(&data, &mut cache, 0);
    assert_eq!(
        before.operations["keyword_extraction"].details["boundaries"]["gap_count"],
        0
    );
    data["options"]["min_token_length"] = 3.into();
    let filtered = check(&data, &mut cache, 1);
    assert_eq!(
        filtered.tables.filtered_documents[0].filtered_tokens,
        ["solar", "energy", "wind", "power"]
    );
    assert_eq!(
        filtered.operations["keyword_extraction"].details["boundaries"]["gap_count"],
        1
    );
    assert_eq!(
        filtered.tables.keyword_result[0].keyword.as_ref(),
        "solar energy"
    );
    data["options"]["keep_original_order"] = false.into();
    check(&data, &mut cache, 0);
    let reordered = check(&data, &mut cache, 1);
    let details = &reordered.operations["keyword_extraction"].details;
    assert_eq!(details["source_fields"], json!(["filtered_tokens"]));
    assert_eq!(details["boundaries"]["token_only_documents"], 1);
}

#[test]
fn reuse_only_local_state_and_recompute_all_cross_document_totals() {
    let mut cache = Memory::default();
    let mut v = json!({"documents":[{"doc_id":"1","title":"first","raw_text":"one two stop","year":2018},
        {"doc_id":"2","title":"second","raw_text":"one three stop","year":2001}],
        "rules":[{"kind":"stopwords","source":"stop","id":"s"}],
        "options":{"include_tokens":true,"preview_stages":true,"min_term_frequency":2,"keywords":true}});
    check(&v, &mut cache, 0);
    let stable = check(&v, &mut cache, 2);
    assert_eq!(stable.tables.filtered_documents[0].filtered_tokens, ["one"]);
    assert_eq!(stable.tables.audit_table.len(), 2);
    v["documents"][0]["year"] = 2025.into();
    v["documents"][0]["title"] = "corrected".into();
    check(&v, &mut cache, 2);
    v["documents"][1]["raw_text"] = "two three".into();
    let changed = check(&v, &mut cache, 1);
    assert_eq!(
        changed.tables.filtered_documents[0].filtered_tokens,
        ["two"]
    );
    assert_eq!(changed.reuse.unwrap().changed, ["2"]);
    v["options"]["min_token_length"] = 4.into();
    check(&v, &mut cache, 2);
    v["rules"][0]["source"] = "one".into();
    check(&v, &mut cache, 0);
    cache.0.get_mut("1").unwrap().1[42] ^= 1;
    check(&v, &mut cache, 1);
    v["options"]["lowercase_english"] = false.into();
    check(&v, &mut cache, 0);
}
#[test]
fn parallel_restore_is_ordered_and_binds_payload_to_document() {
    let mut cache = Memory::default();
    let mut v = json!({"options":{"include_tokens":true},"documents":(0..608).map(|i|json!({
        "doc_id":format!("d{i:03}"),"raw_text":format!("{} alpha beta document{i}", "shared test ".repeat(42))
    })).collect::<Vec<_>>()});
    check(&v, &mut cache, 0);
    let forged = cache.0["d062"].1.clone();
    cache.0.get_mut("d051").unwrap().1 = forged;
    v["documents"][528]["raw_text"] = "edited record".into();
    let report = check(&v, &mut cache, 606);
    assert_eq!(report.reuse.unwrap().changed, ["d051", "d528"]);
    v["documents"].as_array_mut().unwrap().reverse();
    check(&v, &mut cache, 608);
}
#[test]
fn selection_order_and_preview_promotions_are_stable() {
    let mut cache = Memory::default();
    let mut v = json!({"options":{"preview_stages":true,"include_tokens":true},"documents":(0..25).map(|i|json!({"doc_id":format!("d{i}"),"raw_text":"example data"})).collect::<Vec<_>>()});
    check(&v, &mut cache, 0);
    v["documents"].as_array_mut().unwrap().reverse();
    check(&v, &mut cache, 20);
    check(&v, &mut cache, 25);
}
