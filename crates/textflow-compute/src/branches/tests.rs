use super::*;
use crate::{Query, Report, Snapshot};
use serde_json::{Value, json};

fn query() -> Query {
    serde_json::from_value(json!({
        "stage":"tokens",
        "documents":[
          {"doc_id":"x","title":"one","institution":"north","year":2020,"tokens":["red","red","moon","cloud"]},
          {"doc_id":"y","title":"two","institution":"north","year":2021,"tokens":["red","cloud","star","blue"]},
          {"doc_id":"z","title":"three","institution":"west","year":2022,"tokens":["star","green","blue","blue"]},
          {"doc_id":"o","title":"four","institution":"west","year":2022,"tokens":["moon","fog","fog"]}],
        "options":{"frequency":true,"term_document":true,"term_year":true,"cooccurrence":true,
          "min_cooccurrence":1,"similarity":true,"similarity_top_k":3,"min_similarity":0.,
          "keywords":true,"institution_keywords":true,"keyword_method":"tfidf",
          "document_clusters":true,"cluster_k":2,"keyword_clusters":true,"cluster_evaluation":true,
          "feature_terms":true,"include_tokens":true,"min_token_length":1}
    })).unwrap()
}

fn run(q: Query, cache: &BranchCache, id: &str, read: bool) -> Result<Report> {
    let cold = crate::analyze(serde_json::from_value(json!(q))?)?;
    let control = RunControl::default().with_branch_cache(cache, id, read);
    let r = Snapshot::capture(q, io::sink())?.analyze_cancellable(None, &control, |_, _| {})?;
    assert_eq!(
        json!(r.tables),
        json!(cold.tables),
        "row order and exact numeric values for {id}"
    );
    assert_eq!(json!(r.clusters), json!(cold.clusters));
    assert_eq!(r.input_sha256, cold.input_sha256);
    assert_eq!(r.preparation, cold.preparation);
    // A cache hit can eliminate the physical matrix build altogether.
    assert_eq!(
        r.operations
            .keys()
            .filter(|k| *k != "shared_tfidf")
            .collect::<Vec<_>>(),
        cold.operations
            .keys()
            .filter(|k| *k != "shared_tfidf")
            .collect::<Vec<_>>()
    );
    for (k, v) in cold.operations.iter().filter(|(k, _)| *k != "shared_tfidf") {
        let actual = &r.operations[k];
        assert_eq!(
            (actual.method, actual.input_count, actual.output_count),
            (v.method, v.input_count, v.output_count)
        );
    }
    Ok(r)
}

#[test]
fn keyword_cache_respects_the_legacy_mask_but_ignores_workflow_axes() -> Result<()> {
    use crate::tuning::FeatureRanking;
    let cache = BranchCache::default();
    let masked = |limit, ranking| {
        let mut query = query();
        query.options.feature_term_count = Some(limit);
        query.options.tuning.feature_ranking = ranking;
        query
    };
    let first = run(masked(1, FeatureRanking::Tfidf), &cache, "one", false)?;
    let three = run(masked(3, FeatureRanking::Tfidf), &cache, "three", true)?;
    assert_ne!(
        first.tables.keyword_result.len(),
        three.tables.keyword_result.len()
    );
    assert_eq!(three.checkpoints["frequency_statistics"], "one");
    assert!(!three.checkpoints.contains_key("keyword_extraction"));
    let ranked = run(masked(3, FeatureRanking::Coverage), &cache, "rank", true)?;
    assert!(
        !ranked
            .checkpoints
            .contains_key("institution_keyword_analysis")
    );
    let mut axes = masked(3, FeatureRanking::Coverage);
    axes.options.branches = Some(crate::VectorBranches {
        keyword_cluster_k: 2,
        similarity_feature_count: Some(2),
        institution_topic_from_tokens: false,
    });
    let flow = run(serde_json::from_value(json!(axes))?, &cache, "axes", true)?;
    assert!(!flow.checkpoints.contains_key("keyword_extraction"));
    axes.options.feature_term_count = Some(1);
    axes.options.tuning.feature_ranking = FeatureRanking::Mean;
    let changed = run(axes, &cache, "change-axes", true)?;
    assert_eq!(changed.checkpoints["keyword_extraction"], "axes");
    Ok(())
}

#[test]
fn only_pending_vector_passes_build_a_shared_matrix() -> Result<()> {
    let cache = BranchCache::default();
    let repeated = |limits: [usize; 3]| {
        let mut q = query();
        q.options = serde_json::from_value(json!({
            "similarity":true,"min_similarity":0.0,"similarity_top_k":limits[0],
            "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "min_token_length":1
        }))
        .unwrap();
        let first = q.options.clone();
        for (i, &limit) in limits.iter().enumerate().skip(1) {
            let mut other = first.clone();
            other.similarity_top_k = limit;
            q.options.analysis_passes.push(crate::AnalysisPass {
                options: other,
                bindings: vec![crate::AnalysisBinding {
                    node_id: format!("sim-{i}"),
                    operator: "similarity_analysis".into(),
                    ordinal: i + 1,
                    label: format!("Top {limit}"),
                }],
            });
        }
        q
    };
    let cold = run(repeated([1, 2, 3]), &cache, "all", false)?;
    assert_eq!(cold.operations["shared_tfidf"].details["readers"], 3);
    let warm = run(repeated([1, 2, 3]), &cache, "warm", true)?;
    assert_eq!(warm.checkpoints.len(), 3);
    assert!(!warm.operations.contains_key("shared_tfidf"));
    assert!(!warm.batches.contains(&"shared_tfidf"));
    assert!(!warm.parallel_branches);
    let partial = run(repeated([1, 4, 3]), &cache, "single", true)?;
    assert!(!partial.operations.contains_key("shared_tfidf"));
    assert_eq!(partial.checkpoints["@sim-2"], "all");
    assert!(!partial.checkpoints.contains_key("@sim-1"));
    let two = run(repeated([1, 5, 6]), &cache, "two", true)?;
    assert_eq!(two.operations["shared_tfidf"].details["readers"], 2);
    assert_eq!(two.checkpoints["similarity_analysis"], "all");
    Ok(())
}

#[test]
fn individual_consumers_share_work_but_only_exact_inputs_and_scopes_can_hit() -> Result<()> {
    let cache = BranchCache::default();
    let a = run(query(), &cache, "base", false)?;
    assert!(a.checkpoints.is_empty());
    let mut change = query();
    change.options.tuning.frequency_min_tf = 3;
    let b = run(change, &cache, "cut", true)?;
    assert!(!b.checkpoints.contains_key("frequency_statistics"));
    for name in [
        "term_document_analysis",
        "term_year_analysis",
        "document_clustering",
        "cluster_evaluation",
        "cooccurrence_analysis",
        "keyword_extraction",
        "institution_keyword_analysis",
    ] {
        assert_eq!(b.checkpoints[name], "base", "{name}");
    }
    let mut keyword = query();
    keyword.options.top_k_per_doc = 1;
    let c = run(keyword, &cache, "keywords", true)?;
    assert_eq!(c.checkpoints["frequency_statistics"], "base");
    assert_eq!(c.checkpoints["keyword_clustering"], "base");
    assert!(!c.checkpoints.contains_key("institution_keyword_analysis"));
    let mut vector = query();
    vector.options.cluster_k = 3;
    let d = run(vector, &cache, "clusters", true)?;
    assert_eq!(d.checkpoints["keyword_extraction"], "base");
    assert!(!d.checkpoints.contains_key("document_clustering"));
    let mut global = query();
    global.options.min_term_frequency = 2;
    assert!(
        run(global, &cache, "threshold", true)?
            .checkpoints
            .is_empty()
    );
    let mut order = query();
    order.documents.swap(0, 1);
    assert!(run(order, &cache, "order", true)?.checkpoints.is_empty());
    let mut metadata = json!(query());
    metadata["documents"][2]["year"] = 2023.into();
    assert!(
        run(serde_json::from_value(metadata)?, &cache, "metadata", true)?
            .checkpoints
            .is_empty()
    );
    assert!(run(query(), &cache, "force", false)?.checkpoints.is_empty());
    Ok(())
}

#[test]
fn repeated_sibling_has_its_own_key_and_audited_publication() -> Result<()> {
    let cache = BranchCache::default();
    let repeated = |n: usize| -> Result<Query> {
        let mut flow = query();
        let mut other = query().options;
        other.tuning.frequency_min_tf = n;
        flow.options.analysis_passes.push(crate::AnalysisPass {
            options: other,
            bindings: vec![crate::AnalysisBinding {
                node_id: "freq-b".into(),
                operator: "frequency_statistics".into(),
                ordinal: 2,
                label: "另一份词频".into(),
            }],
        });
        Ok(flow)
    };
    run(repeated(3)?, &cache, "a", false)?;
    let b = run(repeated(2)?, &cache, "b", true)?;
    assert_eq!(b.checkpoints["frequency_statistics"], "a");
    assert!(!b.checkpoints.contains_key("@freq-b"));
    let c = run(repeated(3)?, &cache, "c", true)?;
    assert_eq!(c.checkpoints["@freq-b"], "a");
    assert_eq!(
        c.operations["@freq-b"].details["output_ordinal"],
        Value::from(2)
    );
    let mut partial = repeated(3)?;
    partial.options.analysis_passes[0]
        .options
        .tuning
        .document_min_count = 2;
    let d = run(partial, &cache, "d", true)?;
    assert_eq!(d.checkpoints["@freq-b"], "a");
    assert_eq!(d.operations["@freq-b"].duration_ms, 0.);
    Ok(())
}

#[test]
fn focused_consumers_and_their_candidate_set_have_the_same_lifetime() -> Result<()> {
    for source in ["keywords", "feature_terms"] {
        let cache = BranchCache::default();
        let focused = |cap: usize| -> Result<Query> {
            let mut q = json!(query());
            q["options"]["focus"] = json!({"from":source,"consumers":["cooccurrence_analysis","frequency_statistics"],"max_terms":cap});
            Ok(serde_json::from_value(q)?)
        };
        run(focused(2)?, &cache, "a", false)?;
        let a = run(focused(3)?, &cache, "b", true)?;
        for key in [
            "frequency_statistics",
            "cooccurrence_analysis",
            "focus_terms",
        ] {
            assert!(!a.checkpoints.contains_key(key), "{key}");
        }
        for key in ["term_document_analysis", "term_year_analysis"] {
            assert_eq!(a.checkpoints[key], "a");
        }
        let mut other = focused(2)?;
        other.options.tuning.document_min_count = 2;
        let b = run(other, &cache, "c", true)?;
        assert_eq!(b.checkpoints["focus_terms"], "a");
        assert!(!b.checkpoints.contains_key("term_document_analysis"));
    }
    Ok(())
}

#[test]
fn dynamic_checkpoint_keeps_column_order_exact_floats_and_the_live_result_on_overflow() {
    let mut data = Computed::default();
    data.tables.extra.insert(
        "scores",
        vec![json!({"z":-0.0,"a":0.100000000000003,"id":u64::MAX,
        "nested":[null,false,{"q":"中","p":f64::from_bits(1)}]})],
    );
    let expected = serde_json::to_vec(&data).unwrap();
    let (packed, _) = Packed::capture(&mut data).unwrap();
    assert!(packed.typed.tables.extra.is_empty());
    assert_eq!(serde_json::to_vec(&data).unwrap(), expected);
    assert_eq!(
        serde_json::to_vec(&packed.restore().unwrap()).unwrap(),
        expected
    );
    data.tables
        .extra
        .insert("large", vec![json!("x".repeat(ENTRY))]);
    assert!(Packed::capture(&mut data).is_none());
    assert_eq!(data.tables.extra["large"][0].as_str().unwrap().len(), ENTRY);
    assert_eq!(data.tables.extra["scores"].len(), 1);
}
