use serde_json::json;
use textflow_compute::{Query, analyze, exchange};

fn request() -> Query {
    serde_json::from_value(json!({"stage":"filtered","documents":[
        {"doc_id":"a1","filtered_tokens":["train","station","train"],"year":2019,"institution":"North"},
        {"doc_id":"a2","filtered_tokens":["station","train"],"year":2019,"institution":"North"},
        {"doc_id":"b1","filtered_tokens":["lake","water","water"],"year":2020,"institution":"South"},
        {"doc_id":"b2","filtered_tokens":["lake","water","lake"],"year":2020,"institution":"South"},
        {"doc_id":"b3","filtered_tokens":["lake","water"],"year":2021,"institution":"South"},
        {"doc_id":"empty","filtered_tokens":[]}
    ], "options":{"frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
        "document_clusters":true,"keyword_clusters":true,"institution_topics":true,"cluster_k":2}})).unwrap()
}

#[test]
fn axes_group_related_entities_and_report_their_own_labels() {
    let r = analyze(request()).unwrap();
    let docs = r.clusters.documents.as_ref().unwrap();
    assert_eq!(
        (docs.requested, docs.groups, docs.zero_rows, docs.converged),
        (2, 2, 1, true)
    );
    assert_eq!(r.clusters.terms.as_ref().unwrap().groups, 2);
    let t = &r.tables;
    let rows = &t.clustering_result;
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].cluster_id, rows[1].cluster_id);
    assert_eq!(rows[2].cluster_id, rows[4].cluster_id);
    assert_ne!(rows[0].cluster_id, rows[2].cluster_id);
    assert!(
        rows.iter()
            .all(|r| r.distance_to_centroid >= 0. && r.distance_to_centroid < 0.06)
    );
    assert!(rows.iter().map(|r| r.x).sum::<f64>().abs() < 1e-7);
    assert!(rows.iter().map(|r| r.y).sum::<f64>().abs() < 1e-7);
    assert!(rows.iter().map(|r| r.x * r.y).sum::<f64>().abs() < 1e-7);
    assert!((rows[0].x - rows[2].x).abs() > 0.5);
    let group = |term: &str| {
        t.keyword_cluster_result
            .iter()
            .find(|a| a.term == term)
            .unwrap()
            .cluster_id
    };
    assert_eq!(group("train"), group("station"));
    assert_eq!(group("water"), group("lake"));
    assert_ne!(group("water"), group("station"));
    assert!(t.topic_summary_table.is_empty());
    for key in ["document_group_summary", "institution_group_summary"] {
        let groups = &t.extra[key];
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups
                .iter()
                .map(|r| r["document_count"].as_u64().unwrap())
                .sum::<u64>(),
            5
        );
    }
    let rel = &t.institution_topic_cooccurrence;
    assert_eq!(rel.len(), 3);
    assert_eq!(rel[0].cooccurrence_count, 2);
    assert_eq!(rel[2].year, Some(2021));
    assert_eq!(rel[0].topic_id, rows[0].cluster_id);
    assert_eq!(rel[0].topic_label, rows[0].topic_label);
    assert!(
        rel[0]
            .representative_terms
            .iter()
            .any(|s| &**s == "station")
    );
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        exchange::export(&r, &temp.path().join("out"))
            .unwrap()
            .len(),
        6
    );
    assert_eq!(
        serde_json::to_value(&r.tables).unwrap(),
        serde_json::to_value(analyze(request()).unwrap().tables).unwrap()
    );
}

#[test]
fn cluster_tables_are_independent_of_similarity_and_other_projections() {
    let mut q = request();
    q.options.feature_term_count = Some(3);
    let baseline = analyze(q).unwrap();
    for mask in 1..8 {
        let mut q = request();
        q.options.feature_term_count = Some(3);
        q.options.document_clusters = mask & 1 != 0;
        q.options.keyword_clusters = mask & 2 != 0;
        q.options.institution_topics = mask & 4 != 0;
        q.options.similarity = true;
        let t = analyze(q).unwrap().tables;
        for (bit, key) in [
            (1, "clustering_result"),
            (2, "keyword_cluster_result"),
            (4, "institution_topic_cooccurrence"),
        ] {
            if mask & bit != 0 {
                assert_eq!(
                    baseline.tables.view(key, 100).unwrap(),
                    t.view(key, 100).unwrap()
                );
            } else {
                assert_eq!(t.view(key, 100).unwrap().0, 0);
            }
        }
    }
}

#[test]
fn identical_documents_empty_rows_and_degenerate_axes() {
    let mut q = request();
    q.options.cluster_k = 32;
    for d in &mut q.documents {
        d.filtered_tokens = Some(vec!["same".to_owned()]);
    }
    let result = analyze(q).unwrap();
    assert_eq!(result.clusters.documents.unwrap().groups, 1);
    assert_eq!(result.clusters.terms.unwrap().groups, 1);
    assert!(
        result
            .tables
            .clustering_result
            .iter()
            .all(|d| d.x == 0. && d.y == 0. && d.cluster_id == 0)
    );
    let mut q = request();
    for d in &mut q.documents {
        d.filtered_tokens = Some(vec![]);
    }
    let empty = analyze(q).unwrap();
    assert_eq!(empty.clusters.documents.unwrap().zero_rows, 6);
    assert!(
        empty.tables.topic_summary_table.is_empty() && empty.tables.clustering_result.is_empty()
    );
    for k in [0, 33] {
        let mut q = request();
        q.options.cluster_k = k;
        assert!(analyze(q).is_err());
    }
}
