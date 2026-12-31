use super::*;
use textflow_core::workflow::{Continuation, Resume};

fn scope(c: &Case, start: &str, run: Option<&str>) -> Result<Continuation> {
    let request = Resume {
        node_id: start.to_owned(),
        run_id: run.map(str::to_owned),
    };
    c.g.continuation(
        &request,
        &c.ws.current_project.as_ref().unwrap().run_history,
    )
}
fn request(c: &Case, path: &Continuation) -> Result<Value> {
    Ok(
        json!({"project_id":c.pid,"run_mode":"incremental","execution_mode":"rust",
        "resume":path.request,"resume_stamp":path.stamp()?,"canvas_hash":c.g.snapshot_hash()?}),
    )
}
fn save(c: &mut Case) -> Result<()> {
    let payload = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &payload, |_| {})?;
    Ok(())
}
fn execute(c: &mut Case, path: &Continuation) -> Result<()> {
    save(c)?;
    c.ws = c
        .session
        .execute(RunWorkflow, &request(c, path)?, |_| {})?
        .workspace
        .unwrap();
    Ok(())
}

#[test]
fn continue_from_a_historical_boundary_rebuilds_typed_inputs_without_live_text_or_sinks()
-> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let freq =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "frequency_statistics")
            .unwrap()
            .node_id
            .clone();
    c.run()?;
    let first = field(c.last(), "run_id").to_owned();
    let original = c.stored("frequency_table")?;
    let m = c.node("map_terms", json!({"weight_field":"tf"}));
    let cloud = c.node("word_cloud", json!({"view_limit":32}));
    let rank = c.node("ranking_chart", json!({"view_limit":10}));
    c.wire(&freq, &m)?;
    for d in [&cloud, &rank] {
        c.edge(&m, "weighted_terms", d, "terms_in")?;
    }
    let file = c.node("save_svg", json!({}));
    c.edge(&cloud, "term_cloud", &file, "render_in")?;
    // Requiring a live token stream may not silently fall back to a
    // similarly named archived table.
    assert!(scope(&c, &freq, Some(&first)).is_err());
    let live = scope(&c, &m, None)?;
    assert_eq!(live.targets.len(), 2);
    assert!(live.graph.node(&freq).is_some() && live.graph.node(&file).is_none());
    let frozen = scope(&c, &m, Some(&first))?;
    assert_eq!(frozen.anchors.len(), 1);
    assert_eq!(frozen.anchors[0].row_count, original.len());
    assert_eq!(frozen.graph.nodes.len(), 4);
    assert!(frozen.graph.node(&freq).is_none());
    let rebind = scope(&c, &cloud, Some(&first))?;
    assert_eq!(rebind.anchors, frozen.anchors);
    assert_eq!(
        rebind.dependencies,
        vec![c.g.node(&m).unwrap().label.clone()]
    );
    assert_eq!(rebind.targets.len(), 1);
    assert!(rebind.graph.node(&rank).is_none());
    assert!(c.ws.inspect_workflow(&rebind.graph).is_ok());
    let hash = c.g.snapshot_hash()?;
    execute(&mut c, &frozen)?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed");
    assert_eq!(c.last()["target_scope"]["resume"]["run_id"], first);
    assert_eq!(c.last()["target_scope"]["canvas_hash"], hash);
    assert_eq!(c.ws.workflow().unwrap().snapshot_hash()?, hash);
    assert_eq!(c.stored("source_rows")?, original);
    assert_eq!(c.stored("term_ranking")?.len(), 10);
    assert_eq!(c.stored("term_cloud")?.len(), 32);
    assert!(
        rows(&c.last()["node_runs"])
            .iter()
            .all(|v| v["node_id"] != freq && v["node_id"] != file)
    );
    let trace = c
        .session
        .execute(
            TraceEvidence,
            &json!({"project_id":c.pid,"run_id":c.last()["run_id"],
        "result_key":"term_cloud","index":0}),
            |_| {},
        )?
        .value;
    assert_eq!(trace["occurrences"], 112);
    assert_eq!(trace["documents"], 110);
    assert_eq!(trace["steps"][3]["run_id"], first);
    c.g.node_mut(&cloud).unwrap().config["view_limit"] = 12.into();
    save(&mut c)?;
    // A stale preview with a newly supplied canvas hash still fails.
    assert!(
        c.session
            .execute(RunWorkflow, &request(&c, &rebind)?, |_| {})
            .is_err()
    );
    let updated = scope(&c, &cloud, Some(&first))?;
    execute(&mut c, &updated)?;
    assert_eq!(c.stored("term_cloud")?.len(), 12);
    assert!(
        !c.ws
            .current_project
            .as_ref()
            .unwrap()
            .result_counts
            .contains_key("term_ranking")
    );
    let current = scope(&c, &m, None)?;
    execute(&mut c, &current)?;
    assert_eq!(c.record(&freq)["status"], "completed");
    assert_eq!(c.stored("term_cloud")?.len(), 12);
    assert_eq!(c.stored("term_ranking")?.len(), 10);
    Ok(())
}

#[test]
fn resume_joins_preserve_the_two_concrete_input_slots_and_use_a_single_run() -> Result<()> {
    let mut c = Case::new()?;
    c.g = Workflow::default();
    let l = c.node("table_input", json!({"table_text":"id,term\n1,a\n2,b"}));
    let r = c.node("table_input", json!({"table_text":"id,value\n1,5\n2,6"}));
    let join = c.node("join_results", json!({"join_keys_text":"id"}));
    c.edge(&l, "source_rows", &join, "left_table_in")?;
    c.edge(&r, "source_rows", &join, "right_table_in")?;
    c.run()?;
    let expected = c.stored("joined_table")?;
    let first = field(c.last(), "run_id").to_owned();
    c.g.node_mut(&r).unwrap().config["table_text"] = "id,value\n1,8\n2,9".into();
    c.g.nodes.swap(0, 1);
    c.run()?;
    let second = field(c.last(), "run_id").to_owned();
    let edited = c.stored("joined_table")?;
    assert_ne!(expected, edited);
    let a = scope(&c, &join, Some(&first))?;
    let b = scope(&c, &join, Some(&second))?;
    assert_eq!(a.anchors.len(), 2);
    assert_eq!(
        a.anchors
            .iter()
            .filter(|a| a.source_parameters_match)
            .count(),
        1
    );
    assert!(b.anchors.iter().all(|a| a.source_parameters_match));
    assert_ne!(a.stamp()?, b.stamp()?);
    let mut mix = request(&c, &a)?;
    mix["resume"]["run_id"] = second.clone().into();
    assert!(c.session.execute(RunWorkflow, &mix, |_| {}).is_err());
    execute(&mut c, &a)?;
    assert_eq!(c.stored("joined_table")?, expected);
    execute(&mut c, &b)?;
    assert_eq!(c.stored("joined_table")?, edited);
    let mut forged = c.last().clone();
    forged["run_id"] = "forged".into();
    assert!(
        c.g.continuation(
            &Resume {
                node_id: join,
                run_id: Some("forged".into())
            },
            &[forged]
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn partial_continuation_does_not_reuse_stale_figures_or_skip_approvals() -> Result<()> {
    let mut c = Case::new()?;
    let source = c.node("table_input", json!({"table_text":"term,n\nink,3\nblue,5"}));
    let filter = c.node(
        "filter_rows",
        json!({"field":"n","operator":"gte","values_text":"3"}),
    );
    let good = c.node("select_columns", json!({"columns":"term"}));
    let mapping = c.node("map_terms", json!({"term_field":"term","weight_field":"n"}));
    let cloud = c.node("word_cloud", json!({}));
    c.wire(&source, &filter)?;
    c.wire(&filter, &good)?;
    c.wire(&filter, &mapping)?;
    c.edge(&mapping, "weighted_terms", &cloud, "terms_in")?;
    c.run()?;
    let first = field(c.last(), "run_id").to_owned();
    let old = c.last()["artifacts"].clone();
    c.g.node_mut(&mapping).unwrap().config["weight_field"] = "missing_column".into();
    let path = scope(&c, &filter, Some(&first))?;
    execute(&mut c, &path)?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.last()["target_scope"]["resume"]["run_id"], first);
    assert_eq!(c.record(&mapping)["status"], "failed");
    assert_eq!(c.record(&cloud)["status"], "blocked");
    assert_eq!(c.record(&good)["status"], "completed");
    let project = c.ws.current_project.as_ref().unwrap();
    assert!(!project.result_counts.contains_key("term_cloud"));
    assert_eq!(project.run_history[0]["artifacts"], old);
    let last = field(c.last(), "run_id").to_owned();
    let saved = c.g.clone();
    let gate = c.node("manual_review_gate", json!({}));
    c.g.edges.retain(|e| e.to_node != filter);
    c.edge(&source, "source_rows", &gate, "payload_in")?;
    c.edge(&gate, "approved_payload", &filter, "table_in")?;
    let reason = scope(&c, &filter, Some(&first)).unwrap_err();
    assert!(format!("{reason:#}").contains("跳过"), "{reason:#}");
    c.g = saved;
    // Edit only the isolated fixture's archive header. A same-size table
    // with the wrong producer still cannot stand in for the requested port.
    {
        let db =
            rusqlite::Connection::open(c.ws.active_summary().unwrap().path.join("project.db"))?;
        assert_eq!(
            db.execute(
                "UPDATE artifacts SET node_id=?1 WHERE artifact_id=?2",
                rusqlite::params!["changed", path.anchors[0].artifact]
            )?,
            1
        );
    }
    let reason = execute(&mut c, &path).unwrap_err();
    assert!(format!("{reason:#}").contains("原表"), "{reason:#}");
    c.open()?;
    assert_eq!(c.last()["run_id"], last);
    Ok(())
}
