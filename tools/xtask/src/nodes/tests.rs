use super::{
    classification::{filters, verify},
    cutoff,
    graph::{Graph, verify_clusters},
    retrieval::search_rows,
    sample,
};
use anyhow::Result;
use serde_json::{Value, json};

#[test]
fn sample_deduplicates_caps_groups_and_preserves_unicode() -> Result<()> {
    let mut docs = vec![
        json!({"raw_text":"a"}),
        json!({"raw_text":"  "}),
        json!({}),
        json!({"raw_text":"甲", "title":"🚆".repeat(45), "source":"ignored"}),
        json!({"raw_text":"甲"}),
    ];
    for i in 0..20 {
        docs.push(json!({"raw_text":format!("other {i}")}));
        docs.push(json!({"raw_text":format!("中文 {i}")}));
    }
    let sample = sample(&json!(docs))?;
    assert_eq!(sample.docs.len(), 33);
    assert_eq!(sample.chinese, 16);
    assert_eq!(sample.query, "🚆".repeat(40));
    assert_eq!(
        sample.docs[0],
        json!({"doc_id":"d2","raw_text":"甲","title":"🚆".repeat(45)})
    );
    assert_eq!(sample.docs[16]["doc_id"], "d1");
    assert_eq!(sample.docs[32]["doc_id"], "control");
    assert_eq!(sample.docs[32]["raw_text"], sample.docs[0]["raw_text"]);
    assert!(super::sample(&json!([{"raw_text":"甲"}])).is_err());
    Ok(())
}

#[test]
fn hybrid_search_uses_cosine_before_limit_and_preserves_upstream_ranks() -> Result<()> {
    let rows: Vec<_> = [0.25,0.5,0.9,0.6].into_iter().enumerate().map(|(i,similarity)|json!({
        "similarity":similarity, "rank":i+1, "score":0.03-i as f64/1000.0, "semantic_rank":([4,3,1,2][i])})).collect();
    let mut expected = rows[1..3].to_vec();
    expected[0]["rank"] = json!(1);
    expected[1]["rank"] = json!(2);
    assert_eq!(search_rows(&rows, 2, 0.5)?, expected);
    assert!(search_rows(&rows, 2, 1.0)?.is_empty());
    assert_eq!(cutoff([0.1, 0.1, 0.5, 0.8], "sample")?, 0.5);
    assert!(
        cutoff([0.5, 0.5], "flat")
            .unwrap_err()
            .to_string()
            .contains("distinct")
    );
    assert!(cutoff([f64::NAN, 0.0], "bad").is_err());
    assert!(cutoff([f64::MAX, 0.0], "bad").is_err());
    assert!(search_rows(&[json!({"similarity":null})], 1, 0.0).is_err());
    assert_eq!(
        search_rows(&[json!({"similarity":0.6})], 1, 0.6_f32 as f64)?.len(),
        1
    );
    Ok(())
}

#[test]
fn cluster_checks_recompute_centroids_and_require_one_representative() -> Result<()> {
    let mut tables = json!({
        "semantic_embedding":[{"doc_id":0,"vector":"[1,0]"},{"doc_id":1,"vector":"[0,1]"}],
        "semantic_projection":[{"doc_id":0,"cluster_id":1},{"doc_id":1,"cluster_id":1}],
        "semantic_clusters":([0,1].map(|id|json!({"doc_id":id,"cluster_id":1,"size":2,
            "representative":id==0,"similarity":std::f64::consts::FRAC_1_SQRT_2})))
    });
    verify_clusters(&tables)?;
    tables["semantic_clusters"][1]["representative"] = json!(true);
    assert!(
        verify_clusters(&tables)
            .unwrap_err()
            .to_string()
            .contains("representative")
    );
    tables["semantic_clusters"][1]["representative"] = json!(false);
    tables["semantic_clusters"][1]["similarity"] = json!(0.4);
    assert!(
        verify_clusters(&tables)
            .unwrap_err()
            .to_string()
            .contains("centroid")
    );
    Ok(())
}

#[test]
fn exact_graph_checks_one_way_edges_independently_of_reverse_list() -> Result<()> {
    let vectors = ["[1,0]", "[0.8,0.6]", "[0,1]"]
        .into_iter()
        .enumerate()
        .map(|(i, v)| json!({"doc_id":i,"vector":v}))
        .collect::<Vec<_>>();
    let pair = |a, b, score, left, right| {
        json!({"source_doc_id":a,"target_doc_id":b,
        "similarity":score,"source_rank":left,"target_rank":right})
    };
    let ab = pair(0, 1, 0.8, 1, 1);
    let ac = pair(0, 2, 0.0, 2, 2);
    let bc = pair(1, 2, 0.6, 2, 1);
    let pairs = [ab.clone(), ac, bc.clone()];
    let graph = Graph::new(&vectors, &pairs)?;
    let mut one_way = bc.clone();
    one_way["source_rank"] = Value::Null;
    graph.verify(&[one_way, ab.clone()], 1, 0.6)?;
    assert!(
        graph
            .verify(std::slice::from_ref(&ab), 1, 0.6)
            .unwrap_err()
            .to_string()
            .contains("pair count")
    );
    for wrong in [bc.clone(), ab.clone()] {
        assert!(
            graph
                .verify(&[ab.clone(), wrong], 1, 0.6)
                .unwrap_err()
                .to_string()
                .contains("top-K")
        );
    }
    assert!(Graph::new(&vectors, &[ab.clone(), ab.clone(), bc.clone()]).is_err());
    assert!(Graph::new(&vectors, &[ab, pair(0, 2, 0.1, 2, 2), bc]).is_err());
    Ok(())
}

#[test]
fn confidence_gates_keep_ties_and_scores_and_count_type_exclusions_first() -> Result<()> {
    let scores = [0.5, 0.75, 0.875];
    let mut before = json!({
        "semantic_ner":scores.map(|score|json!({"entity_type":if score==0.75 {"LOC"} else {"ORG"},"score":score})),
        "semantic_sentiment":scores.map(|p|json!({"positive_score":p, "negative_score":1.0-p, "sentiment":"正向"})),
        "semantic_zero_shot":scores.map(|s|json!({"score":s,"label":"A"})),
        "semantic_stance":scores.map(|p|json!({"neutral":p,"entailment":1.0-p,"contradiction":0,"stance":"未表明"}))
    });
    let options = filters(&before)?;
    for row in before["semantic_sentiment"].as_array_mut().unwrap() {
        row["min_confidence"] = json!(0.0);
        row["withheld_reason"] = json!("");
    }
    let mut tables = before.clone();
    for row in tables["semantic_sentiment"].as_array_mut().unwrap() {
        row["min_confidence"] = json!(0.75);
    }
    tables["semantic_sentiment"][0]["withheld_reason"] = json!("最高分低于阈值");
    tables["semantic_ner"] = json!([before["semantic_ner"][2]]);
    tables["semantic_sentiment"][0]["sentiment"] = json!("待确认");
    tables["semantic_zero_shot"][0]["label"] = json!("待确认");
    tables["semantic_stance"][0]["stance"] = json!("待确认");
    let details = json!({
        "semantic_ner":{"entity_types":["ORG"],"excluded_types":1,"low_confidence":1},
        "semantic_sentiment":{"low_confidence":1},"semantic_zero_shot":{"low_confidence":1},
        "semantic_stance":{"low_confidence":1}
    });
    assert_eq!(
        verify(&before, &tables, &details, &options)?["entities"],
        json!({"excluded":1,"low":1,"retained":1})
    );
    let mut bad_audit = tables.clone();
    bad_audit["semantic_sentiment"][0]["withheld_reason"] = json!("");
    assert!(verify(&before, &bad_audit, &details, &options).is_err());
    tables["semantic_zero_shot"][1]["label"] = json!("待确认");
    assert!(
        verify(&before, &tables, &details, &options)
            .unwrap_err()
            .to_string()
            .contains("semantic_zero_shot")
    );
    tables["semantic_zero_shot"][1]["label"] = json!("A");
    tables["semantic_stance"][0]["neutral"] = json!(0);
    assert!(
        verify(&before, &tables, &details, &options)
            .unwrap_err()
            .to_string()
            .contains("semantic_stance")
    );
    before["semantic_ner"] = json!([]);
    assert!(
        filters(&before)
            .unwrap_err()
            .to_string()
            .contains("entity types")
    );
    Ok(())
}
