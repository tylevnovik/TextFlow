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
            backend: "specialized".into(),
            source: original.nodes[0].node_id.clone(),
            csv: true,
            rerank: true,
            top_k: 20,
            neighbor_limit: 11,
            duplicate_limit: 9,
            search_limit: 8,
            search_min_similarity: 0.51,
            rerank_limit: 3,
            cluster_iterations: 17,
            topic_terms: 6,
            projection_iterations: 50,
            entity_types: vec!["PER".into(), "ORG".into()],
            sentiment_min_confidence: 0.66,
            ner_min_confidence: 0.67,
            zero_shot_min_confidence: 0.68,
            stance_min_confidence: 0.69,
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
            let cfg = &node.config;
            match node.node_type.as_str() {
                "semantic_embedding" => assert_eq!(cfg["top_k"], 20),
                "semantic_neighbors" => assert_eq!(cfg["neighbor_limit"], 11),
                "semantic_duplicates" => assert_eq!(cfg["duplicate_limit"], 9),
                "semantic_search" => {
                    assert_eq!(cfg["search_min_similarity"], 0.51);
                    assert_eq!(cfg["search_limit"], 8);
                }
                "semantic_rerank" => assert_eq!(cfg["rerank_limit"], 3),
                "semantic_clusters" => assert_eq!(cfg["cluster_iterations"], 17),
                "semantic_projection" => assert_eq!(cfg["projection_iterations"], 50),
                "semantic_topics" => assert_eq!(cfg["topic_terms"], 6),
                "semantic_ner" => {
                    assert_eq!(cfg["entity_types"], json!(["PER", "ORG"]));
                    assert_eq!(cfg["min_confidence"], 0.67);
                }
                "semantic_sentiment" => assert_eq!(cfg["min_confidence"], 0.66),
                "semantic_zero_shot" => assert_eq!(cfg["min_confidence"], 0.68),
                "semantic_stance" => assert_eq!(cfg["min_confidence"], 0.69),
                _ => {}
            }
            if matches!(
                node.node_type.as_str(),
                "semantic_embedding"
                    | "semantic_ner"
                    | "semantic_sentiment"
                    | "semantic_stance"
                    | "semantic_zero_shot"
            ) {
                assert_eq!(node.config["backend"], "specialized");
            }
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
    let keyword_template: SemanticTemplate = serde_json::from_value(json!({
        "preset":"phrases","source":original.nodes[0].node_id,
        "keyword_method":"embedrank","keyword_k":8,"candidate_limit":48,
        "mmr":true,"mmr_lambda":0.55
    }))?;
    let edit = keyword_template.apply(&original, &ws)?;
    let restored: Workflow = serde_json::from_value(serde_json::to_value(&edit.graph)?)?;
    let keyword_node = restored.node(&edit.focus).unwrap();
    assert_eq!(keyword_node.node_type, "semantic_keywords");
    assert_eq!(keyword_node.config["keyword_method"], "embedrank");
    assert_eq!(keyword_node.config["mmr"], true);
    assert_eq!(keyword_node.config["mmr_lambda"], 0.55);
    assert_eq!(keyword_node.config["keyword_k"], 8);
    assert_eq!(keyword_node.config["candidate_limit"], 48);
    assert_eq!(inspect_workflow(&restored).unwrap().models, edit.models);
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
    let keyword_run = saved_keyword_variants(&mut engine, &ws, &flow)?;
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
    assert!(!html.contains("EmbedRank"), "history used today's graph");
    let saved = call(
        &mut engine,
        ExportProject,
        json!({"project_id":project.id,"from_snapshot":true,"run_id":keyword_run,"formats":["html"]}),
    )?.value;
    let html = std::fs::read_to_string(Path::new(field(&saved, "export_dir")).join("report.html"))?;
    assert!(
        html.contains("EmbedRank")
            && html.contains("MMR")
            && html.contains("相关性权重为 0")
            && html.contains("mmr_score")
    );
    Ok(())
}

#[test]
#[ignore = "requires native resources and a local bge-small-zh-v1.5-int8 fixture"]
fn saved_engine_switch_does_not_reuse_another_engines_vectors() -> Result<()> {
    let Some(source) = env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").filter(|s| !s.is_empty()) else {
        ensure!(
            env::var("TEXTFLOW_TEST_VULKAN").as_deref() != Ok("1"),
            "Vulkan workflow test requires TEXTFLOW_TEST_MODEL_SOURCE"
        );
        return Ok(());
    };
    let (_dir, _config, mut engine, ws) = setup()?;
    let model = textflow_models::model("bge-small-zh-v1.5-int8")?;
    call(
        &mut engine,
        InstallModel,
        json!({"source":"offline","model_id":model.id,"path":std::path::PathBuf::from(source),"fingerprint":model.fingerprint(),"root":ws.model_root}),
    )?;
    let project = ws.current_project.as_ref().unwrap();
    let initial = starter(&ws);
    let edit = SemanticTemplate {
        source: initial.nodes[0].node_id.clone(),
        model: model.id.clone(),
        preset: Preset::Search,
        query: "绿色生态".into(),
        backend: "rten_parallel".into(),
        ..Default::default()
    }
    .apply(&initial, &ws)?;
    let mut graph = edit.graph;
    let vectors = graph
        .nodes
        .iter()
        .find(|n| n.node_type == "semantic_embedding")
        .unwrap()
        .node_id
        .clone();
    graph.node_mut(&vectors).unwrap().config["batch_size"] = json!(2);
    for i in 0..7 {
        call(
            &mut engine,
            UpdateCorpusDocument,
            json!({"project_id":project.id,"document":{"title":format!("测试{i}"),"raw_text":format!("文献 {i} 的绿色公共交通研究")}}),
        )?;
    }
    let run = |engine: &mut Session, graph: &Workflow| -> Result<Value> {
        call(engine, SaveProject, project.workflow_patch(graph))?;
        let run = call(
            engine,
            RunWorkflow,
            json!({"project_id":project.id,"execution_mode":"auto","run_mode":"incremental"}),
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
        assert_eq!(run.result_counts["semantic_embedding"], 7);
        Ok(
            run.latest().unwrap()["execution_plan"]["operations"]["semantic_embedding"]["details"]
                .clone(),
        )
    };
    for (backend, policy) in [("rten_parallel", "batch"), ("specialized", "item")] {
        graph.node_mut(&vectors).unwrap().config["backend"] = json!(backend);
        let details = run(&mut engine, &graph)?;
        assert_eq!(details["backend"], backend);
        let batch = &details["batches"][0];
        assert_eq!(batch["cache_hits"], 0);
        assert_eq!(batch["cache_policy"], policy);
        assert_eq!(batch["inferred"], 7);
        assert_eq!(batch["batches"], 4);
        assert!(
            batch["engine"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{backend}/"))
        );
        if details["threads"].as_u64().unwrap() > 1 {
            assert!(batch["groups"].as_u64().unwrap() < 4);
        }
    }
    // Changing the query and the batch size should preserve the token-local
    // document vectors without reusing the old query vector.
    graph.node_mut(&edit.focus).unwrap().config["query"] = json!("轨道交通");
    graph.node_mut(&vectors).unwrap().config["batch_size"] = json!(4);
    let warm = run(&mut engine, &graph)?;
    assert_eq!(warm["batches"][0]["cache_hits"], 7);
    assert_eq!(warm["batches"][0]["groups"], 0);
    assert_eq!(warm["batches"][1]["inferred"], 1);

    if env::var("TEXTFLOW_TEST_VULKAN").as_deref() == Ok("1") {
        let gpu = semantic::Backend::SpecializedGpu;
        graph.node_mut(&vectors).unwrap().config["backend"] = json!(gpu);
        let cold = run(&mut engine, &graph)?;
        let batch = &cold["batches"][0];
        let kernel = batch["engine"].as_str().context("Vulkan engine missing")?;
        assert_eq!(cold["backend"], gpu.name());
        assert_eq!(batch["inferred"], 7);
        assert_eq!(batch["cache_hits"], 0);
        assert_eq!(batch["precision"], gpu.gpu_precision(kernel).unwrap());
        assert!(batch["gpu_profile"].is_string());
        assert_eq!(cold["batches"][1]["engine"], kernel);
        graph.node_mut(&edit.focus).unwrap().config["query"] = json!("公共交通");
        let hit = run(&mut engine, &graph)?;
        let cached = &hit["batches"][0];
        assert_eq!(cached["cache_hits"], 7);
        assert_eq!(cached["cache_engine"], kernel);
        assert_eq!(cached["gpu_profile"], batch["gpu_profile"]);
        assert_eq!(cached["precision"], batch["precision"]);
        assert!(cached["engine"].is_null());
        assert_eq!(hit["batches"][1]["inferred"], 1);
        assert_eq!(hit["batches"][1]["engine"], kernel);
    }
    Ok(())
}

/// Add a second consumer to the existing embedding. Switch an old node to
/// EmbedRank, then change only the MMR weight and reuse all model batches.
fn saved_keyword_variants(engine: &mut Session, ws: &Workspace, graph: &Workflow) -> Result<Value> {
    let project = ws.current_project.as_ref().unwrap();
    let embedding = graph
        .nodes
        .iter()
        .find(|n| n.node_type == "semantic_embedding")
        .unwrap();
    let edit = SemanticTemplate {
        preset: Preset::Phrases,
        source: embedding.node_id.clone(),
        keyword_method: semantic::semantic::KeywordMethod::EmbedRank,
        mmr: true,
        mmr_lambda: 0.,
        ..Default::default()
    }
    .apply(graph, ws)?;
    assert_eq!(edit.graph.nodes.len(), graph.nodes.len() + 1);
    let mut flow = edit.graph;
    let new_options = flow.node(&edit.focus).unwrap().config.clone();
    flow.node_mut(&edit.focus).unwrap().config = json!({"keyword_k":5,"candidate_limit":16});
    let run = |engine: &mut Session, g: &Workflow| -> Result<_> {
        call(engine, SaveProject, project.workflow_patch(g))?;
        let ws = call(
            engine,
            RunWorkflow,
            json!({"project_id":project.id,"execution_mode":"auto","run_mode":"incremental"}),
        )?
        .workspace
        .unwrap();
        let latest = ws.current_project.unwrap();
        let mut rows = call(
            engine,
            LoadResult,
            json!({"project_id":project.id,"key":"semantic_keywords"}),
        )?
        .value;
        assert!(rows["rows"].as_array().is_some_and(|rows| rows.len() > 3));
        Ok((latest.latest().unwrap().clone(), rows["rows"].take()))
    };
    let (legacy, old_rows) = run(engine, &flow)?;
    let group = &legacy["execution_plan"]["operations"]["semantic_embedding"]["details"];
    assert_eq!(
        group["analysis"]["keywords"]["method"],
        "document_phrase_cosine"
    );
    assert!(old_rows[0].get("mmr_score").is_none());

    flow.node_mut(&edit.focus).unwrap().config = new_options;
    let (diverse, diverse_rows) = run(engine, &flow)?;
    let details = &diverse["execution_plan"]["operations"]["semantic_embedding"]["details"];
    let audit = &details["analysis"]["keywords"];
    assert_eq!(audit["method"], "embedrank");
    assert_eq!(audit["content_embedding"]["tagger"], "jieba_zh_lexical_en");
    assert_eq!(audit["mmr_lambda"], 0.);
    assert!(audit["mmr_comparisons"].as_u64().unwrap() > 0);
    for row in diverse_rows.as_array().unwrap() {
        assert_eq!(row["mmr_score"], -row["max_similarity"].as_f64().unwrap());
    }

    flow.node_mut(&edit.focus).unwrap().config["mmr_lambda"] = json!(1.);
    let (relevant, ordered_rows) = run(engine, &flow)?;
    let details = &relevant["execution_plan"]["operations"]["semantic_embedding"]["details"];
    assert_eq!(details["analysis"]["keywords"]["mmr_lambda"], 1.);
    let batches = details["batches"].as_array().unwrap();
    assert!(!batches.is_empty() && batches.iter().all(|b| b["inferred"] == 0));
    let diverse_rows = diverse_rows.as_array().unwrap();
    let ordered_rows = ordered_rows.as_array().unwrap();
    assert_eq!(diverse_rows.len(), ordered_rows.len());
    for (a, b) in diverse_rows.iter().zip(ordered_rows) {
        assert_eq!(b["mmr_score"], b["score"]);
        assert_eq!(a["doc_id"], b["doc_id"]);
        assert_eq!(a["rank"], b["rank"]);
        if a["rank"] == 1 {
            assert_eq!(a["term"], b["term"]);
            assert_eq!(a["score"], b["score"]);
        }
    }
    Ok(diverse["run_id"].clone())
}
