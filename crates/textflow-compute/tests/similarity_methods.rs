//! Public Compute and export contracts for the three sparse similarity methods.
use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Query, Report, SimilarityMethod, analyze, exchange};

fn request() -> Value {
    json!({
        "stage":"filtered",
        "documents":[
            {"doc_id":"z","filtered_tokens":["red red"," red ","blue","","\t"]},
            {"doc_id":"b","filtered_tokens":["blue red","blue"]},
            {"doc_id":"a","filtered_tokens":["blue","green"]},
            {"doc_id":"x","filtered_tokens":[" ",""]},
            {"doc_id":"m","filtered_tokens":[]}
        ],
        "options":{"frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "similarity":true,"min_similarity":0.0,"similarity_top_k":10}
    })
}

fn compute(request: &Value) -> Result<Report> {
    analyze(serde_json::from_value(request.clone())?)
}

fn pairs(report: &Report) -> Vec<(&str, &str, f64)> {
    report
        .tables
        .similarity_table
        .iter()
        .map(|r| (r.doc_id_a.as_ref(), r.doc_id_b.as_ref(), r.similarity))
        .collect()
}

#[test]
fn implicit_cosine_preserves_request_digest_and_uses_weighted_counts() -> Result<()> {
    let mut input = request();
    let baseline = compute(&input)?;
    input["options"]["similarity_method"] = "cosine".into();
    let explicit: Query = serde_json::from_value(input.clone())?;
    assert_eq!(explicit.options.similarity_method, SimilarityMethod::Cosine);
    assert!(
        serde_json::to_value(&explicit.options)?
            .get("similarity_method")
            .is_none()
    );
    let result = analyze(explicit)?;
    assert_eq!(result.input_sha256, baseline.input_sha256);
    assert_eq!(pairs(&result), pairs(&baseline));
    let red = (6_f64 / 3.).ln() + 1.;
    let blue = (6_f64 / 4.).ln() + 1.;
    let expected =
        (3. * red * red + 2. * blue * blue) / ((3. * red).hypot(blue) * red.hypot(2. * blue));
    let first = &result.tables.similarity_table[0];
    assert_eq!(first.similarity_method, "cosine");
    assert!((first.similarity - expected).abs() <= 0.0000005);
    input["options"]["similarity_method"] = "unknown".into();
    assert!(serde_json::from_value::<Query>(input).is_err());
    Ok(())
}

#[test]
fn cosine_at_one_keeps_parallel_rows_but_excludes_near_matches_and_zero_vectors() -> Result<()> {
    let mut input = request();
    let mut near = vec!["red"; 1000];
    near.extend(std::iter::repeat_n("blue", 999));
    input["documents"] = json!([
        {"doc_id":"a","filtered_tokens":["red","blue"]},
        {"doc_id":"b","filtered_tokens":["blue","red"]},
        {"doc_id":"c","filtered_tokens":["red","blue","red","blue","red","blue"]},
        {"doc_id":"d","filtered_tokens":near},
        {"doc_id":"e","filtered_tokens":[]},
        {"doc_id":"f","filtered_tokens":[""," "]}
    ]);
    // The 1000:999 row also displays as 1.000000 but is not proportional.
    input["options"]["min_similarity"] = 0.999999.into();
    let relaxed = compute(&input)?;
    let displayed = pairs(&relaxed);
    assert_eq!(displayed.len(), 6);
    assert!(displayed.iter().all(|p| p.2 == 1.));
    input["options"]["min_similarity"] = 1.0.into();
    assert_eq!(
        pairs(&compute(&input)?),
        [("a", "b", 1.), ("a", "c", 1.), ("b", "c", 1.)]
    );
    Ok(())
}

#[test]
fn sets_deduplicate_words_and_rank_nonempty_and_empty_pairs_globally() -> Result<()> {
    for (method, overlap) in [("jaccard", 0.333333), ("dice", 0.5)] {
        let mut input = request();
        input["options"]["similarity_method"] = method.into();
        let result = compute(&input)?;
        let rows = pairs(&result);
        assert_eq!(rows.len(), 10);
        assert_eq!(
            &rows[..3],
            &[("z", "b", 1.), ("b", "a", overlap), ("z", "a", overlap)]
        );
        assert!(rows[3..].iter().all(|p| p.2 == 0.));
        assert!(rows.contains(&("x", "m", 0.)));
        input["options"]["similarity_top_k"] = 2.into();
        assert_eq!(pairs(&compute(&input)?), rows[..2]);
        input["options"]["similarity_top_k"] = 10.into();
        input["options"]["min_similarity"] = 0.01.into();
        assert_eq!(pairs(&compute(&input)?), rows[..3]);
    }
    Ok(())
}

#[test]
fn empty_vocabulary_has_no_pairs_but_a_zero_threshold_keeps_empty_rows() -> Result<()> {
    for method in ["cosine", "jaccard", "dice"] {
        let mut input = request();
        input["options"]["similarity_method"] = method.into();
        input["documents"] = json!([
            {"doc_id":"z","filtered_tokens":[]},
            {"doc_id":"b","filtered_tokens":["", " ", "\t"]}
        ]);
        for threshold in [0., 0.01] {
            input["options"]["min_similarity"] = threshold.into();
            let empty = compute(&input)?;
            assert!(empty.tables.similarity_table.is_empty());
            assert_eq!(empty.operations["similarity_analysis"].output_count, 0);
        }

        input["documents"].as_array_mut().unwrap().extend([
            json!({"doc_id":"a","filtered_tokens":["solar"]}),
            json!({"doc_id":"c","filtered_tokens":["solar"]}),
        ]);
        input["options"]["min_similarity"] = 0.0.into();
        let mixed = compute(&input)?;
        assert_eq!(
            pairs(&mixed),
            [
                ("a", "c", 1.),
                ("b", "a", 0.),
                ("b", "c", 0.),
                ("z", "a", 0.),
                ("z", "b", 0.),
                ("z", "c", 0.),
            ]
        );
        assert_eq!(mixed.operations["similarity_analysis"].output_count, 6);
        input["options"]["min_similarity"] = 0.01.into();
        assert_eq!(pairs(&compute(&input)?), [("a", "c", 1.)]);
    }
    Ok(())
}

#[test]
fn set_threshold_is_inclusive_and_applied_before_rounding_to_six_decimals() -> Result<()> {
    for (method, extra) in [("jaccard", "green"), ("dice", "green yellow")] {
        // Intersection 2. Union 3 for Jaccard or total set sizes 6 for Dice.
        let mut input = request();
        input["documents"].as_array_mut().unwrap().truncate(2);
        input["documents"][1]["filtered_tokens"] = json!(["red", "blue", extra]);
        input["options"]["similarity_method"] = method.into();
        input["options"]["min_similarity"] = (2. / 3.).into();
        assert_eq!(pairs(&compute(&input)?), [("z", "b", 0.666667)]);
        input["options"]["min_similarity"] = 0.6666669.into();
        assert!(pairs(&compute(&input)?).is_empty());
    }
    Ok(())
}

#[test]
fn single_feature_projection_masks_both_numerator_and_denominator() -> Result<()> {
    for method in ["jaccard", "dice", "cosine"] {
        let mut input = request();
        input["documents"] = json!([
            {"doc_id":"a","filtered_tokens":["sun","sun","sun","red"]},
            {"doc_id":"b","filtered_tokens":["sun","sun","sun","blue"]},
            {"doc_id":"c","filtered_tokens":["red","blue"]}
        ]);
        input["options"]["similarity_method"] = method.into();
        input["options"]["min_similarity"] = 0.01.into();
        let unmasked = compute(&input)?;
        assert_eq!(pairs(&unmasked).len(), 3);
        input["options"]["feature_term_count"] = 1.into();
        let limited = compute(&input)?;
        assert_eq!(pairs(&limited), [("a", "b", 1.)]);
        input["options"]["branches"] = json!({"keyword_cluster_k":1});
        assert_eq!(pairs(&compute(&input)?), pairs(&unmasked));
        input["options"]["branches"]["similarity_feature_count"] = 1.into();
        let branch = compute(&input)?;
        assert_eq!(pairs(&branch), pairs(&limited));
        assert_eq!(
            branch.operations["similarity_analysis"].details["feature_limit"],
            1
        );
    }
    Ok(())
}

#[test]
fn shared_matrix_keeps_methods_separate_in_results_notes_and_csv() -> Result<()> {
    let mut input = request();
    input["options"]["similarity_method"] = "jaccard".into();
    input["options"]["min_similarity"] = 0.4.into();
    let mut second = input["options"].clone();
    second["similarity_method"] = "dice".into();
    second["similarity_top_k"] = 2.into();
    input["options"]["analysis_passes"] = json!([{
        "options":second, "bindings":[{"node_id":"overlap","operator":"similarity_analysis",
            "ordinal":2,"label":"Dice"}]
    }]);
    let result = compute(&input)?;
    assert!(result.batches.contains(&"shared_tfidf"));
    assert_eq!(pairs(&result), [("z", "b", 1.)]);
    let extra = &serde_json::to_value(&result.tables)?["similarity_table__2"];
    assert_eq!(extra[1]["similarity"], 0.5);
    let temp = tempfile::tempdir()?;
    let target = temp.path().join("sets");
    exchange::export(&result, &target)?;
    let notes = exchange::analysis_report(&result, "sets")?.notes;
    for (op, key, method, name, count, limit) in [
        (
            "similarity_analysis",
            "similarity_table",
            "jaccard",
            "Jaccard",
            1,
            10,
        ),
        ("@overlap", "similarity_table__2", "dice", "Dice", 2, 2),
    ] {
        let record = &result.operations[op];
        assert_eq!(record.output_count, count);
        assert_eq!(record.details["similarity_method"], method);
        assert_eq!(record.details["minimum"], 0.4);
        assert_eq!(record.details["limit"], limit);
        let note = notes.iter().find(|s| s.contains(name)).unwrap();
        assert!(note.contains("0.4") && note.contains(&format!("{limit} 对")));
        assert_eq!(note.contains("输出 2"), count == 2);
        let mut reader = csv::Reader::from_path(target.join(format!("{key}.csv")))?;
        let index = reader
            .headers()?
            .iter()
            .position(|h| h == "similarity_method")
            .unwrap();
        let rows = reader.records().collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows.len(), count);
        assert!(rows.iter().all(|row| &row[index] == method));
    }
    assert!(!notes.iter().any(|s| s.contains("余弦")));
    Ok(())
}
