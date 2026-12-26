use serde_json::{Value, json};
use textflow_compute::{Query, RESULT_KEYS, analyze, exchange};

fn query() -> Query {
    serde_json::from_value(json!({
        "stage":"filtered",
        "documents":[
            {"doc_id":"z","title":"A","year":2024,"institution":"甲","filtered_tokens":["RED","RED","BLUE"]},
            {"doc_id":"b","title":"B","year":2024,"institution":"甲","filtered_tokens":["RED","BLUE","RED"]},
            {"doc_id":"a","title":"C","filtered_tokens":["BLUE"]},
            {"doc_id":"c","filtered_tokens":[]}
        ],
        "options":{"frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
                   "similarity":true,"feature_terms":true,"keywords":true,"institution_keywords":true,
                   "min_similarity":0.0,"similarity_top_k":4,"include_tokens":true}
    })).unwrap()
}

#[test]
fn one_matrix_feeds_all_projections_and_exports() {
    let report = analyze(query()).unwrap();
    assert_eq!(
        report.batches,
        ["tfidf", "tfidf_keywords", "sparse_cosine_top_k"]
    );
    let t = &report.tables;
    assert!(t.frequency_table.is_empty());
    assert_eq!(
        t.filtered_documents[1].filtered_tokens,
        ["RED", "BLUE", "RED"]
    );
    assert_eq!(t.selected_feature_terms.len(), 2);
    let red = 2. * ((5.0_f64 / 3.).ln() + 1.);
    let blue = (5.0_f64 / 4.).ln() + 1.;
    let norm = red.hypot(blue);
    let pairs = &t.similarity_table;
    assert_eq!(pairs.len(), 4);
    assert_eq!(pairs[0].similarity, 1.);
    assert_eq!(pairs[0].title_b.as_ref(), "B");
    assert!((pairs[1].similarity - blue / norm).abs() < 0.00000051);
    assert_eq!(pairs[1].doc_id_a.as_ref(), "b");
    assert_eq!(pairs[1].institution_a.as_deref(), Some("甲"));
    assert_eq!(pairs[1].year_b, None);
    assert_eq!(pairs[2].doc_id_a.as_ref(), "z");
    assert_eq!(pairs[3].similarity, 0.);
    let selected = &t.selected_feature_terms[0];
    assert_eq!(selected.term, "RED");
    assert!(selected.selected);
    assert!((selected.score - (2. * red / norm)).abs() < 1e-12);
    let keywords = &t.keyword_result;
    assert_eq!(keywords.len(), 7);
    assert_eq!(keywords[0].keyword.as_ref(), "red");
    assert_eq!(keywords[5].scope, "project");
    assert_eq!(keywords[5].doc_id, None);
    assert_eq!(t.institution_keyword_cooccurrence[0].cooccurrence_count, 2);
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("export");
    let files = exchange::export(&report, &target).unwrap();
    assert_eq!(files.len(), 6);
    for name in &RESULT_KEYS[4..8] {
        let mut r = csv::Reader::from_path(target.join(format!("{name}.csv"))).unwrap();
        let count = r.records().collect::<Result<Vec<_>, _>>().unwrap().len();
        assert_eq!(t.view(name, 0).unwrap().0, count);
    }
}

#[test]
fn selections_change_cosines_and_normalize_keyword_aliases() {
    let mut q = query();
    q.options.feature_term_count = Some(1);
    q.options.top_k_per_doc = 1;
    q.options.top_k_project = 1;
    q.options.min_similarity = 1.;
    let t = analyze(q).unwrap().tables;
    assert_eq!(t.similarity_table.len(), 1);
    assert!(!t.selected_feature_terms[1].selected);
    assert_eq!(t.keyword_result.len(), 3);
    assert_eq!(t.institution_keyword_cooccurrence.len(), 1);
    assert!(t.keyword_result.iter().all(|k| &*k.keyword == "red"));
    let mut q = query();
    q.documents.truncate(1);
    q.documents[0].filtered_tokens = Some(
        ["TRADE_Flow", "trade_flow", "A", "2030", "学", "学", "@@@"]
            .map(String::from)
            .to_vec(),
    );
    let r = analyze(q).unwrap();
    let first = &r.tables.keyword_result;
    assert_eq!(first.len(), 4);
    assert_eq!(&*first[0].keyword, "学");
    assert_eq!(&*first[1].keyword, "trade flow");
    assert!(r.tables.similarity_table.is_empty());
}

#[test]
fn opt_in_tables_are_independent_and_empty_corpora_are_safe() {
    let reference = serde_json::to_value(analyze(query()).unwrap().tables).unwrap();
    for mask in 1..16 {
        let mut q = query();
        q.options.similarity = mask & 1 != 0;
        q.options.feature_terms = mask & 2 != 0;
        q.options.keywords = mask & 4 != 0;
        q.options.institution_keywords = mask & 8 != 0;
        let t = serde_json::to_value(analyze(q).unwrap().tables).unwrap();
        for (i, name) in RESULT_KEYS[4..8].iter().enumerate() {
            if mask & (1 << i) != 0 {
                assert_eq!(reference[*name], t[*name]);
            } else {
                assert_eq!(t[*name], Value::Array(vec![]));
            }
        }
    }
    let mut empty = query();
    for d in &mut empty.documents {
        d.filtered_tokens = Some(vec![]);
    }
    let t = analyze(empty).unwrap().tables;
    assert!(t.similarity_table.is_empty() && t.keyword_result.is_empty());
    for value in [-0.01, 1.001, f64::NAN] {
        let mut q = query();
        q.options.min_similarity = value;
        assert!(analyze(q).is_err());
    }
    let mut q = query();
    q.options.top_k_per_doc = 0;
    assert!(analyze(q).is_err());
    let mut q = query();
    q.options.feature_term_count = Some(0);
    assert!(analyze(q).is_err());
}
#[test]
fn workflow_feature_limit_is_local_to_term_clustering() {
    let input = serde_json::json!({"stage":"filtered","documents":[
        {"doc_id":"a","filtered_tokens":["river","rail","city"]},
        {"doc_id":"b","filtered_tokens":["river","airport","campus"]},
        {"doc_id":"c","filtered_tokens":["school","city","campus"]}],
        "options":{"feature_terms":true,"keywords":true,"similarity":true,"min_similarity":0.,
            "keyword_clusters":true,"document_clusters":true,"cluster_k":3,
            "branches":{"keyword_cluster_k":1,"similarity_feature_count":5}}});
    let run = |v| textflow_compute::analyze(serde_json::from_value(v).unwrap()).unwrap();
    let baseline = run(input.clone());
    let mut small = input;
    small["options"]["feature_term_count"] = serde_json::json!(2);
    let limited = run(small);
    assert_eq!(limited.tables.keyword_cluster_result.len(), 2);
    assert_eq!(limited.clusters.terms.as_ref().unwrap().requested, 1);
    assert_eq!(limited.clusters.documents.as_ref().unwrap().requested, 3);
    assert_eq!(
        limited
            .tables
            .selected_feature_terms
            .iter()
            .filter(|r| r.selected)
            .count(),
        2
    );
    for key in ["similarity_table", "keyword_result", "clustering_result"] {
        assert_eq!(
            baseline.tables.view(key, 100).unwrap(),
            limited.tables.view(key, 100).unwrap()
        );
    }
}
