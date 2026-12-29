//! Test the JSON request -> shared engine -> published tables path. Kernel
//! tests already cover the default algorithms on their native data structures.
use crate::{Report, analyze};
use anyhow::Result;
use serde_json::{Value, json};

fn documents(rows: &[(i64, &str)]) -> Value {
    Value::Array(
        rows.iter()
            .enumerate()
            .map(|(id, (year, tokens))| {
                json!({"doc_id":format!("doc{id}"),"year":year,
            "filtered_tokens":tokens.split_whitespace().collect::<Vec<_>>()})
            })
            .collect(),
    )
}

fn run(documents: &Value, options: Value) -> Result<Report> {
    analyze(serde_json::from_value(
        json!({"stage":"filtered","documents":documents,"options":options}),
    )?)
}

fn stats() -> Value {
    documents(&[
        (2020, "solo solo solo solo solo solo common tie"),
        (2020, "rare rare common tie"),
        (2021, "rare rare common next"),
        (2021, "common common next next"),
    ])
}

#[test]
fn frequency_view_orders_and_thresholds_do_not_filter_other_tables() -> Result<()> {
    let docs = stats();
    let original = run(&docs, json!({}))?;
    assert_eq!(original.tables.frequency_table[0].term, "solo");
    let ordered = run(&docs, json!({"tuning":{"frequency_sort":"coverage"}}))?;
    assert_eq!(ordered.tables.frequency_table[0].term, "common");
    let coverage = run(
        &docs,
        json!({"tuning":{
            "frequency_sort":"coverage","frequency_min_tf":4,"frequency_min_df":2
        }}),
    )?;
    let freq = &coverage.tables.frequency_table;
    assert_eq!(
        freq.iter().map(|r| r.term.as_str()).collect::<Vec<_>>(),
        ["common", "rare"]
    );
    assert_eq!((freq[0].tf, freq[0].df), (5, 4));
    assert_eq!(freq[0].ratio, 5. / 20.);
    assert_eq!(freq.iter().map(|r| r.tf).sum::<usize>(), 9);
    assert!(
        freq.iter()
            .all(|r| r.retained_tokens == 20 && r.documents_in_scope == 4)
    );
    assert_eq!(freq[0].coverage_ratio, 1.);
    assert_eq!(freq[1].coverage_ratio, 0.5);
    let avg = run(&docs, json!({"tuning":{"frequency_sort":"average"}}))?;
    assert_eq!(
        avg.tables
            .frequency_table
            .iter()
            .map(|r| r.term.as_str())
            .collect::<Vec<_>>(),
        ["solo", "rare", "next", "common", "tie"]
    );
    for key in [
        "term_document_table",
        "term_year_table",
        "cooccurrence_table",
    ] {
        assert_eq!(
            coverage.tables.view(key, usize::MAX)?,
            original.tables.view(key, usize::MAX)?
        );
    }
    Ok(())
}

#[test]
fn document_and_year_limits_reset_per_group_after_screening() -> Result<()> {
    let docs = stats();
    let original = run(&docs, json!({}))?;
    let tuned = run(
        &docs,
        json!({"tuning":{
            "document_min_count":2,"document_term_limit":1,
            "annual_min_tf":2,"annual_min_df":2,"annual_term_limit":1
        }}),
    )?;
    let mut within = tuned
        .tables
        .term_document_table
        .iter()
        .map(|r| (r.doc_id.as_ref(), r.term.as_ref(), r.term_count_in_doc))
        .collect::<Vec<_>>();
    within.sort_unstable();
    assert_eq!(
        within,
        [
            ("doc0", "solo", 6),
            ("doc1", "rare", 2),
            ("doc2", "rare", 2),
            ("doc3", "common", 2)
        ]
    );
    let years = &tuned.tables.term_year_table;
    assert_eq!(years.len(), 2);
    assert!(
        years
            .iter()
            .all(|r| &*r.term == "common" && r.df_in_year == 2)
    );
    let y = years.iter().find(|r| r.year == 2020).unwrap();
    assert_eq!(y.ratio_in_year, 2. / 12.);
    assert_eq!(years.iter().find(|r| r.year == 2021).unwrap().tf_in_year, 3);
    let min_only = run(
        &docs,
        json!({"tuning":{"document_min_count":2,"annual_min_tf":3}}),
    )?;
    assert_eq!(min_only.tables.term_document_table.len(), 5);
    assert_eq!(min_only.tables.term_year_table.len(), 3);
    assert_eq!(
        json!(tuned.tables.frequency_table),
        json!(original.tables.frequency_table)
    );
    Ok(())
}

// A--B--C forms a triangle with one heavy A--C edge. The C--D--E tail
// supplies both a missing link with one common neighbour and a zero-score one.
fn graph(tuning: Value) -> Result<Report> {
    let docs = documents(&[
        (2021, "alpha charlie"),
        (2021, "alpha charlie"),
        (2021, "alpha charlie"),
        (2021, "alpha charlie"),
        (2021, "alpha charlie"),
        (2021, "alpha bravo"),
        (2021, "bravo charlie"),
        (2021, "charlie delta"),
        (2021, "charlie delta"),
        (2021, "delta echo"),
    ]);
    run(
        &docs,
        json!({
            "cooccurrence_window":2,"min_cooccurrence":1,
            "network":{
                "graph_metrics":true, "main_path_mode":"cooccurrence_backbone",
                "community_method":"greedy_modularity", "link_prediction_top_n":10
            },"tuning":tuning
        }),
    )
}

#[test]
fn pair_score_does_not_reweight_graph_and_limit_controls_its_input() -> Result<()> {
    let standard = graph(json!({}))?;
    assert_eq!(standard.tables.cooccurrence_table[0].cooccurrence_count, 5);
    assert_eq!(standard.tables.cooccurrence_table[0].score, 1.7918);
    let raw = graph(json!({"cooccurrence_score":"count"}))?;
    assert_eq!(raw.tables.cooccurrence_table[0].score, 5.);
    for key in ["graph_edge_table", "graph_metric_table"] {
        assert_eq!(raw.tables.extra[key], standard.tables.extra[key]);
    }
    let kept = graph(json!({"cooccurrence_score":"share","pair_limit":2}))?;
    let pairs = &kept.tables.cooccurrence_table;
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0].score, 5. / 7.);
    assert_eq!(pairs[1].score, 2. / 7.);
    assert_eq!(kept.tables.extra["graph_edge_table"].len(), 2);
    assert_eq!(kept.tables.extra["graph_node_table"].len(), 3);
    Ok(())
}

fn metric<'a>(r: &'a Report, term: &str) -> &'a Value {
    r.tables.extra["graph_metric_table"]
        .iter()
        .find(|row| row["term"] == term)
        .unwrap()
}

#[test]
fn binary_edges_and_unweighted_betweenness_are_distinct_operations() -> Result<()> {
    let original = graph(json!({}))?;
    let binary = graph(json!({"binary_edges":true}))?;
    let unweighted = graph(json!({"unweighted_paths":true}))?;
    assert!(
        binary.tables.extra["graph_edge_table"]
            .iter()
            .all(|r| r["weight"] == 1)
    );
    assert_eq!(
        json!(binary.tables.cooccurrence_table),
        json!(original.tables.cooccurrence_table)
    );
    assert_eq!(
        unweighted.tables.extra["graph_edge_table"],
        original.tables.extra["graph_edge_table"]
    );
    assert!(metric(&original, "bravo")["betweenness"].as_f64().unwrap() > 0.);
    assert_eq!(metric(&binary, "bravo")["betweenness"], 0.);
    assert_eq!(metric(&unweighted, "bravo")["betweenness"], 0.);
    assert_eq!(
        metric(&original, "charlie")["pagerank"],
        metric(&unweighted, "charlie")["pagerank"]
    );
    let uniform = graph(json!({"pagerank_damping":0.}))?;
    assert!(
        uniform.tables.extra["graph_metric_table"]
            .iter()
            .all(|r| r["pagerank"] == 0.2)
    );
    let once = graph(json!({"pagerank_iterations":1}))?;
    // Start uniformly. B contributes 1/2 and C contributes 5/8 to A.
    assert_eq!(metric(&once, "alpha")["pagerank"], 0.22125);
    assert_ne!(
        metric(&once, "alpha")["pagerank"],
        metric(&original, "alpha")["pagerank"]
    );
    Ok(())
}

fn prediction(r: &Report, left: &str, right: &str) -> f64 {
    let link = r.tables.extra["link_prediction_table"]
        .iter()
        .find(|row| {
            (row["term_a"] == left && row["term_b"] == right)
                || (row["term_a"] == right && row["term_b"] == left)
        })
        .unwrap();
    link["score"].as_f64().unwrap()
}

#[test]
fn link_denominators_and_network_cutoffs_apply_to_their_own_outputs() -> Result<()> {
    let all = graph(json!({}))?;
    assert_eq!(prediction(&all, "charlie", "echo"), 0.333333);
    assert_eq!(prediction(&all, "alpha", "echo"), 0.);
    assert_eq!(all.tables.extra["link_prediction_table"].len(), 5);
    let dice = graph(json!({"link_metric":"dice","link_min_common":1}))?;
    assert_eq!(prediction(&dice, "charlie", "echo"), 0.5);
    assert_eq!(dice.tables.extra["link_prediction_table"].len(), 3);
    let overlap = graph(json!({"link_metric":"overlap","community_min_size":6,"path_limit":1}))?;
    assert_eq!(prediction(&overlap, "charlie", "echo"), 1.);
    assert_eq!(
        overlap.tables.extra["graph_metric_table"],
        all.tables.extra["graph_metric_table"]
    );
    assert_eq!(all.tables.extra["community_table"].len(), 5);
    assert!(overlap.tables.extra["community_table"].is_empty());
    assert!(all.tables.extra["main_path_table"].len() > 1);
    assert_eq!(
        overlap.tables.extra["main_path_table"],
        all.tables.extra["main_path_table"][..1]
    );
    let none = graph(json!({"link_min_common":2}))?;
    assert!(none.tables.extra["link_prediction_table"].is_empty());
    Ok(())
}

fn vectors() -> Value {
    documents(&[
        (2020, "rail rail rail train common"),
        (2021, "station station train rail common"),
        (2020, "rail train station common"),
        (2021, "lake lake lake water common"),
        (2021, "water river common"),
        (2022, "lake river water water common"),
        (2021, "isolated isolated"),
    ])
}

fn vector_options(tuning: Value) -> Value {
    json!({
        "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
        "document_clusters":true,"keyword_clusters":true,"cluster_k":2,
        "feature_terms":true, "tuning":tuning
    })
}

#[test]
fn feature_orders_remain_local_when_standalone_passes_share_an_uncapped_matrix() -> Result<()> {
    let docs = vectors();
    let options = |mode: &str| {
        json!({
            "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "feature_terms":true,"tuning":{"feature_ranking":mode}
        })
    };
    let mut combined = options("coverage");
    let coverage = run(&docs, combined.clone())?;
    let mean = run(&docs, options("mean"))?;
    let first = &coverage.tables.selected_feature_terms[0];
    assert_eq!((first.term.as_str(), first.score), ("common", 6.));
    let first = &mean.tables.selected_feature_terms[0];
    assert_eq!((first.term.as_str(), first.score), ("isolated", 1.));
    combined["analysis_passes"] = json!([{
        "options":options("mean"),
        "bindings":[{"node_id":"mean","operator":"feature_term_selection","ordinal":2,"label":"篇均"}]
    }]);
    let both = run(&docs, combined)?;
    assert_eq!(both.operations["shared_tfidf"].details["readers"], 2);
    for (key, reference) in [
        ("selected_feature_terms", coverage),
        ("selected_feature_terms__2", mean),
    ] {
        assert_eq!(
            both.tables.view(key, usize::MAX)?,
            reference
                .tables
                .view("selected_feature_terms", usize::MAX)?
        );
    }
    Ok(())
}

#[test]
fn workflow_feature_mask_follows_local_ranking_only_at_its_consumer() -> Result<()> {
    let docs = vectors();
    let options = |mode: &str| {
        let mut opts = vector_options(json!({"feature_ranking":mode}));
        opts["feature_term_count"] = json!(2);
        opts["similarity"] = json!(true);
        opts["min_similarity"] = json!(0.);
        opts["branches"] = json!({"keyword_cluster_k":2,"similarity_feature_count":3});
        opts
    };
    let mut combined = options("coverage");
    let a = run(&docs, combined.clone())?;
    let b = run(&docs, options("mean"))?;
    assert_ne!(
        json!(a.tables.keyword_cluster_result),
        json!(b.tables.keyword_cluster_result)
    );
    assert_eq!(
        json!(a.tables.similarity_table),
        json!(b.tables.similarity_table)
    );
    assert_eq!(
        json!(a.tables.clustering_result),
        json!(b.tables.clustering_result)
    );
    for report in [&a, &b] {
        let mut expected = report
            .tables
            .selected_feature_terms
            .iter()
            .filter(|r| r.selected)
            .map(|r| r.term.as_str())
            .collect::<Vec<_>>();
        let mut actual = report
            .tables
            .keyword_cluster_result
            .iter()
            .map(|r| r.term.as_str())
            .collect::<Vec<_>>();
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(expected.len(), 2);
        assert_eq!(actual, expected);
    }
    let bindings = [
        ("feature_term_selection", "selected_feature_terms"),
        ("keyword_clustering", "keyword_cluster_result"),
        ("document_clustering", "clustering_result"),
        ("similarity_analysis", "similarity_table"),
    ];
    let nodes =
        bindings.map(|(op, key)| json!({"node_id":key,"operator":op,"ordinal":2,"label":"篇均"}));
    combined["analysis_passes"] = json!([{"options":options("mean"),"bindings":nodes}]);
    let both = run(&docs, combined)?;
    assert_eq!(both.operations["shared_tfidf"].details["readers"], 2);
    for (_, key) in bindings {
        assert_eq!(
            both.tables.view(key, usize::MAX)?,
            a.tables.view(key, usize::MAX)?
        );
        assert_eq!(
            both.tables.view(&format!("{key}__2"), usize::MAX)?,
            b.tables.view(key, usize::MAX)?
        );
    }
    Ok(())
}

#[test]
fn clustering_weight_iteration_and_label_controls_do_not_cross_axes() -> Result<()> {
    let docs = vectors();
    let original = run(&docs, vector_options(json!({})))?;
    for weight in ["sqrt", "binary"] {
        let documents = run(
            &docs,
            vector_options(json!({
                "document_weight":weight,"document_label_terms":1,"document_iterations":1
            })),
        )?;
        assert_eq!(documents.clusters.documents.as_ref().unwrap().iterations, 1);
        assert!(
            documents
                .tables
                .clustering_result
                .iter()
                .all(|r| !r.topic_label.contains(" / "))
        );
        assert!(
            documents
                .tables
                .clustering_result
                .iter()
                .zip(&original.tables.clustering_result)
                .any(|(a, b)| a.x != b.x || a.y != b.y)
        );
        assert_eq!(
            json!(documents.tables.keyword_cluster_result),
            json!(original.tables.keyword_cluster_result)
        );
        let terms = run(
            &docs,
            vector_options(json!({
                "keyword_weight":weight,"keyword_label_terms":1,"keyword_iterations":1
            })),
        )?;
        let info = terms.clusters.terms.as_ref().unwrap();
        assert_eq!(info.iterations, 1);
        assert_eq!(
            terms
                .tables
                .keyword_cluster_result
                .iter()
                .filter(|r| r.is_label_term)
                .count(),
            info.groups
        );
        assert!(
            terms
                .tables
                .keyword_cluster_result
                .iter()
                .all(|r| !r.topic_label.contains(" / "))
        );
        assert!(terms.tables.keyword_cluster_result.iter().any(|r| {
            original.tables.keyword_cluster_result.iter().any(|other| {
                r.term == other.term && r.distance_to_centroid != other.distance_to_centroid
            })
        }));
        assert_eq!(
            json!(terms.tables.clustering_result),
            json!(original.tables.clustering_result)
        );
    }
    Ok(())
}

#[test]
fn evaluation_samples_real_points_and_keeps_model_coordinates_immutable() -> Result<()> {
    let mut docs = vectors();
    docs.as_array_mut().unwrap().pop();
    let evaluate = |tuning| {
        let mut options = vector_options(tuning);
        options["cluster_evaluation"] = json!(true);
        run(&docs, options)
    };
    let full = evaluate(json!({}))?;
    let exhaustive = evaluate(json!({"silhouette_samples":1000}))?;
    let key = "cluster_evaluation_table";
    assert_eq!(full.tables.extra[key].len(), 3);
    assert_eq!(full.tables.extra[key], exhaustive.tables.extra[key]);
    assert_eq!(
        exhaustive.operations["cluster_evaluation"].details["silhouette_samples"],
        6
    );
    let mut samples = vec![];
    for metric in ["euclidean", "manhattan"] {
        let sample = evaluate(
            json!({"evaluation_distance":metric,"silhouette_samples":1,"cluster_breakdown":false}),
        )?;
        assert_eq!(sample.tables.extra[key].len(), 1);
        assert_eq!(
            json!(sample.tables.clustering_result),
            json!(full.tables.clustering_result)
        );
        assert_eq!(
            sample.operations["cluster_evaluation"].details["silhouette_samples"],
            1
        );
        // With two clusters, the only other cluster is necessarily the
        // closest. The one-point stratified sample uses the centre index.
        let points = &full.tables.clustering_result;
        let p = &points[points.len() / 2];
        let mut distances = [Vec::new(), Vec::new()];
        for q in points.iter().filter(|q| q.doc_id != p.doc_id) {
            let dx = (p.x - q.x).abs();
            let dy = (p.y - q.y).abs();
            let d = if metric == "manhattan" {
                dx + dy
            } else {
                dx.hypot(dy)
            };
            distances[usize::from(q.cluster_id != p.cluster_id)].push(d);
        }
        let [same, other] = distances.map(|v| v.iter().sum::<f64>() / v.len() as f64);
        let expected = (other - same) / other.max(same);
        let actual = sample.tables.extra[key][0]["silhouette_score"]
            .as_f64()
            .unwrap();
        assert!((expected - actual).abs() <= 0.000_000_51);
        samples.push(actual);
    }
    assert_ne!(samples[0], samples[1]);
    Ok(())
}

#[test]
fn evaluation_cannot_gate_on_trivial_partitions_and_reports_actual_replicates() -> Result<()> {
    let key = "cluster_evaluation_table";
    for (words, k) in [(["x", "x", "x"], 2), (["x", "y", "z"], 3)] {
        let docs = documents(&words.map(|word| (2020, word)));
        for (metric, op, threshold) in [
            ("davies_bouldin_score", "lte", 0.1),
            ("silhouette_score", "gte", 0.0),
            ("stability_ari", "gte", 0.8),
        ] {
            let report = run(
                &docs,
                json!({
                    "document_clusters":true,"cluster_evaluation":true,"cluster_k":k,
                    "tuning":{"evaluation_space":"tfidf","evaluation_distance":"cosine","stability_runs":3,"evaluation_k_values":"2-3"},
                    "table_steps":[{"inputs":{"metric_table_in":key,"payload_in":"clustering_result"},
                    "action":{"step":"result_gate","config":{"metric_name":metric,"operator":op,"threshold":threshold}}}]
                }),
            )?;
            let tables = &report.tables.extra;
            let details = &report.operations["cluster_evaluation"].details;
            let total = &tables[key][0];
            assert!(total[metric].is_null());
            assert_eq!(total["sample_count"], 0);
            assert_eq!(total["stability_runs"], 0);
            assert_eq!(details["requested_stability_runs"], 3);
            assert_eq!(details["stability_runs"], 0);
            assert_eq!(details["stability_total_runs"], if k == 2 { 0 } else { 3 });
            if k == 3 {
                let other = tables[key].last().unwrap();
                assert_eq!(other["row_type"], "candidate");
                assert_eq!(other["requested_k"], 2);
                assert!(other[metric].is_number());
            }
            assert!(tables["result_gate_summary"][0]["observed_value"].is_null());
            assert_eq!(tables["result_gate_summary"][0]["passed"], false);
            assert_eq!(tables["blocked_table"].len(), 3);
            assert!(tables["passed_table"].is_empty());
        }
    }
    Ok(())
}

#[test]
fn evaluation_separates_empty_inputs_from_valid_zero_scores_and_preserves_weights() -> Result<()> {
    let evaluate = |words: &[(i64, &str)], weight: &str, space: &str| {
        run(
            &documents(words),
            json!({
                "document_clusters":true,"cluster_evaluation":true,"cluster_k":2,"feature_term_count":2,
                "tuning":{"evaluation_space":space,"evaluation_distance":"cosine","document_weight":weight,
                "evaluation_seed":901,"stability_runs":3,"evaluation_k_values":"2-3"}
            }),
        )
    };
    let key = "cluster_evaluation_table";
    let empty = evaluate(&[(2020, ""); 3], "tfidf", "tfidf")?;
    let inactive = &empty.operations["cluster_evaluation"].details;
    assert!(empty.tables.extra[key].is_empty());
    assert_eq!(inactive["population"], 0);
    assert_eq!(inactive["excluded_empty"], 3);
    assert_eq!(inactive["requested_stability_runs"], 3);
    assert_eq!(inactive["stability_runs"], 0);
    assert_eq!(inactive["stability_total_runs"], 0);
    assert_eq!(inactive["evaluated_ks"], json!([]));
    assert!(!empty.clusters.documents.as_ref().unwrap().converged);
    let notes = crate::exchange::analysis_report(&empty, "复核")?
        .notes
        .join(" ");
    assert!(notes.contains("没有有效文档") && notes.contains("未执行稳定性复算"));
    assert!(!notes.contains("已收敛") && !notes.contains("散点图"));
    let docs =
        ["alpha", "alpha", "beta", "beta", "orange", "purple", "red"].map(|word| (2020, word));
    let branch = run(
        &documents(&docs),
        json!({
            "document_clusters":true,"cluster_evaluation":true,"cluster_k":2,"feature_term_count":2,
            "branches":{"keyword_cluster_k":2,"similarity_feature_count":1},
            "tuning":{"evaluation_space":"tfidf","silhouette_samples":1}
        }),
    )?;
    let independent = &branch.operations["cluster_evaluation"].details;
    assert_eq!(independent["active_features"], 5);
    assert_eq!(independent["population"], 7);
    assert_eq!(independent["sampled_clusters"], 1);
    assert_eq!(branch.tables.extra[key][0]["evaluation_dimensions"], 5);
    assert_eq!(branch.tables.extra[key][0]["sample_count"], 1);
    let mut hashes = std::collections::HashSet::new();
    for space in ["tfidf", "projection"] {
        for (weight, label) in [
            ("binary", "词项出现与否"),
            ("sqrt", "TF-IDF 平方根"),
            ("tfidf", "TF-IDF"),
        ] {
            let report = evaluate(&docs, weight, space)?;
            assert!(hashes.insert(report.input_sha256.clone()));
            let details = &report.operations["cluster_evaluation"].details;
            assert_eq!(details["matrix_width"], 5);
            assert_eq!(details["active_features"], 2);
            assert_eq!(details["population"], 4);
            assert_eq!(details["excluded_empty"], 3);
            assert_eq!(details["stability_runs"], 3);
            assert_eq!(details["stability_total_runs"], 6);
            assert_eq!(details["evaluated_ks"], json!([3]));
            let total = &report.tables.extra[key][0];
            assert_eq!(total["evaluation_dimensions"], 2);
            assert_eq!(total["silhouette_score"], 1.);
            assert_eq!(total["davies_bouldin_score"], 0.);
            assert_eq!(total["stability_ari"], 1.);
            let fit = report.clusters.documents.as_ref().unwrap();
            assert_eq!(total["iterations"], fit.iterations);
            assert_eq!(total["converged"], fit.converged);
            let notes = crate::exchange::analysis_report(&report, "复核")?
                .notes
                .join(" ");
            for term in [
                label,
                "余弦距离",
                "2 个词项",
                "筛选前 5 个",
                "排除 3 篇",
                "实际复算 3 次",
                "含候选共 6 次",
                "种子 901",
            ] {
                assert!(notes.contains(term), "{term}: {notes}");
            }
            if weight != "tfidf" {
                assert!(!notes.contains("TF-IDF 特征空间"));
            }
        }
    }
    Ok(())
}

#[test]
fn evaluation_reproduces_the_projection_rank_reversal_and_refits_only_on_request() -> Result<()> {
    let docs = [
        ("solar wind energy", 5),
        ("rail road traffic", 4),
        ("lithium battery power", 3),
        ("plant forest soil", 3),
        ("language machine learning", 3),
    ]
    .into_iter()
    .flat_map(|(body, n)| {
        ["design", "testing", "review", "evidence", "survey"]
            .into_iter()
            .take(n)
            .map(move |suffix| format!("{body} {suffix}"))
    })
    .enumerate()
    .map(|(i, text)| json!({"doc_id":format!("D{}",i+1),"raw_text":text}))
    .collect::<Vec<_>>();
    let eval = |space: &str, metric: &str, stability: usize| -> Result<Report> {
        analyze(serde_json::from_value(
            json!({"stage":"raw","documents":docs,"options":{
            "cluster_k":3,"cluster_evaluation":true,"document_clusters":true,"include_tokens":true,
            "tuning":{"evaluation_space":space,"evaluation_distance":metric,"evaluation_k_values":"3,4,5",
                "stability_runs":stability,"evaluation_seed":8}}}),
        )?)
    };
    let table = "cluster_evaluation_table";
    let xy = eval("projection", "euclidean", 0)?;
    let main = &xy.tables.extra[table];
    assert_eq!(main.len(), 6);
    assert_eq!(main[0]["silhouette_score"], 0.963182);
    assert_eq!(main[1]["silhouette_score"], 0.946842);
    assert_eq!(main[2]["silhouette_score"], 0.946138);
    assert_eq!(main[3]["silhouette_score"], 0.979835);
    assert_eq!(main[4]["silhouette_score"], 0.593343);
    assert_eq!(main[5]["silhouette_score"], 0.972775);
    assert_eq!(
        main.iter().filter(|r| r["row_type"] == "overall").count(),
        1
    );
    for (metric, scores) in [
        ("euclidean", [0.296168, 0.389215, 0.498786]),
        ("cosine", [0.452745, 0.586851, 0.746062]),
    ] {
        let report = eval("tfidf", metric, 4)?;
        let rows = &report.tables.extra[table];
        assert_eq!(rows, &eval("tfidf", metric, 4)?.tables.extra[table]);
        assert_eq!(
            json!(xy.tables.clustering_result),
            json!(report.tables.clustering_result)
        );
        for (ii, j) in [0, 4, 5].into_iter().enumerate() {
            assert_eq!(rows[j]["requested_k"], ii + 3);
            assert_eq!(rows[j]["silhouette_score"], scores[ii]);
            assert!(rows[j]["stability_ari"].is_number());
            assert_eq!(rows[j]["sample_count"], 18);
            assert!(rows[j]["weakest_doc_id"].is_string());
        }
        let details = &report.operations["cluster_evaluation"].details;
        assert_eq!(details["space"], "tfidf");
        assert_eq!(details["stability_trials"].as_array().unwrap().len(), 12);
        assert_eq!(details["stability_trials"][0]["seed"], 8);
        assert_eq!(details["stability_trials"][3]["seed"], 11);
    }
    Ok(())
}

#[test]
fn technology_windows_are_nonoverlapping_and_do_not_trim_the_source_years() -> Result<()> {
    let docs = documents(&[
        (2019, "root root root root root"),
        (2020, "root"),
        (2022, "root root"),
        (2023, "root"),
        (2024, "root root root"),
        (2025, "root root root root root"),
        (2026, "root root"),
        (2027, "root root root root root root"),
    ]);
    let evaluate = |tuning| {
        run(
            &docs,
            json!({
                "technology":{"indicator_current_year":2026},"tuning":tuning
            }),
        )
    };
    let original = evaluate(json!({}))?;
    let key = "technology_indicator_table";
    let baseline = &original.tables.extra[key][0];
    assert_eq!(baseline["recent_tf"], 10);
    assert_eq!(baseline["baseline_tf"], 9);
    for (recent, prior, a, b, growth) in [
        (1, 2, 2, 8, 0.3333),
        (2, 1, 7, 3, 2.),
        (100, 100, 19, 0, 20.),
    ] {
        let adjusted = evaluate(json!({"recent_years":recent,"baseline_years":prior}))?;
        assert_eq!(
            json!(adjusted.tables.term_year_table),
            json!(original.tables.term_year_table)
        );
        let row = &adjusted.tables.extra[key][0];
        assert_eq!(row["recent_tf"], a);
        assert_eq!(row["baseline_tf"], b);
        assert_eq!(row["growth_rate"], growth);
        assert_eq!(row["total_tf"], 25);
    }
    Ok(())
}

#[test]
fn invalid_nonzero_controls_fail_before_work_and_unlimited_caps_accept_zero() -> Result<()> {
    let docs = stats();
    for (key, value) in [
        ("frequency_min_tf", 0),
        ("frequency_min_df", 0),
        ("annual_min_df", 0),
        ("document_min_count", 0),
        ("annual_min_tf", 0),
        ("community_min_size", 0),
        ("keyword_iterations", 501),
        ("document_iterations", 0),
        ("keyword_label_terms", 13),
        ("document_label_terms", 0),
        ("pagerank_iterations", 2001),
        ("baseline_years", 0),
        ("recent_years", 101),
    ] {
        assert!(
            run(&docs, json!({"tuning":{(key):value}})).is_err(),
            "{key}"
        );
    }
    let zero = run(
        &docs,
        json!({"tuning":{
            "annual_term_limit":0, "document_term_limit":0,"pair_limit":0,
            "path_limit":0,"link_min_common":0,"silhouette_samples":0
        }}),
    )?;
    assert_eq!(json!(run(&docs, json!({}))?.tables), json!(zero.tables));
    Ok(())
}
