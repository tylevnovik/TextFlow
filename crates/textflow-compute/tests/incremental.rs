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
    assert_eq!(a.stage_previews, b.stage_previews);
    assert_eq!(
        serde_json::to_value(a.tables).unwrap(),
        serde_json::to_value(&b.tables).unwrap()
    );
    assert_eq!(b.reuse.as_ref().unwrap().hits, hits);
    b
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
    assert_eq!(
        &*second.tables.keyword_result[0].keyword,
        "alpha beta gamma"
    );
    data["documents"][0]["metadata"]["keyword_field"] = "delta".into();
    let third = check(&data, &mut cache, 1);
    assert_eq!(&*third.tables.keyword_result[0].keyword, "alpha beta delta");
    assert_ne!(second.input_sha256, third.input_sha256);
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
