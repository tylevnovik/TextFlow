use serde_json::{Value, json};
use textflow_compute::analyze;
#[test]
fn focus_filters_only_requested_statistics_and_uses_their_own_denominators() {
    let mut q = json!({"stage":"filtered","documents":[
      {"doc_id":"1","filtered_tokens":["AI","AI","AI","AI","rare"]},
      {"doc_id":"2","filtered_tokens":["AI","AI","AI","AI","misc"]}],
      "options":{"keywords":true,"term_document":true,"frequency":true,"cooccurrence":true,"min_cooccurrence":1,
       "focus":{"max_terms":1,"consumers":["frequency_statistics","cooccurrence_analysis"]}}});
    let out = analyze(serde_json::from_value(q.clone()).unwrap()).unwrap();
    let info = &out.tables.extra["focus_term_summary"][0];
    assert_eq!(info["tokens_before"], 10);
    assert_eq!(info["tokens_after"], 8);
    assert_eq!(out.tables.frequency_table.len(), 1);
    assert_eq!(out.tables.frequency_table[0].ratio, 1.);
    assert_eq!(out.tables.term_document_table.len(), 4);
    assert!(out.tables.cooccurrence_table.is_empty());
    q["options"]["focus"] = Value::Null;
    let raw = analyze(serde_json::from_value(q).unwrap()).unwrap();
    assert_eq!(raw.tables.frequency_table.len(), 3);
    assert_eq!(raw.tables.cooccurrence_table.len(), 2);
}
