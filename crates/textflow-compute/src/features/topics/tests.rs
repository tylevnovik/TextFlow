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
fn selected_features_do_not_reuse_the_unprojected_topic_matrix() -> Result<()> {
    let mut q = request();
    q.options.feature_term_count = Some(2);
    q.options.branches = Some(serde_json::from_value(json!({
        "keyword_cluster_k":2,"similarity_feature_count":null
    }))?);
    let r = analyze(q)?;
    assert_eq!(r.operations["topic_modeling"].details["features"], 4);
    let org = &r.operations["institution_topic_analysis"].details;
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
