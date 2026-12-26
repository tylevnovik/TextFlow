use std::sync::atomic::{AtomicBool, Ordering};
use textflow_semantic::{
    Document, Output,
    research::{Options, Record, analyze},
};

fn record<'a>(id: &'a str, year: i64, kind: &'a str, group: i64, vector: &'a [f32]) -> Record<'a> {
    Record {
        doc: Document {
            id,
            title: id,
            tokens: &[],
            vector,
        },
        year: Some(year),
        institution: "",
        discipline: "",
        kind,
        group: Some(group),
    }
}

fn run(records: &[Record<'_>], o: &Options) -> Output {
    let mut last = 0.;
    let out = analyze(records, o, &|| Ok(()), &mut |f, msg| {
        assert!((last..=1.).contains(&f));
        assert!(!msg.is_empty());
        last = f;
    })
    .unwrap();
    assert_eq!(last, 1.);
    assert_eq!(out.tables.len(), 9);
    out
}

#[test]
fn timeline_never_uses_ties_or_future_masked_as_prior_and_reports_caps() {
    let records = [
        record("target", 2021, "发明专利", 3, &[1., 0.]),
        record("paper", 2013, "论文", 1, &[1., 0.]),
        record("patent", 2019, "PATENT", 2, &[1., 0.]),
        record("recent", 2020, "会议论文", 3, &[0., 1.]),
        record("tie", 2021, "paper", 3, &[1., 0.]),
        record("later", 2022, "incopat", 3, &[1., 0.]),
        record("undated", 0, "", 1, &[1., 0.]),
    ];
    let o = Options {
        prior_limit: 1,
        ..Options::default()
    };
    let out = run(&records, &o);
    let novelty = &out.tables["research_novelty"];
    assert_eq!(novelty[0]["matched_doc_id"], "recent");
    assert_eq!(novelty[0]["earliest_year"], 2020);
    assert_eq!(novelty[0]["novelty"], 1.);
    assert_eq!(novelty[0]["horizon_capped"], true);
    assert!(novelty[1]["novelty"].is_null());
    assert!(novelty[6]["matched_doc_id"].is_null());
    assert!(novelty[6]["year"].is_null());
    let routes = &out.tables["research_routes"];
    assert_eq!(routes[0]["source_doc_id"], "patent");
    assert_eq!(routes[0]["target_doc_id"], "target");
    assert_eq!(routes[0]["year_gap"], 2);
    assert!(
        out.tables["research_transfer"]
            .iter()
            .all(|r| r["target_doc_id"] != "target")
    );
    // Expanding the horizon should include the older paper, never the peer.
    let full = run(&records, &Options::default());
    assert_eq!(full.tables["research_novelty"][0]["novelty"], 0.);
    let links = &full.tables["research_transfer"];
    let source = links
        .iter()
        .filter(|r| r["target_doc_id"] == "target")
        .collect::<Vec<_>>();
    assert_eq!(source.len(), 1);
    assert_eq!(source[0]["source_doc_id"], "paper");
    assert!(
        links
            .iter()
            .all(|r| r["source_year"].as_i64() < r["target_year"].as_i64())
    );
    assert_eq!(out.details["valid_years"], 6);
    assert_eq!(out.details["first_year"], 2013);
    assert_eq!(out.details["last_year"], 2022);
    assert_eq!(out.details["papers"], 3);
    assert_eq!(out.details["patents"], 3);
    assert_eq!(out.details["unclassified"], 1);
}

#[test]
fn convergence_requires_two_different_earlier_patent_topics() {
    let records = [
        record("pa", 2012, "patent", 1, &[0.9, 0.1]),
        record("pb", 2014, "patent", 1, &[0.95, 0.1]),
        record("pc", 2015, "patent", 2, &[0.1, 1.]),
        record("pd", 2016, "patent", 3, &[1., 1.]),
        record("qe", 2016, "paper", 4, &[1., 1.]),
        record("pf", 2016, "patent", -1, &[1., 0.]),
    ];
    let out = run(
        &records,
        &Options {
            top_k: 1,
            ..Options::default()
        },
    );
    let rows = &out.tables["research_convergence"];
    assert_eq!(rows.len(), 1);
    let bridge = &rows[0];
    assert_eq!(bridge["doc_id"], "pd");
    assert_eq!(bridge["source_doc_a"], "pa");
    assert_eq!(bridge["source_doc_b"], "pc");
    assert_eq!(bridge["topic_a"], 1);
    assert_eq!(bridge["topic_b"], 2);
    assert_eq!(bridge["bridge_similarity"], bridge["similarity_b"]);
    assert!(bridge["source_distance"].as_f64().unwrap() > 0.7);
    assert_eq!(out.details["ungrouped"], 1);
    let strict = run(
        &records,
        &Options {
            min_similarity: 0.99,
            ..Options::default()
        },
    );
    assert!(strict.tables["research_convergence"].is_empty());
}

#[test]
fn topic_growth_uses_three_calendar_years_and_gap_is_share_difference() {
    let records = [
        record("a", 2015, "论文", 1, &[1., 0.]),
        record("b", 2016, "paper", 1, &[1., 0.]),
        record("c", 2017, "专利", 1, &[0., 1.]),
        record("d", 2017, "WOS", 2, &[0., 1.]),
        record("e", 2018, "article", 2, &[0., 1.]),
        record("f", 2024, "patent", 1, &[1., 0.]),
        record("u", 2024, "patent", -1, &[-1., 0.]),
    ];
    let out = run(&records, &Options::default());
    let growth = &out.tables["research_emerging"];
    assert_eq!(growth.len(), 2);
    assert_eq!(growth[0]["topic_id"], 2);
    assert_eq!(growth[0]["year"], 2017);
    assert_eq!(growth[0]["new_topic"], true);
    assert_eq!(growth[0]["change_pp"], 50.);
    assert_eq!(growth[1]["prior_total"], 4);
    assert_eq!(growth[1]["prior_documents"], 1);
    assert_eq!(growth[1]["change_pp"], 75.);
    assert_eq!(growth[1]["new_topic"], false);
    // No documents in 2021..=2023. A prior year outside the window cannot
    // inflate growth against a zero denominator.
    assert!(growth.iter().all(|r| r["year"] != 2024));
    let gaps = &out.tables["research_gaps"];
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0]["paper_doc_id"], "d");
    assert!(gaps[0]["patent_doc_id"].is_null());
    assert_eq!(gaps[0]["expected_patents"], 1.);
    assert_eq!(gaps[0]["gap_pp"], 50.);
    assert_eq!(out.details["coverage"]["grouped_patents"], 2);
    assert_eq!(out.details["trends"]["excluded_zero_centers"], 1);
    let drift = &out.tables["research_drift"];
    let current = drift
        .iter()
        .find(|r| r["source_doc_id"] == "c" && r["topic_id"] == 1)
        .unwrap();
    assert_eq!(current["topic_id"], 1);
    assert_eq!(current["year_gap"], 7);
    assert_eq!(current["drift"], 1.);
}

#[test]
fn interdisciplinary_diversity_uses_every_category_even_with_truncated_pair_table() {
    let mut a = record("a", 2020, "paper", 1, &[1., 0., 0., 0.]);
    let mut b = record("b", 2021, "paper", 1, &[0., 1., 0., 0.]);
    let mut c = record("c", 2022, "paper", 2, &[0., 0., 1., 0.]);
    let mut d = record("d", 2022, "paper", 2, &[0., 0., 0., 1.]);
    a.discipline = "a";
    b.discipline = "b";
    c.discipline = "c";
    d.discipline = "d";
    a.institution = "a；b;a";
    b.institution = "a";
    c.institution = "b";
    d.institution = " c, lab \n c, lab";
    let records = [a, b, c, d];
    let out = run(&records, &Options::default());
    assert_eq!(out.details["disciplines"]["rao_semantic_diversity"], 0.75);
    assert_eq!(out.tables["research_disciplines"].len(), 6);
    let sum = out.tables["research_disciplines"]
        .iter()
        .map(|r| r["weighted_distance_contribution"].as_f64().unwrap())
        .sum::<f64>();
    assert_eq!(sum, 0.75);
    assert_eq!(out.details["institutions"]["effective_mass"], 4.);
    assert_eq!(out.details["institutions"]["labels"], 3);
    let a_b = out.tables["research_institutions"]
        .iter()
        .find(|r| r["source"] == "a" && r["target"] == "b")
        .unwrap();
    assert_eq!(a_b["source_mass"], 1.5);
    assert_eq!(a_b["target_mass"], 1.5);
    assert!((a_b["topic_overlap"].as_f64().unwrap() - 1. / 3.).abs() < 1e-10);
    assert!((a_b["similarity"].as_f64().unwrap() - 0.2).abs() < 1e-6);
    let limited = run(
        &records,
        &Options {
            top_k: 1,
            ..Options::default()
        },
    );
    assert_eq!(limited.tables["research_disciplines"].len(), 3);
    assert_eq!(
        limited.details["disciplines"]["rao_semantic_diversity"],
        0.75
    );
}

#[test]
fn missing_metadata_and_no_topics_do_not_fabricate_classification_or_links() {
    let out = run(&[], &Options::default());
    assert!(out.tables.values().all(Vec::is_empty));
    let mut a = record("a", 0, "paper on patents", -1, &[1., 2.]);
    let mut b = record("b", 0, "", -1, &[2., 1.]);
    a.year = None;
    b.year = None;
    let noise = run(&[a, b], &Options::default());
    assert_eq!(noise.details["grouping"]["method"], "supplied");
    assert_eq!(noise.details["unclassified"], 2);
    assert_eq!(noise.details["ungrouped"], 2);
    assert_eq!(noise.details["valid_years"], 0);
    assert!(noise.details["first_year"].is_null());
    assert!(noise.details["last_year"].is_null());
    for (key, table) in &noise.tables {
        if key == "research_novelty" {
            assert_eq!(table.len(), 2);
        } else {
            assert!(table.is_empty());
        }
    }
    a.group = None;
    b.group = None;
    let inferred = run(&[a, b], &Options::default());
    assert_eq!(inferred.details["grouping"]["method"], "spherical_kmeans");
    assert_eq!(inferred.details["ungrouped"], 0);
}

#[test]
fn cancellation_and_bad_configuration_are_not_ignored() {
    let records = [record("a", 2020, "paper", 2, &[1., 2.])];
    let cancelled = AtomicBool::new(false);
    let result = analyze(
        &records,
        &Options::default(),
        &|| {
            if cancelled.load(Ordering::Relaxed) {
                anyhow::bail!("stop");
            }
            Ok(())
        },
        &mut |fraction, _| {
            if fraction >= 0.1 {
                cancelled.store(true, Ordering::Relaxed)
            }
        },
    );
    assert_eq!(result.unwrap_err().to_string(), "stop");
    let opts = Options::default();
    for bad in [
        Options { top_k: 0, ..opts },
        Options {
            prior_limit: 0,
            ..opts
        },
        Options {
            min_similarity: f32::NAN,
            ..opts
        },
        Options {
            cluster_k: 0,
            ..opts
        },
    ] {
        assert!(bad.validate().is_err());
    }
    assert_eq!(serde_json::from_str::<Options>("{}").unwrap(), opts);
    assert!(analyze(&[records[0], records[0]], &opts, &|| Ok(()), &mut |_, _| {}).is_err());
}
