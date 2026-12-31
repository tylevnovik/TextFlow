//! Each published group table must keep its own owner, denominator and
//! settings, even when a projection is physically shared.
use super::*;
use textflow_core::workflow::Target;

fn key(c: &Case, id: &str, base: &str) -> String {
    c.last()["execution_plan"]["analysis_outputs"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(k, info)| info["node_id"] == id && textflow_compute::result_base(k) == base)
        .map(|(key, _)| key.clone())
        .expect("output missing from plan")
}
fn count(rows: &[Value], name: &str) -> usize {
    rows.iter()
        .map(|r| r[name].as_u64().unwrap() as usize)
        .sum()
}

#[test]
fn distinct_group_ports_share_computation_without_overwriting_each_other() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-mixed-03".into();
    c.open()?;
    let draft = c.ws.workflow().unwrap();
    let node = |kind: &str| draft.nodes.iter().find(|n| n.node_type == kind).unwrap();
    let docs = node("document_clustering").node_id.clone();
    let topics = node("topic_modeling").node_id.clone();
    let org = node("institution_topic_analysis").node_id.clone();
    let kw = node("keyword_clustering").node_id.clone();
    let words = node("filter_terms").node_id.clone();
    let definition = [
        (&docs, "document_group_summary"),
        (&topics, "topic_summary_table"),
        (&org, "institution_group_summary"),
    ];
    c.g = draft.for_targets(
        &definition
            .iter()
            .map(|(id, port)| Target::new(draft.node(id).unwrap(), port))
            .collect::<Vec<_>>(),
    )?;
    let other = c.node("document_clustering", json!({"document_cluster_k":3}));
    c.edge(&words, "filtered_token_corpus", &other, "token_corpus_in")?;
    let fixed = c.node(
        "institution_topic_analysis",
        json!({"institution_topic_min_count":2,"institution_topic_counting":"fractional"}),
    );
    c.edge(
        &other,
        "document_cluster_table",
        &fixed,
        "document_cluster_table_in",
    )?;
    let by_words = c.node(
        "institution_topic_analysis",
        json!({"institution_topic_basis":"keyword_members"}),
    );
    c.edge(
        &kw,
        "keyword_cluster_table",
        &by_words,
        "keyword_cluster_table_in",
    )?;
    // A dormant refit may remain in the draft after a user rewires the node.
    c.g.node_mut(&fixed).unwrap().config["institution_topic_basis"] = "refit".into();
    c.g.node_mut(&fixed).unwrap().config["institution_topic_seed"] = 17.into();
    let csv = c.node("save_csv", json!({}));
    let svg = c.node("save_svg", json!({}));
    for (id, port) in definition.into_iter().chain([
        (&other, "document_group_summary"),
        (&fixed, "institution_group_summary"),
        (&by_words, "institution_group_summary"),
    ]) {
        c.edge(id, port, &csv, "table_in")?;
        c.edge(id, port, &svg, "render_in")?;
    }
    let audit = c.ws.inspect_workflow(&c.g).unwrap().bindings;
    let enabled = |id: &str, field: &str| {
        audit.nodes[id]
            .parameters
            .iter()
            .find(|p| p.key == field)
            .unwrap()
            .active
    };
    for n in [&fixed, &by_words] {
        assert!(!enabled(n, "institution_topic_seed"));
        assert!(!enabled(n, "topic_model_k"));
    }
    assert!(enabled(&org, "institution_topic_seed"));
    assert!(enabled(&org, "institution_nmf_iterations"));
    assert!(!enabled(&org, "institution_lda_iterations"));
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    assert_eq!(
        rows(&c.ws.current_project.as_ref().unwrap().results["report_files"]).len(),
        12
    );
    let first = c.stored(&key(&c, &docs, "document_group_summary"))?;
    let second = c.stored(&key(&c, &other, "document_group_summary"))?;
    assert_eq!((first.len(), second.len()), (5, 3));
    let all = count(&first, "document_count");
    assert_eq!(count(&second, "document_count"), all);
    assert_eq!(all, c.stored(&key(&c, &docs, "clustering_result"))?.len());
    let model = c.stored("topic_summary_table")?;
    assert_eq!(model.len(), 5);
    assert!(
        model
            .iter()
            .all(|r| r["topic_algorithm"] == "nmf" && r["average_cosine"].is_null())
    );
    let mut preserved = vec![];
    for (owner, basis, len) in [
        (&org, "refit", 4),
        (&by_words, "keyword_members", 5),
        (&fixed, "document_members", 3),
    ] {
        let table = key(&c, owner, "institution_group_summary");
        let summary = c.stored(&table)?;
        assert_eq!(summary.len(), len);
        let cells = c.stored(&key(&c, owner, "institution_topic_cooccurrence"))?;
        assert_eq!(count(&summary, "published_cells"), cells.len());
        for r in &summary {
            assert_eq!(r["basis"], basis);
            let group = r["topic_id"].as_u64().unwrap() as usize;
            let support = r["with_institution"].as_u64().unwrap();
            assert_eq!(
                r["document_count"],
                support + r["without_institution"].as_u64().unwrap()
            );
            let sum: f64 = cells
                .iter()
                .filter(|cell| cell["topic_id"] == group)
                .map(|cell| cell["contribution"].as_f64().unwrap())
                .sum();
            assert!((sum - r["published_credit"].as_f64().unwrap()).abs() < 1e-9);
            if owner == &fixed {
                assert!((support as f64 - r["total_credit"].as_f64().unwrap()).abs() < 1e-9);
                assert_eq!(second[group]["document_count"], r["document_count"]);
                assert_eq!(second[group]["topic_label"], r["topic_label"]);
            }
        }
        eprintln!(
            "{basis} groups={len} hits={} with_org={} cells={} filtered={}",
            count(&summary, "document_count"),
            count(&summary, "with_institution"),
            cells.len(),
            count(&summary, "excluded_cells")
        );
        preserved.push((table, summary));
    }
    for (node, port) in definition.into_iter().chain([
        (&other, "document_group_summary"),
        (&fixed, "institution_group_summary"),
        (&by_words, "institution_group_summary"),
    ]) {
        let group = key(&c, node, port);
        let table = c.stored(&group)?;
        for (i, row) in table.iter().enumerate() {
            let request = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":group,"index":i});
            let proof = c.session.execute(TraceEvidence, &request, |_| {})?.value;
            assert_eq!(
                proof["documents"], row["document_count"],
                "{group} #{i} {}",
                proof["notes"]
            );
        }
    }
    c.g.node_mut(&topics).unwrap().config["topic_model_k"] = 2.into();
    c.run()?;
    assert_eq!(c.stored("topic_summary_table")?.len(), 2);
    for (key, expected) in preserved {
        assert_eq!(c.stored(&key)?, expected);
    }
    assert_eq!(c.stored(&key(&c, &docs, "document_group_summary"))?, first);
    assert_eq!(
        c.stored(&key(&c, &other, "document_group_summary"))?,
        second
    );
    // Select just the second summary. It gets ordinal 1 in a new plan.
    let t = Target::new(c.g.node(&other).unwrap(), "document_group_summary");
    c.g = c.g.for_targets(&[t])?;
    c.run()?;
    assert_eq!(c.stored("document_group_summary")?, second);
    assert!(c.last()["execution_plan"]["analysis_outputs"]["topic_summary_table"].is_null());
    assert!(
        !c.ws
            .current_project
            .as_ref()
            .unwrap()
            .result_counts
            .contains_key("institution_group_summary")
    );
    Ok(())
}
