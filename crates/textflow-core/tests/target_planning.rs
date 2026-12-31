//! Exercise the same marked outlets, exact requests and archived identities
//! as Studio. Each test gets a fresh copy of the bundled NTRS paper project.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{Workspace, rows},
    workflow::{Resume, Target, Workflow},
};

const PROJECT: &str = "project-open-papers-01";

fn papers(root: &std::path::Path) -> Result<(Session, Box<Workspace>)> {
    let mut worker = Session::new(Config::for_workspace(root.join("workspace"))?);
    worker.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = worker
        .execute(OpenProject, &json!({"project_id": PROJECT}), |_| {})?
        .workspace
        .context("paper project")?;
    Ok((worker, ws))
}

fn request(hash: &str, targets: &[Target]) -> Value {
    json!({"project_id": PROJECT, "execution_mode": "rust", "run_mode": "incremental",
           "canvas_hash": hash, "targets": targets})
}

fn rejected(worker: &mut Session, payload: &Value, message: &str) -> Result<()> {
    let err = worker
        .execute(RunWorkflow, payload, |_| {})
        .err()
        .context("unexpected successful run")?;
    assert_eq!(format!("{err:#}"), message);
    Ok(())
}

fn outlet(g: &Workflow, kind: &str, port: &str) -> Target {
    Target::new(g.nodes.iter().find(|n| n.node_type == kind).unwrap(), port)
}

#[test]
fn ntrs_valid_ancestors_cannot_authorize_mixed_text_stops() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut worker, ws) = papers(root.path())?;
    let g = ws.workflow().unwrap();
    let hash = g.snapshot_hash()?;
    let clean = outlet(g, "clean_text", "clean_corpus");
    let count = outlet(g, "frequency_statistics", "frequency_table");
    let targets = [clean.clone(), count.clone()];
    // The old preview saw only the ancestry and accepted this pair.
    assert_eq!(
        g.for_targets(&targets)?,
        g.for_targets(std::slice::from_ref(&count))?
    );
    assert!(ws.inspect_workflow(&g.for_targets(&targets)?).is_ok());
    let issue = ws
        .preview_targets(g, &[count.node_id.clone(), clean.node_id.clone()])
        .unwrap_err();
    assert!(issue.message.contains("单独选择一条分词前的语料输出"));
    assert_eq!(
        ws.inspect_targets(g, &targets).unwrap_err().message,
        issue.message
    );
    rejected(&mut worker, &request(&hash, &targets), &issue.message)?;
    let mut removed = count.clone();
    removed.port_id = "removed".into();
    for (bad, why) in [
        (
            vec![count.clone(), count.clone()],
            "同一输出端口只需选择一次",
        ),
        (vec![removed], "没有输出端口"),
    ] {
        let issue = ws.inspect_targets(g, &bad).unwrap_err();
        assert!(issue.message.contains(why), "{issue:?}");
        rejected(&mut worker, &request(&hash, &bad), &issue.message)?;
    }
    let reopened = worker
        .execute(OpenProject, &json!({"project_id":PROJECT}), |_| {})?
        .workspace
        .unwrap();
    assert_eq!(reopened.workflow().unwrap().snapshot_hash()?, hash);
    assert!(
        reopened
            .current_project
            .as_ref()
            .unwrap()
            .run_history
            .is_empty()
    );

    // Two independent consumers of the same tokens are still a valid group.
    let years = outlet(g, "term_year_analysis", "term_year_table");
    let preview = ws
        .preview_targets(g, &[years.node_id.clone(), count.node_id.clone()])
        .unwrap();
    assert!(!preview.choose_one());
    assert!(preview.request(Some(0)).is_err());
    let set = preview.request(None)?;
    assert_eq!(set, &[count, years]);
    assert_eq!(preview.canvas_hash, hash);
    assert!(preview.included_nodes < preview.total_nodes && preview.requires_text);
    let info = ws.inspect_targets(g, set).unwrap();
    assert_eq!(info.levels, preview.levels);
    assert_eq!(info.fused.len(), 1);
    let done = worker
        .execute(RunWorkflow, &request(&hash, set), |_| {})?
        .workspace
        .unwrap();
    let project = done.current_project.as_ref().unwrap();
    let run = project.latest().unwrap();
    assert_eq!(
        run["target_scope"]["included_nodes"],
        preview.included_nodes
    );
    assert_eq!(run["target_scope"]["canvas_hash"], hash);
    assert_eq!(run["target_scope"]["total_nodes"], preview.total_nodes);
    assert!(run["target_scope"].get("resume").is_none());
    assert_eq!(run["status"], "completed");
    assert_eq!(project.result_counts["report_files"], 0);
    let outputs = rows(&run["target_scope"]["outputs"]);
    assert_eq!(outputs.len(), set.len());
    for (t, result) in set.iter().zip(outputs) {
        let expected = info.bindings.nodes[&t.node_id]
            .outputs
            .iter()
            .find(|o| o.port == t.port_id)
            .unwrap();
        let node = g.node(&t.node_id).unwrap();
        let port = node
            .outputs
            .iter()
            .find(|p| p.port_id == t.port_id)
            .unwrap();
        assert_eq!(
            *result,
            json!({
                "node_id":t.node_id, "label":node.label, "port_id":t.port_id,
                "port_label":port.label, "result_key":expected.key,
            })
        );
        assert!(project.result_counts[&expected.key] > 0);
    }
    Ok(())
}

#[test]
fn one_router_offers_alternatives_but_a_continuation_requests_every_terminal_port() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut worker, ws) = papers(root.path())?;
    let mut g = ws.workflow().unwrap().clone();
    let source = outlet(&g, "corpus_input", "corpus");
    let route = g.add(
        ws.definition("conditional_router").unwrap(),
        Default::default(),
    );
    let cfg = &mut g.node_mut(&route).unwrap().config;
    cfg["field"] = "year".into();
    cfg["operator"] = "gte".into();
    cfg["values_text"] = "1988".into();
    g.connect(
        &source.node_id,
        &source.port_id,
        &route,
        "corpus_in",
        &ws.port_compatibility,
    )?;
    let patch = ws.current_project.as_ref().unwrap().workflow_patch(&g);
    let ws = worker
        .execute(SaveProject, &patch, |_| {})?
        .workspace
        .unwrap();
    let preview = ws
        .preview_targets(&g, &[source.node_id, route.clone()])
        .unwrap();
    assert!(preview.choose_one());
    assert_eq!(preview.included_nodes, 2);
    assert!(preview.request(None).is_err() && preview.request(Some(usize::MAX)).is_err());
    assert_eq!(preview.candidates().len(), 3);
    assert!(
        preview
            .candidates()
            .iter()
            .all(|t| t.node_id == route && !t.port_id.ends_with("_table"))
    );
    let combined = ws.inspect_targets(&g, preview.candidates()).unwrap_err();
    rejected(
        &mut worker,
        &request(&preview.canvas_hash, preview.candidates()),
        &combined.message,
    )?;

    // A continuation is exact even if it has only one terminal node.
    let path = g.continuation(
        &Resume {
            node_id: route.clone(),
            run_id: None,
        },
        &[],
    )?;
    assert_eq!(path.targets, preview.candidates());
    let issue = ws.inspect_targets(&path.graph, &path.targets).unwrap_err();
    assert_eq!(issue.message, combined.message);
    let resume = json!({"project_id":PROJECT,"execution_mode":"rust","canvas_hash":preview.canvas_hash,
                        "resume":path.request,"resume_stamp":path.stamp()?});
    rejected(&mut worker, &resume, &issue.message)?;
    for (i, t) in preview.candidates().iter().enumerate() {
        let exact = preview.request(Some(i))?;
        assert_eq!(exact, std::slice::from_ref(t));
        let info = ws.inspect_targets(&g, exact).unwrap();
        assert_eq!(info.levels, preview.levels);
        let destination = info.bindings.nodes[&route]
            .outputs
            .iter()
            .find(|o| o.port == t.port_id)
            .unwrap();
        let done = worker
            .execute(RunWorkflow, &request(&preview.canvas_hash, exact), |_| {})?
            .workspace
            .unwrap();
        let project = done.current_project.as_ref().unwrap();
        let result = &project.latest().unwrap()["target_scope"]["outputs"];
        assert_eq!(rows(result).len(), 1);
        assert_eq!(result[0]["result_key"], destination.key);
        assert_eq!(result[0]["port_id"], t.port_id);
        if t.port_id == "route_summary" {
            assert_eq!(destination.key, "conditional_route_summary");
            assert_eq!(project.result_counts[&destination.key], 1);
        } else {
            assert_eq!(destination.key, "text_documents");
            let matched = t.port_id == "matched_corpus";
            let expected = ws
                .corpus
                .iter()
                .filter(|r| r["year"].as_i64().is_some_and(|y| y >= 1988) == matched)
                .count();
            assert_eq!(project.result_counts[&destination.key], expected);
        }
    }

    // Editing after inspection still revokes authorization under the write lock.
    g.node_mut(&route).unwrap().config["values_text"] = "1992".into();
    worker.execute(
        SaveProject,
        &ws.current_project.as_ref().unwrap().workflow_patch(&g),
        |_| {},
    )?;
    let stale = request(&preview.canvas_hash, preview.request(Some(0))?);
    rejected(&mut worker, &stale, "画布已更改，请重新核对局部运行范围")?;
    Ok(())
}
