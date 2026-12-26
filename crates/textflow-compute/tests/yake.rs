//! Public API fixtures. The numeric examples use TextFlow's existing
//! compatibility backend with YAKE 0.7.3 as an independent oracle.
use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Document, KeywordMethod, Options, Query, Stage, analyze, exchange};
fn input(s: &str) -> Query {
    Query {
        stage: Stage::Filtered,
        documents: vec![Document {
            doc_id: "D".into(),
            filtered_tokens: Some(s.split_whitespace().map(str::to_owned).collect()),
            ..Default::default()
        }],
        options: Options {
            keywords: true,
            keyword_method: KeywordMethod::Yake,
            frequency: false,
            cooccurrence: false,
            term_document: false,
            term_year: false,
            ..Default::default()
        },
        ..Default::default()
    }
}
#[test]
fn term_features_connectors_and_scores_agree_with_regression_vectors() -> Result<()> {
    for (s, first, score, n) in [
        ("alpha beta gamma", "alpha beta gamma", 0.991747, 6),
        ("NASA Space ESA", "nasa space esa", 0.998898, 6),
        ("alpha beta alpha beta", "alpha beta alpha", 0.986689, 4),
        ("alpha alpha alpha", "alpha alpha alpha", 0.995764, 2),
        ("keyword keywords", "keyword keywords", 0.911574, 3),
        ("data. data. research!", "data data", 0.959797, 3),
        ("abc of xyz", "abc of xyz", 0.974936, 3),
        ("blue sky and green earth", "blue sky", 0.952922, 7),
        ("rain over the ocean", "rain", 0.863322, 2),
        (
            "energy model solar policy",
            "energy model solar",
            0.983711,
            9,
        ),
    ] {
        let r = analyze(input(s))?;
        let rows = &r.tables.keyword_result;
        assert_eq!(rows.len(), n * 2, "{s} -> {rows:?}");
        assert_eq!(&*rows[0].keyword, first, "{s}");
        assert_eq!(rows[0].score, score, "{s}");
        assert_eq!(rows[0].scope, "doc");
        assert_eq!(rows[n].scope, "project");
        assert_eq!(rows[0].rank, 1);
        assert!(r.batches.contains(&"yake_keywords"));
        assert!(!r.batches.contains(&"tfidf"));
        let notes = exchange::analysis_report(&r, "Check")?.notes;
        assert!(notes.iter().any(|n| n.contains("YAKE")));
        assert!(!notes.iter().any(|n| n.contains("TF-IDF")));
    }
    Ok(())
}
#[test]
fn short_chinese_falls_back_and_keeps_institution_counts() -> Result<()> {
    let mut q = input("稀土 磁体 循环 回收 国际 合作 稀土 磁体");
    q.options.top_k_per_doc = 2;
    q.options.top_k_project = 1;
    q.options.institution_keywords = true;
    q.documents[0].institution = Some("示例研究所".into());
    q.documents[0].year = Some(2024);
    for i in 1..24 {
        q.documents.push(Document {
            doc_id: format!("h{i}"),
            ..q.documents[0].clone()
        });
    }
    let r = analyze(q)?;
    let rows = &r.tables.keyword_result;
    assert_eq!(rows.len(), 49);
    assert_eq!(&*rows[0].keyword, "稀土");
    assert_eq!(rows[0].score, 2.);
    assert_eq!(&*rows[1].keyword, "磁体");
    assert_eq!(rows[48].score, 8.437752);
    assert_eq!(r.tables.institution_keyword_cooccurrence.len(), 2);
    assert_eq!(
        r.tables.institution_keyword_cooccurrence[0].cooccurrence_count,
        24
    );
    assert_eq!(
        r.operations["keyword_extraction"].details["fallback_documents"],
        24
    );
    Ok(())
}
#[test]
fn metadata_and_title_still_rank_without_a_term_matrix() -> Result<()> {
    let mut q = input("");
    q.documents[0].title = Some("Delta".into());
    q.documents[0].metadata = json!({"keyword_field":"solar energy"});
    q.options.keyword_method = KeywordMethod::Auto;
    let r = analyze(q)?;
    assert_eq!(&*r.tables.keyword_result[0].keyword, "delta solar energy");
    assert_eq!(
        r.operations["keyword_extraction"].details["keyword_method"],
        "yake"
    );
    let empty = analyze(input(""))?;
    assert_eq!(
        empty.operations["keyword_extraction"].details["empty_documents"],
        1
    );
    assert!(empty.tables.keyword_result.is_empty());
    Ok(())
}
#[test]
fn auto_switches_at_either_boundary_and_preserves_the_legacy_default() -> Result<()> {
    let mut q = input("solar power");
    q.options.keyword_method = KeywordMethod::Tfidf;
    let mut wire = serde_json::to_value(&q.options)?;
    assert!(wire.get("keyword_method").is_none());
    wire["keyword_method"] = "other".into();
    assert!(serde_json::from_value::<Options>(wire).is_err());
    q.options.keyword_method = KeywordMethod::Auto;
    for i in 1..2000 {
        q.documents.push(Document {
            doc_id: format!("d{i}"),
            ..q.documents[0].clone()
        });
    }
    let r = analyze(q)?;
    assert!(r.batches.contains(&"tfidf_keywords"));
    assert_eq!(
        r.operations["keyword_extraction"].details["keyword_method"],
        "tfidf"
    );
    let mut q = input("");
    q.documents[0].filtered_tokens = Some(vec!["solar".into(); 150_000]);
    q.options.keyword_method = KeywordMethod::Auto;
    let r = analyze(q)?;
    assert!(r.batches.contains(&"tfidf_keywords"));
    Ok(())
}
#[test]
fn sibling_keyword_nodes_keep_their_algorithms_ranks_and_table_keys() -> Result<()> {
    let q: Query = serde_json::from_value(json!({
        "stage":"filtered",
        "documents":[{"doc_id":"e","filtered_tokens":["alpha","beta","gamma"]}],
        "options":{"keywords":true,"analysis_passes":[
            {"options":{"keywords":true,"keyword_method":"yake"},
             "bindings":[{"node_id":"y","operator":"keyword_extraction","ordinal":2,"label":"YAKE"}]}
        ]}
    }))?;
    let r = analyze(q)?;
    let view: Value = serde_json::to_value(&r.tables)?;
    assert_eq!(view["keyword_result"][0]["keyword"], "alpha");
    assert_eq!(view["keyword_result__2"][0]["keyword"], "alpha beta gamma");
    assert_eq!(r.operations["@y"].details["keyword_method"], "yake");
    assert!(r.batches.contains(&"tfidf_keywords") && r.batches.contains(&"yake_keywords"));
    assert!(!r.operations.contains_key("shared_tfidf"));
    Ok(())
}
