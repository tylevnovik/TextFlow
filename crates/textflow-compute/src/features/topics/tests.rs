use super::{Algorithm, TopicModel, Training, lda, nmf, sparse::Csr};
use crate::{Query, RunControl, analyze};
use anyhow::Result;
use serde_json::json;

fn request() -> Query {
    serde_json::from_value(json!({
        "stage":"filtered",
        "documents":[
            {"doc_id":"a","institution":"North","year":2020,"filtered_tokens":["rail","train","train"]},
            {"doc_id":"b","institution":"North","year":2021,"filtered_tokens":["rail","train"]},
            {"doc_id":"c","institution":"South","year":2021,"filtered_tokens":["lake","water","lake"]},
            {"doc_id":"d","institution":"South","year":2021,"filtered_tokens":["lake","water"]},
            {"doc_id":"e","institution":"South","year":2021,"filtered_tokens":[]}
        ],
        "options":{
            "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "keyword_clusters":true,"cluster_k":2,
            "topic_model":{"topic_model_k":2},
            "institution_topics":true,"institution_topic_k":2
        }
    })).unwrap()
}

#[test]
fn topic_quality_preserves_assignments_and_institution_labels() -> Result<()> {
    let base = analyze(request())?;
    let mut q = request();
    q.options.tuning.topic_label_rules = "通勤=rail|train\n饮水=lake|water\n未匹配=missing".into();
    q.options.tuning.topic_quality_terms = 2;
    q.options.tuning.topic_stability_runs = 3;
    let result = analyze(q)?;
    let quality = &result.operations["topic_modeling"].details["topic_quality"];
    assert_eq!(quality["nonempty_documents"], 4);
    assert_eq!(quality["assigned_documents"], 4);
    assert_eq!(quality["label_locks"], 2);
    assert_eq!(quality["unmatched_labels"], json!(["未匹配"]));
    assert_eq!(quality["completed_runs"], 3);
    assert_eq!(quality["trials"][0]["seed"], 43);
    assert_eq!(quality["trials"][2]["seed"], 45);
    assert_eq!(
        json!(result.tables.institution_topic_cooccurrence),
        json!(base.tables.institution_topic_cooccurrence)
    );
    let main = &result.tables.extra["document_topic_table"];
    let original = &base.tables.extra["document_topic_table"];
    assert_eq!(main.len(), 4);
    for (row, old) in main.iter().zip(original) {
        for key in [
            "doc_id",
            "topic_id",
            "topic_score",
            "topic_score_share",
            "topic_margin",
        ] {
            assert_eq!(row[key], old[key]);
        }
        let rail = matches!(row["doc_id"].as_str(), Some("a" | "b"));
        assert_eq!(row["topic_label"], if rail { "通勤" } else { "饮水" });
        assert_ne!(row["second_topic_label"], row["topic_label"]);
        assert_eq!(
            row["year_assigned_documents"],
            if row["year"] == 2020 { 1 } else { 3 }
        );
    }
    let summary = json!(result.tables.topic_summary_table);
    for r in summary.as_array().unwrap() {
        assert_eq!(r["topic_term_count"], 2);
        assert_eq!(r["topic_coherence_npmi"], 1.);
        assert_eq!(r["topic_diversity"], 1.);
        assert_eq!(r["topic_exclusivity"], 1.);
        assert_eq!(r["label_locked"], true);
        assert_eq!(r["topic_stability_runs"], 3);
        assert!(r["topic_stability"].is_number());
        assert!(r.get("doc_id").is_none());
        for role in ["representative", "boundary"] {
            assert_eq!(
                main.iter()
                    .filter(|d| d["topic_id"] == r["topic_id"]
                        && d["example_role"].as_str().unwrap().contains(role))
                    .count(),
                1
            );
        }
    }
    let sheets = crate::exchange::sheets(&result.tables)?;
    let sheet = sheets
        .iter()
        .find(|s| s.key == "topic_summary_table")
        .unwrap();
    assert!(sheet.fields.iter().any(|k| k == "topic_coherence_npmi"));
    let mut json_rows = vec![];
    sheet.write_json(&mut json_rows)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&json_rows)?,
        summary
    );
    Ok(())
}

#[test]
fn topic_limits_do_not_invent_coherence_or_missing_competitors() -> Result<()> {
    let mut q = request();
    let mut spec = q.options.topic_model.unwrap();
    spec.top_terms_per_topic = 1;
    spec.topic_model_k = 1;
    spec.topic_algorithm = Algorithm::Lda;
    q.options.topic_model = Some(spec);
    q.options.tuning.topic_label_rules = "#0=人工命名".into();
    let r = analyze(q)?;
    let row = &json!(r.tables.topic_summary_table)[0];
    assert_eq!(row["topic_term_count"], 1);
    assert_eq!(row["topic_label"], "人工命名");
    assert_eq!(row["label_locked"], false);
    assert!(row["topic_coherence_npmi"].is_null());
    assert!(row["topic_stability"].is_null());
    assert!(
        r.tables.extra["document_topic_table"]
            .iter()
            .all(|d| d["topic_margin"].is_null()
                && d["second_topic_id"].is_null()
                && d["example_role"] != "boundary")
    );
    Ok(())
}

#[test]
fn empty_topics_do_not_claim_that_stability_ran() -> Result<()> {
    let mut q = request();
    q.documents.clear();
    q.documents.push(serde_json::from_value(
        json!({"doc_id":"a","filtered_tokens":[]}),
    )?);
    q.options.tuning.topic_stability_runs = 4;
    let r = analyze(q)?;
    let info = &r.operations["topic_modeling"].details;
    assert_eq!(info["topic_quality"]["completed_runs"], 0);
    assert_eq!(info["topic_quality"]["requested_runs"], 4);
    assert_eq!(info["topic_quality"]["nonempty_documents"], 0);
    assert!(
        crate::exchange::method_note("topic_modeling", info)
            .unwrap()
            .contains("跳过复算")
    );
    Ok(())
}

#[test]
fn both_solvers_use_the_seed_and_budget_in_the_actual_fit() -> Result<()> {
    let x = Csr {
        width: 3,
        ends: vec![0, 2, 4, 6],
        cols: vec![0, 1, 1, 2, 0, 2],
        values: vec![0.7, 0.5, 0.2, 0.8, 0.75, 0.4],
    };
    for solver in [nmf::fit, lda::fit] {
        let fit =
            |seed, iterations| solver(&x, 2, Training { seed, iterations }, &RunControl::default());
        let a = fit(0, 1)?;
        let b = fit(0, 1)?;
        let c = fit(u32::MAX, 1)?;
        let d = fit(0, 2)?;
        assert_eq!(a.iterations, 1);
        assert_eq!(d.iterations, 2);
        assert_eq!((&a.w, &a.h), (&b.w, &b.h));
        assert_ne!(a.h, c.h);
        assert_ne!(a.h, d.h);
    }
    Ok(())
}

#[test]
fn institutional_model_keeps_its_own_defaults_when_a_sibling_changes() -> Result<()> {
    for algorithm in [Algorithm::Nmf, Algorithm::Lda] {
        let configured = || {
            let mut q = request();
            q.options.topic_model.as_mut().unwrap().topic_algorithm = algorithm;
            q.options.tuning.institution_topic_algorithm = algorithm;
            q
        };
        let mut own_controls = configured();
        let t = &mut own_controls.options.tuning;
        t.institution_topic_seed = 19;
        t.institution_nmf_iterations = 4;
        t.institution_lda_iterations = 6;
        let independent_fit = analyze(own_controls)?;
        let settings = &independent_fit.operations["institution_topic_analysis"].details;
        assert_eq!(settings["seed"], 19);
        assert_eq!(
            settings["iteration_limit"],
            if algorithm == Algorithm::Nmf { 4 } else { 6 }
        );
        assert_eq!(settings["reused"], false);
        assert_eq!(
            independent_fit.operations["topic_modeling"].details["seed"],
            42
        );
        let mut only = configured();
        only.options.topic_model = None;
        let independent = analyze(only)?;
        let baseline = json!(independent.tables.institution_topic_cooccurrence);
        assert!(!independent.tables.institution_topic_cooccurrence.is_empty());
        let common = analyze(configured())?;
        let details = &common.operations["institution_topic_analysis"].details;
        assert_eq!(details["algorithm"], algorithm.name());
        assert_eq!(details["reused"], true);
        assert_eq!(details["full_vocabulary"], true);
        assert_eq!(
            json!(common.tables.institution_topic_cooccurrence),
            baseline
        );
        for mode in 0..4 {
            let mut q = configured();
            let model = q.options.topic_model.as_mut().unwrap();
            match mode {
                0 => q.options.tuning.topic_seed = 0,
                1 => {
                    q.options.tuning.nmf_iterations = 1;
                    q.options.tuning.lda_iterations = 1;
                }
                2 => model.topic_model_k = 1,
                _ => {
                    model.topic_algorithm = if algorithm == Algorithm::Nmf {
                        Algorithm::Lda
                    } else {
                        Algorithm::Nmf
                    }
                }
            }
            let changed = analyze(q)?;
            let own = &changed.operations["institution_topic_analysis"].details;
            assert_eq!(own["reused"], false);
            assert_eq!(own["seed"], 42);
            assert_eq!(
                own["iteration_limit"],
                if algorithm == Algorithm::Nmf { 240 } else { 20 }
            );
            assert_eq!(own["algorithm"], algorithm.name());
            assert_eq!(
                json!(changed.tables.institution_topic_cooccurrence),
                baseline
            );
            let sibling = &changed.operations["topic_modeling"].details;
            if mode == 0 {
                assert_eq!(sibling["seed"], 0)
            }
            if mode == 1 {
                assert_eq!(sibling["iterations"], 1)
            }
        }
    }
    Ok(())
}

#[test]
fn early_v2_institution_topics_ignore_unrelated_keyword_feature_limits() -> Result<()> {
    let run = |sibling: bool| {
        let mut q = request();
        q.options.keyword_clusters = sibling;
        q.options.feature_term_count = Some(1);
        q.options.branches = Some(serde_json::from_value(json!({
            "keyword_cluster_k":2, "institution_topic_from_tokens":true
        }))?);
        analyze(q)
    };
    let alone = run(false)?;
    let with_cluster = run(true)?;
    assert!(alone.tables.keyword_cluster_result.is_empty());
    assert_eq!(with_cluster.tables.keyword_cluster_result.len(), 1);
    assert_eq!(
        json!(alone.tables.institution_topic_cooccurrence),
        json!(with_cluster.tables.institution_topic_cooccurrence)
    );
    for report in [&alone, &with_cluster] {
        let details = &report.operations["institution_topic_analysis"].details;
        assert_eq!(details["input_port"], "token_corpus_in");
        assert_eq!(details["features"], 4);
        assert_eq!(details["full_vocabulary"], true);
    }
    Ok(())
}

#[test]
fn early_v2_input_is_explicit_and_does_not_relax_modern_topic_validation() -> Result<()> {
    let mut q = request();
    q.options.keyword_clusters = false;
    q.options.branches = Some(serde_json::from_value(json!({"keyword_cluster_k":2}))?);
    let branches = json!(q.options.branches);
    assert!(branches.get("institution_topic_from_tokens").is_none());
    assert!(crate::validate_options(&q.options).is_err());
    q.options
        .branches
        .as_mut()
        .unwrap()
        .institution_topic_from_tokens = true;
    for count in [None, Some(0), Some(33)] {
        q.options.institution_topic_k = count;
        assert!(crate::validate_options(&q.options).is_err());
    }
    q.options.institution_topic_k = Some(2);
    q.options.institution_topics = false;
    assert!(crate::validate_options(&q.options).is_err());
    Ok(())
}

#[test]
fn selected_features_do_not_reuse_the_unprojected_topic_matrix() -> Result<()> {
    let mut q = request();
    q.options.feature_term_count = Some(2);
    q.options.branches = Some(serde_json::from_value(json!({
        "keyword_cluster_k":2,"similarity_feature_count":null
    }))?);
    let r = analyze(q)?;
    assert_eq!(r.operations["topic_modeling"].details["features"], 4);
    let org = &r.operations["institution_topic_analysis"].details;
    assert_eq!(org["input_port"], "keyword_cluster_table_in");
    assert_eq!(org["features"], 2);
    assert_eq!(org["full_vocabulary"], false);
    assert_eq!(org["reused"], false);
    Ok(())
}

#[test]
fn count_threshold_applies_after_the_requested_year_grouping() -> Result<()> {
    let configured = |by_year| {
        let mut q = request();
        q.options.topic_model = Some(TopicModel {
            topic_model_k: 1,
            ..Default::default()
        });
        q.options.institution_topic_k = Some(1);
        q.options.tuning.institution_topic_by_year = by_year;
        q.options.tuning.institution_topic_min_count = 2;
        q
    };
    let annual = analyze(configured(true))?;
    let rows = &annual.tables.institution_topic_cooccurrence;
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].institution, "South");
    assert_eq!(rows[0].year, Some(2021));
    assert_eq!(rows[0].cooccurrence_count, 2);
    let pooled = analyze(configured(false))?;
    let totals = &pooled.tables.institution_topic_cooccurrence;
    assert_eq!(totals.len(), 2);
    assert!(
        totals
            .iter()
            .all(|r| r.year.is_none() && r.cooccurrence_count == 2)
    );
    let info = &pooled.operations["institution_topic_analysis"];
    assert_eq!(info.output_count, 2);
    assert_eq!(info.details["institution_topic_by_year"], false);
    assert_eq!(info.details["institution_topic_min_count"], 2);
    assert_eq!(
        json!(annual.tables.topic_summary_table),
        json!(pooled.tables.topic_summary_table)
    );
    Ok(())
}
