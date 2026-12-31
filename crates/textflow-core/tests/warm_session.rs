//! A separate process gives this test its own inference slot and PID list.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use textflow_core::{
    engine::{Action::*, Config, Session},
    semantic::active_worker_pids,
    workflow::{Preset, SemanticTemplate},
};

#[test]
#[ignore = "needs native resources, an inference worker and offline BGE Chinese INT8"]
fn incremental_search_keeps_the_worker_only_until_project_switch_or_exit() -> Result<()> {
    ensure!(
        !textflow_models::has_override(),
        "use an isolated model library"
    );
    let source = std::env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").context("offline model")?;
    let dir = tempfile::tempdir()?;
    let mut engine = Session::new(Config::for_workspace(dir.path().join("test"))?);
    engine.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = engine
        .execute(
            CreateProject,
            &json!({"name":"保活回归","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let model = textflow_models::model("bge-small-zh-v1.5-int8")?;
    engine.execute(
        InstallModel,
        &json!({
            "source":"offline", "model_id": model.id, "path":std::path::PathBuf::from(source),
            "fingerprint":model.fingerprint(), "root":ws.model_root
        }),
        |_| {},
    )?;
    let project = ws.current_project.as_ref().unwrap();
    let mut initial = project.workflow().unwrap().clone();
    let input = initial.add(ws.definition("corpus_input").unwrap(), Default::default());
    let edit = SemanticTemplate {
        source: input,
        model: model.id.clone(),
        preset: Preset::Search,
        query: "绿色出行".into(),
        ..Default::default()
    }
    .apply(&initial, &ws)?;
    let mut graph = edit.graph;
    engine.execute(SaveProject, &project.workflow_patch(&graph), |_| {})?;
    for text in ["低碳城市与绿色生态环境", "城市通勤与换乘服务"] {
        engine.execute(
            UpdateCorpusDocument,
            &json!({
                "project_id":project.id,"document":{"title":text,"raw_text":text}
            }),
            |_| {},
        )?;
    }
    let run = json!({"project_id":project.id, "execution_mode":"auto","run_mode":"incremental"});
    let first = engine
        .execute(RunWorkflow, &run, |_| {})?
        .workspace
        .unwrap();
    let worker = active_worker_pids();
    assert_eq!(worker.len(), 1);
    let current = first.current_project.as_ref().unwrap();
    graph.node_mut(&edit.focus).unwrap().config["query"] = json!("城市交通");
    engine.execute(SaveProject, &current.workflow_patch(&graph), |_| {})?;
    let second = engine
        .execute(RunWorkflow, &run, |_| {})?
        .workspace
        .unwrap();
    assert_eq!(active_worker_pids(), worker);
    engine.execute(
        CreateProject,
        &json!({"name":"另一项目","empty":true}),
        |_| {},
    )?;
    assert!(active_worker_pids().is_empty());
    engine.execute(OpenProject, &json!({"project_id":project.id}), |_| {})?;
    graph.node_mut(&edit.focus).unwrap().config["query"] = json!("换乘服务");
    let saved = second.current_project.as_ref().unwrap();
    engine.execute(SaveProject, &saved.workflow_patch(&graph), |_| {})?;
    engine.execute(RunWorkflow, &run, |_| {})?;
    assert_eq!(active_worker_pids().len(), 1);
    drop(engine);
    assert!(active_worker_pids().is_empty());
    Ok(())
}
