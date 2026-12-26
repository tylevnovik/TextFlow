//! Native editor -> serialized graph -> execution -> archived result. Read
//! approved weights from a test fixture, never from an actual user's store.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, path::Path};
use textflow_compute::{exchange, semantic};
use textflow_core::{
    engine::{Action, Action::*, Config, Reply, Session},
    inspect_workflow,
    model::{Workspace, field},
    workflow::{Preset, SemanticTemplate, Workflow},
};

fn call(session: &mut Session, action: Action, payload: Value) -> Result<Reply> {
    let reply = session.execute(action, &payload, |_| {});
    reply.with_context(|| format!("Action {action:?}"))
}
fn setup() -> Result<(tempfile::TempDir, Config, Session, Box<Workspace>)> {
    ensure!(
        !textflow_models::has_override(),
        "Tests require a private workspace and no model override"
    );
    let dir = tempfile::tempdir()?;
    let config = Config::for_workspace(dir.path().join("test"))?;
    let mut s = Session::new(config.clone());
    call(&mut s, LoadWorkspace, json!({}))?;
    let ws = call(&mut s, CreateProject, json!({"name":"语义分析测试"}))?
        .workspace
        .unwrap();
    assert_eq!(ws.node_definitions.len(), 63);
    assert_eq!(ws.model_root, config.workspace.join("models"));
    Ok((dir, config, s, ws))
}

fn starter(ws: &Workspace) -> Workflow {
    let mut flow = ws
        .current_project
        .as_ref()
        .unwrap()
        .workflow()
        .unwrap()
        .clone();
    flow.nodes.clear();
    flow.edges.clear();
    flow.add(ws.definition("corpus_input").unwrap(), Default::default());
    flow
}

#[test]
#[ignore = "requires the sealed native workflow catalog"]
fn semantic_presets_compile_without_any_model_or_network() -> Result<()> {
    let (_dir, config, mut engine, ws) = setup()?;
    let original = starter(&ws);
    let mut seen = std::collections::BTreeSet::new();
    for preset in [
        Preset::Map,
        Preset::Search,
        Preset::Compare,
        Preset::Phrases,
        Preset::Research,
        Preset::Read,
        Preset::Classify,
        Preset::Stance,
        Preset::Vectors,
    ] {
        let template = SemanticTemplate {
            preset,
            source: original.nodes[0].node_id.clone(),
            csv: true,
            rerank: true,
            query: "城市蓄水".into(),
            claim: "地铁适合长距离通勤".into(),
            labels: "储水，轨道交通，健康".into(),
            ..Default::default()
        };
        let edit = template.apply(&original, &ws)?;
        assert!(edit.graph.native_profile());
        assert!(!edit.models.is_empty());
        for link in &edit.graph.edges {
            let src = edit.graph.node(&link.from_node).unwrap();
            let dst = edit.graph.node(&link.to_node).unwrap();
            assert!(
                src.position.x < dst.position.x,
                "backwards connection in {preset:?}"
            );
        }
        let g: Workflow = serde_json::from_value(serde_json::to_value(&edit.graph)?)?;
        assert_eq!(edit.graph, g);
        assert_eq!(inspect_workflow(&g).unwrap().models, edit.models);
        for node in &g.nodes {
            if semantic::NODES
                .iter()
                .any(|&(kind, _)| node.node_type == kind)
            {
                seen.insert(node.node_type.clone());
                for output in &node.outputs {
                    assert!(g.edges.iter().any(|e| e.from_node == node.node_id
                        && e.from_port == output.port_id
                        && e.to_port == "table_in"));
                }
            }
        }
    }
    assert_eq!(seen.len(), semantic::NODES.len());
    assert_eq!(original.nodes.len(), 1);
    let project = ws.current_project.as_ref().unwrap();
    let flow = SemanticTemplate {
        source: original.nodes[0].node_id.clone(),
        ..Default::default()
    }
    .apply(&original, &ws)?
    .graph;
    call(&mut engine, SaveProject, project.workflow_patch(&flow))?;
    let embedding = flow
        .nodes
        .iter()
        .find(|n| n.node_type == "semantic_embedding")
        .unwrap();
    let experiment = |unit: &str| {
        json!({"project_id":project.id,"experiment":{
            "name":"向量粒度","workflow_id":flow.workflow_id,
            "variant_matrix":[{"label":"句子","node_overrides":{(embedding.node_id.clone()):{"unit":unit}}}]
        }})
    };
    call(&mut engine, SaveExperimentSpec, experiment("sentence"))?;
    assert!(call(&mut engine, SaveExperimentSpec, experiment("unknown")).is_err());
    call(
        &mut engine,
        UpdateCorpusDocument,
        json!({"project_id":project.id,"document":{"raw_text":"市内交通与地铁","title":"城市交通"}}),
    )?;
    for (mode, expected) in [
        ("compatibility", "此计算模式已停用"),
        ("reference", "此计算模式已停用"),
        ("auto", "模型中心"),
    ] {
        let result = call(
            &mut engine,
            RunWorkflow,
            json!({"project_id":project.id,"execution_mode":mode}),
        );
        let error = format!("{:#}", result.err().context("run succeeded unexpectedly")?);
        ensure!(error.contains(expected), "{error}");
    }
    assert!(!config.workspace.join("models/bge-small-zh-v1.5").exists());
    Ok(())
}

#[test]
#[ignore = "requires native resources and a local bge-small-zh-v1.5-int8 fixture"]
fn semantic_saved_graph_uses_host_model_and_incremental_cache() -> Result<()> {
    let Some(source) = env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").filter(|s| !s.is_empty()) else {
        eprintln!(
            "No optional TEXTFLOW_TEST_MODEL_SOURCE fixture supplied; model-free coverage only."
        );
        return Ok(());
    };
    let source = std::path::PathBuf::from(source);
    let (_dir, config, mut engine, ws) = setup()?;
    let model = textflow_models::model("bge-small-zh-v1.5-int8")?;
    call(
        &mut engine,
        InstallModel,
        json!({"source":"offline","model_id":model.id,"path":source,"fingerprint":model.fingerprint(),"root":ws.model_root}),
    )?;
    let project = ws.current_project.as_ref().unwrap();
    let dir = &ws
        .recent_projects
        .iter()
        .find(|p| p.id == project.id)
        .unwrap()
        .path;
    let initial = starter(&ws);
    let edit = SemanticTemplate {
        source: initial.nodes[0].node_id.clone(),
        model: model.id.clone(),
        preset: Preset::Search,
        query: "绿色生态".into(),
        csv: true,
        ..Default::default()
    }
    .apply(&initial, &ws)?;
    let mut flow = edit.graph;
    call(&mut engine, SaveProject, project.workflow_patch(&flow))?;
    for text in [
        "低碳城市与绿色生态环境",
        "城市通勤与换乘服务",
        "知识网络的研究方法",
    ] {
        call(
            &mut engine,
            UpdateCorpusDocument,
            json!({"project_id":project.id,"document":{"title":text,"raw_text":text}}),
        )?;
    }
    let run = |mode: &str| json!({"project_id":project.id,"execution_mode":"auto","run_mode":mode});
    let cold = call(&mut engine, RunWorkflow, run("full"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(cold.result_counts["semantic_embedding"], 3);
    assert_eq!(cold.result_counts["semantic_search"], 3);
    let trace = &cold.latest().unwrap()["execution_plan"];
    let group = &trace["operations"]["semantic_embedding"]["details"];
    assert_eq!(group["analysis_options"]["hybrid"], true);
    assert_eq!(group["semantic_operator"], "semantic_embedding");
    assert_eq!(
        trace["operations"]["semantic_search"]["details"]["semantic_operator"],
        "semantic_search"
    );
    assert_eq!(
        trace["operations"]["semantic_embedding"]["details"]["batches"][0]["inferred"],
        3
    );
    let request = exchange::load(&dir.join(field(trace, "request_path")))?;
    assert_eq!(
        request.options.semantic.unwrap().model_versions[&model.id],
        model.fingerprint()
    );
    assert!(dir.join("cache/vectors-v1.sqlite").is_file());
    drop(engine);
    let mut engine = Session::new(config);
    call(&mut engine, LoadWorkspace, json!({}))?;
    call(&mut engine, OpenProject, json!({"project_id":project.id}))?;
    flow.node_mut(&edit.focus).unwrap().config["query"] = json!("城市公共交通");
    call(&mut engine, SaveProject, project.workflow_patch(&flow))?;
    let hot = call(&mut engine, RunWorkflow, run("incremental"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let details =
        &hot.latest().unwrap()["execution_plan"]["operations"]["semantic_embedding"]["details"];
    assert_eq!(details["batches"][0]["cache_hits"], 3);
    assert_eq!(details["batches"][0]["inferred"], 0);
    assert_eq!(details["batches"][1]["inferred"], 1);
    let full = call(&mut engine, RunWorkflow, run("full"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(
        full.latest().unwrap()["execution_plan"]["operations"]["semantic_embedding"]["details"]["batches"]
            [0]["cache_hits"],
        0
    );
    assert_eq!(
        full.results["semantic_search"],
        hot.results["semantic_search"]
    );
    call(
        &mut engine,
        RemoveModel,
        json!({"model_id":model.id,"fingerprint":model.fingerprint(),"root":ws.model_root}),
    )?;
    let failure = call(&mut engine, RunWorkflow, run("incremental"))
        .err()
        .context("stale plan reused a removed model")?;
    assert!(format!("{failure:#}").contains("模型中心"));
    let old = call(
        &mut engine,
        LoadResult,
        json!({"project_id":project.id,"key":"semantic_embedding"}),
    )?;
    assert_eq!(old.value["rows"].as_array().unwrap().len(), 3);
    // Recreate an earlier report after changing the query and removing the
    // weights. Explain the recorded ranking without inference or side effects.
    let saved = call(
        &mut engine,
        ExportProject,
        json!({"project_id":project.id,"from_snapshot":true,"run_id":cold.latest().unwrap()["run_id"],"formats":["html"]}),
    )?.value;
    let archive = Path::new(field(&saved, "export_dir"));
    let html = std::fs::read_to_string(archive.join("report.html"))?;
    assert!(
        html.contains("BM25") && html.contains(&model.id),
        "missing model or scoring information"
    );
    Ok(())
}
