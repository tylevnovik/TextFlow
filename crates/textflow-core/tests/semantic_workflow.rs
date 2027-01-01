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

// These single-writer fixtures apply several variants to the same workflow.
// Each variant replaces the most recently saved graph in its private project.
fn save_variant(engine: &mut Session, project_id: &str, graph: &Workflow) -> Result<()> {
    let current = call(engine, LoadWorkspace, json!({}))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(current.id, project_id);
    call(engine, SaveProject, current.workflow_patch(graph))?;
    Ok(())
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
    assert_eq!(
        ws.node_definitions.len(),
        51 + textflow_core::semantic::NODES.len()
            + textflow_core::workflow::DOCUMENT_NODES.len()
            + textflow_core::views::NODES.len()
    );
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
fn fixed_queries_roundtrip_with_distinct_search_and_rerank_nodes() -> Result<()> {
    let (_dir, _config, mut engine, ws) = setup()?;
    let original = starter(&ws);
    let mut template = SemanticTemplate {
        source: original.nodes[0].node_id.clone(),
        preset: Preset::Search,
        query: "怎样减少地铁通勤时间？".into(),
        additional_queries: vec!["工作路上如何省时".into()],
        hybrid: true,
        bm25_k1: 2.2,
        bm25_b: 0.8,
        rrf_constant: 25,
        semantic_weight: 2.5,
        lexical_weight: 0.5,
        rerank: true,
        csv: true,
        ..Default::default()
    };
    let edit = template.apply(&original, &ws)?;
    let project = ws.current_project.as_ref().unwrap();
    let saved = call(
        &mut engine,
        SaveProject,
        project.workflow_patch(&edit.graph),
    )?
    .workspace
    .unwrap();
    let graph = saved.current_project.as_ref().unwrap().workflow().unwrap();
    let search = graph
        .nodes
        .iter()
        .filter(|n| n.node_type == "semantic_search")
        .collect::<Vec<_>>();
    assert_eq!(search.len(), 2);
    assert_eq!(search[0].config["query"], template.query);
    assert_eq!(search[1].config["query"], template.additional_queries[0]);
    assert_ne!(search[0].position.y, search[1].position.y);
    for node in search {
        assert_eq!(node.config["bm25_k1"], 2.2);
        assert_eq!(node.config["bm25_b"], 0.8);
        assert_eq!(node.config["rrf_constant"], 25);
        assert_eq!(node.config["semantic_weight"], 2.5);
        assert_eq!(node.config["lexical_weight"], 0.5);
        assert!(graph.edges.iter().any(|edge| {
            edge.from_node == node.node_id
                && graph
                    .node(&edge.to_node)
                    .is_some_and(|n| n.node_type == "semantic_rerank")
        }));
    }
    let inspection = inspect_workflow(graph).unwrap();
    assert_eq!(inspection.models, edit.models);
    template.additional_queries[0] = "a".repeat(385);
    assert!(template.apply(&original, &ws).is_err());
    template.additional_queries.clear();
    template.semantic_weight = 0.;
    template.lexical_weight = 0.;
    assert!(template.apply(&original, &ws).is_err());
    template.hybrid = false;
    assert!(template.apply(&original, &ws).is_ok());
    Ok(())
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
            input_source: semantic::ClassificationSource::Body,
            classification_unit: semantic::Unit::Sentence,
            min_margin: 0.02,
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
            if semantic::classification_column(&node.node_type).is_some() {
                assert_eq!(cfg["input_source"], "body");
                assert_eq!(cfg["classification_unit"], "sentence");
                assert_eq!(cfg["min_margin"], 0.02);
            }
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
#[ignore = "requires native resources, a local minilm-xnli fixture and textflow-infer"]
fn classification_review_real_model_archive_and_reopen() -> Result<()> {
    let Some(source) = env::var_os("TEXTFLOW_TEST_CLASSIFIER_SOURCE").filter(|s| !s.is_empty())
    else {
        eprintln!("Skipped the optional offline minilm-xnli test.");
        return Ok(());
    };
    let (_dir, config, mut engine, ws) = setup()?;
    let model = textflow_models::model("minilm-xnli")?;
    call(
        &mut engine,
        InstallModel,
        json!({"source":"offline","model_id":model.id,"path":std::path::PathBuf::from(source),"fingerprint":model.fingerprint(),"root":ws.model_root}),
    )?;
    let project = ws.current_project.as_ref().unwrap();
    let initial = starter(&ws);
    let edit = SemanticTemplate {
        source: initial.nodes[0].node_id.clone(),
        preset: Preset::Stance,
        claim: "应当取消停车收费。".into(),
        input_source: semantic::ClassificationSource::Body,
        stance_min_confidence: 0.8,
        ..Default::default()
    }
    .apply(&initial, &ws)?;
    let mut graph = edit.graph;
    call(&mut engine, SaveProject, project.workflow_patch(&graph))?;
    let mut add = |title: &str, text: &str| -> Result<()> {
        call(
            &mut engine,
            UpdateCorpusDocument,
            json!({"project_id":project.id,
            "document":{"title":title,"raw_text":format!("{title}\n\n{text}")}}),
        )?;
        Ok(())
    };
    for (i, text) in [
        "我支持取消停车收费，停车应当免费。",
        "我反对取消停车收费，停车不应当免费。",
        "今天下午三点，市民在广场开会。",
        "他支持取消停车收费，但我不支持。",
        "我强烈反对取消停车收费。",
        "并不是说我反对取消停车收费，我是赞成的。",
        "为什么又涨价？这服务真是好极了。",
        "我爱这家店，真心推荐，服务特别好！",
        "我讨厌这家店，服务糟糕透了，再也不来了。",
        "这家店位于地铁站旁边，营业时间为九点到十八点。",
        "我不支持取消停车收费。",
        "I do not support abolishing parking fees.",
    ]
    .iter()
    .enumerate()
    {
        add(&format!("案例 {}", char::from(b'A' + i as u8)), text)?;
    }
    let run = json!({"project_id":project.id,"execution_mode":"auto"});
    let first = call(&mut engine, RunWorkflow, run.clone())?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let rows = first.results["semantic_stance"]
        .as_array()
        .context("missing stance")?;
    let e = rows
        .iter()
        .find(|r| r["title"] == "案例 E")
        .context("missing E")?;
    assert_eq!(e["stance"], "待确认");
    assert_eq!(e["model_label"], "支持");
    assert!(e["score_margin"].as_f64().unwrap() < 0.002);
    let target = json!({"run_id":first.latest().unwrap()["run_id"],"result_key":"semantic_stance","doc_id":e["doc_id"]});
    let queue = json!({"project_id":project.id,"task":{"selection":"pending","target_ref":target,"review_type":"semantic_stance"}});
    assert_eq!(
        call(&mut engine, CreateReviewTask, queue.clone())?.value["added"],
        8
    );
    let second = call(&mut engine, CreateReviewTask, queue)?;
    assert_eq!(second.value["duplicates"], 8);
    let tasks = second
        .workspace
        .unwrap()
        .current_project
        .unwrap()
        .review_tasks;
    assert_eq!(tasks.len(), 8);
    let task = tasks
        .iter()
        .find(|q| q["target_ref"] == target)
        .context("missing queued document")?;
    call(
        &mut engine,
        ResolveReviewTask,
        json!({"project_id":project.id,"review_id":task["review_id"],
        "resolution":{"decision":"resolve","human_label":"反对","reason":"明确写出强烈反对。"}}),
    )?;
    let tail = "我完全赞同，应当取消停车收费。";
    let context="公示材料列出会场地址、联系人、日期与讨论流程。现场分发纸质资料，每份材料均有编号。工作人员负责现场签到和记录。".repeat(14);
    call(
        &mut engine,
        UpdateCorpusDocument,
        json!({"project_id":project.id,"document":{"doc_id":e["doc_id"],
        "raw_text":format!("案例 E\n\n{context}{tail}")}}),
    )?;
    graph.node_mut(&edit.focus).unwrap().config["classification_unit"] = "sentence".into();
    call(&mut engine, SaveProject, first.workflow_patch(&graph))?;
    let rerun = call(&mut engine, RunWorkflow, run)?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    drop(engine);
    let mut engine = Session::new(config);
    call(&mut engine, LoadWorkspace, json!({}))?;
    call(&mut engine, OpenProject, json!({"project_id":project.id}))?;
    let mut detail =
        json!({"project_id":project.id,"classification_view":"detail","target_ref":target});
    let original = call(&mut engine, ListReviewTasks, detail.clone())?.value;
    assert_eq!(original["windows"][0]["text"], "我强烈反对取消停车收费。");
    assert_eq!(original["task"]["resolution"]["human_label"], "反对");
    detail["target_ref"]["run_id"] = rerun.latest().unwrap()["run_id"].clone();
    let changed = call(&mut engine, ListReviewTasks, detail)?.value;
    assert!(changed["task"].is_null());
    let windows = changed["windows"].as_array().unwrap();
    assert!(windows.len() > 3);
    assert_eq!(windows.last().unwrap()["text"], tail);
    assert_eq!(windows.last().unwrap()["label"], "支持");
    let receipt = call(
        &mut engine,
        ExportProject,
        json!({"project_id":project.id,"human_review":true,"target_ref":target}),
    )?
    .value;
    let csv = std::fs::read_to_string(field(&receipt["files"][0], "path"))?;
    assert!(
        csv.contains("明确写出强烈反对。")
            && csv.contains("model_label")
            && csv.contains("human_label")
    );
    // Freeze a version from the reopened project. No current corpus or model
    // operation participates when reinterpreting the archived probabilities.
    let snapshot = call(&mut engine, OpenProject, json!({"project_id":project.id}))?
        .workspace
        .unwrap();
    let saved = snapshot.current_project.as_ref().unwrap();
    let choices = textflow_core::views::review_choices(saved, "");
    assert_eq!(choices.len(), 2);
    let old_set = choices[1].0.clone();
    let artifact = |r: &Value| {
        textflow_core::model::rows(&r["artifacts"])
            .iter()
            .find(|a| a["result_key"] == "semantic_stance")
            .unwrap()["artifact_id"]
            .clone()
    };
    let mut revised = starter(&snapshot);
    revised.nodes.clear();
    let mut append =
        |kind: &str| revised.add(snapshot.definition(kind).unwrap(), Default::default());
    let table = append("table_input");
    let score = append("class_scores");
    let decision = append("class_decision");
    let apply = append("apply_review");
    revised.node_mut(&table).unwrap().config["artifact_id"] = artifact(first.latest().unwrap());
    revised.node_mut(&decision).unwrap().config["min_confidence"] = json!(0.0);
    revised.node_mut(&apply).unwrap().config["review_set"] = json!(old_set);
    revised.node_mut(&apply).unwrap().config["review_policy"] = "only".into();
    for (a, b) in [(&table, &score), (&score, &decision), (&decision, &apply)] {
        let key = revised.node(a).unwrap().outputs[0].port_id.clone();
        revised.connect(a, &key, b, "table_in", &snapshot.port_compatibility)?;
    }
    let rerate = |engine: &mut Session, flow: &Workflow| -> Result<_> {
        save_variant(engine, &saved.id, flow)?;
        let outcome = call(
            engine,
            RunWorkflow,
            json!({"project_id":project.id,"execution_mode":"auto"}),
        )?;
        Ok(outcome.workspace.unwrap().current_project.unwrap())
    };
    let scored = rerate(&mut engine, &revised)?;
    let checked = &scored.results["reviewed_decisions"][0];
    assert_eq!(checked["original_decision"], "待确认");
    assert_eq!(checked["model_label"], "支持");
    assert_eq!(checked["machine_decision"], "支持");
    assert_eq!(checked["human_label"], "反对");
    assert_eq!(checked["decision"], "反对");
    assert_eq!(checked["review_id"], task["review_id"]);
    assert_eq!(scored.result_counts["reviewed_decisions"], 1);
    assert_eq!(scored.result_counts["class_scores"], rows.len());
    assert!(scored.results["semantic_stance"].is_null());
    let answer = call(
        &mut engine,
        ResolveReviewTask,
        json!({"project_id":project.id,"review_id":task["review_id"],
        "expected_resolved_at":original["task"]["resolved_at"],
        "resolution":{"decision":"resolve","human_label":"存疑","reason":"复核修订测试"}}),
    )?
    .workspace
    .unwrap();
    let current = answer.current_project.as_ref().unwrap();
    let new_set = textflow_core::views::review_choices(current, "")[1]
        .0
        .clone();
    assert_ne!(old_set, new_set);
    revised.node_mut(&decision).unwrap().config["min_confidence"] = json!(1.0);
    let again = rerate(&mut engine, &revised)?;
    assert_eq!(
        again.results["reviewed_decisions"][0]["machine_decision"],
        "待确认"
    );
    assert_eq!(again.results["reviewed_decisions"][0]["decision"], "反对");
    revised.node_mut(&apply).unwrap().config["review_set"] = json!(new_set);
    let updated = rerate(&mut engine, &revised)?;
    assert_eq!(updated.results["reviewed_decisions"][0]["decision"], "存疑");
    assert_eq!(updated.results["reviewed_decisions"][0]["pending"], true);
    revised.node_mut(&table).unwrap().config["artifact_id"] = artifact(rerun.latest().unwrap());
    let mismatch = rerate(&mut engine, &revised)?;
    assert_eq!(mismatch.latest().unwrap()["status"], "partial");
    assert!(mismatch.results["reviewed_decisions"].is_null());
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
    call(&mut engine, SaveProject, cold.workflow_patch(&flow))?;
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
    // The visible embedding table and an external feature table must be
    // usable with the very same downstream projection and evaluator.
    let mut shared = flow.clone();
    let embed = shared
        .nodes
        .iter_mut()
        .find(|n| n.node_type == "semantic_embedding")
        .unwrap();
    embed.config["export_vectors"] = json!(true);
    let producer = embed.node_id.clone();
    let mut add = |kind: &str| shared.add(ws.definition(kind).unwrap(), Default::default());
    let matrix = add("vector_matrix");
    let members = add("matrix_clusters");
    let metrics = add("matrix_evaluation");
    shared.node_mut(&members).unwrap().config["groups"] = json!(2);
    for (from, out, to, input) in [
        (&producer, "semantic_embedding", &matrix, "table_in"),
        (&matrix, "vector_space", &members, "table_in"),
        (&matrix, "vector_space", &metrics, "left_table_in"),
        (&members, "matrix_members", &metrics, "right_table_in"),
    ] {
        shared.connect(from, out, to, input, &ws.port_compatibility)?;
    }
    call(&mut engine, SaveProject, full.workflow_patch(&shared))?;
    let compared = call(&mut engine, RunWorkflow, run("incremental"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(
        compared.latest().unwrap()["status"],
        "completed",
        "{:?}",
        compared.latest().unwrap()["node_runs"]
    );
    assert_eq!(compared.result_counts["vector_space"], 3);
    assert_eq!(compared.results["matrix_metrics"][0]["cluster_size"], 3);
    assert_eq!(
        compared.results["matrix_metrics"][0]["evaluation_dimensions"],
        compared.results["semantic_embedding"][0]["dimensions"]
    );
    assert_eq!(
        compared.latest().unwrap()["execution_plan"]["operations"]["semantic_embedding"]["details"]
            ["batches"][0]["inferred"],
        0
    );
    saved_query_variants(&mut engine, &ws, &flow, full.latest().unwrap())?;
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
        save_variant(engine, &project.id, graph)?;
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

    if let Some(source) = env::var_os("TEXTFLOW_TEST_ORT_SOURCE").filter(|v| !v.is_empty()) {
        let pack = textflow_models::model(textflow_models::acceleration::ID)?;
        call(
            &mut engine,
            InstallModel,
            json!({"source":"offline","model_id":pack.id,"path":std::path::PathBuf::from(source),"fingerprint":pack.fingerprint(),"root":ws.model_root}),
        )?;
        graph.node_mut(&vectors).unwrap().config["backend"] = json!("ort");
        let cold = run(&mut engine, &graph)?;
        assert_eq!(cold["models"][&pack.id], pack.fingerprint());
        assert_eq!(cold["batches"][0]["cache_hits"], 0);
        assert_eq!(cold["batches"][0]["inferred"], 7);
        assert_eq!(
            cold["batches"][0]["engine"],
            semantic::Backend::Ort.cache_namespace()
        );
        graph.node_mut(&edit.focus).unwrap().config["query"] = json!("换乘站点");
        let hit = run(&mut engine, &graph)?;
        assert_eq!(hit["batches"][0]["cache_hits"], 7);
        assert_eq!(hit["batches"][1]["inferred"], 1);
    }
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

/// Edit one query, add another, and compare the stored per-query methods.
fn saved_query_variants(
    engine: &mut Session,
    ws: &Workspace,
    graph: &Workflow,
    previous: &Value,
) -> Result<()> {
    let project = ws.current_project.as_ref().unwrap();
    let source = graph
        .nodes
        .iter()
        .find(|n| n.node_type == "semantic_embedding")
        .unwrap();
    let mut graph = SemanticTemplate {
        preset: Preset::Search,
        source: source.node_id.clone(),
        query: "低碳城市与绿色生态环境".into(),
        hybrid: true,
        rrf_constant: 25,
        semantic_weight: 2.5,
        lexical_weight: 0.5,
        ..Default::default()
    }
    .apply(graph, ws)?
    .graph;
    graph
        .nodes
        .iter_mut()
        .find(|n| n.node_type == "semantic_search")
        .unwrap()
        .config["query"] = json!("zxqvn987654");
    save_variant(engine, &project.id, &graph)?;
    let saved = call(
        engine,
        RunWorkflow,
        json!({"project_id":project.id,"execution_mode":"auto","run_mode":"incremental"}),
    )?
    .workspace
    .unwrap()
    .current_project
    .unwrap();
    let latest = saved.latest().unwrap();
    let trace = &latest["execution_plan"];
    let fallback = &saved.results["semantic_search"][0];
    let fused = &saved.results["semantic_search__2"][0];
    assert_eq!(fallback["search_method"], "cosine");
    assert!(fallback["fallback_reason"].is_string());
    assert_eq!(fused["search_method"], "bm25_rrf");
    assert_eq!(fused["rrf_constant"], 25);
    assert_eq!(fused["semantic_weight"], 2.5);
    for key in ["semantic_search", "semantic_search__2"] {
        let audit = textflow_core::retrieval::audit(trace, key);
        assert_eq!(audit["method"], saved.results[key][0]["search_method"]);
        assert_eq!(audit["query"], saved.results[key][0]["query"]);
    }
    let compared = call(engine, CompareRuns, json!({"project_id":project.id,"left_run_id":previous["run_id"],"right_run_id":latest["run_id"]}))?.value;
    let queries = compared["search_comparison"].as_array().unwrap();
    assert_eq!(queries.len(), 2);
    assert_eq!(queries[0]["left"]["query"], "城市公共交通");
    assert_eq!(queries[0]["right"]["query"], "zxqvn987654");
    assert_eq!(queries[0]["right"]["hits"][0], *fallback);
    assert_eq!(queries[1]["right"]["hits"][0], *fused);
    let export = call(engine,ExportProject,json!({"project_id":project.id,"from_snapshot":true,"run_id":latest["run_id"],"formats":["csv","html"]}))?.value;
    let folder = Path::new(field(&export, "export_dir"));
    let html = std::fs::read_to_string(folder.join("report.html"))?;
    assert!(html.contains("回退") && html.contains("语义权重 2.5"));
    let csv = std::fs::read_to_string(folder.join("semantic_search.csv"))?;
    assert!(csv.contains("fallback_reason") && csv.contains("余弦相似度"));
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
        save_variant(engine, &project.id, g)?;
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

#[test]
#[ignore = "requires bundled NTRS and an approved multilingual or BGE model fixture"]
fn research_mapping_uses_saved_profile_and_reuses_all_48_embeddings() -> Result<()> {
    let (name, source) = if let Some(p) =
        env::var_os("TEXTFLOW_TEST_RESEARCH_SOURCE").filter(|p| !p.is_empty())
    {
        ("multilingual-e5-small", p)
    } else if let Some(p) = env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").filter(|p| !p.is_empty()) {
        ("bge-small-zh-v1.5-int8", p)
    } else {
        eprintln!("No model fixture supplied. Research input coverage tested separately.");
        return Ok(());
    };
    let (_dir, config, mut engine, ws) = setup()?;
    let model = textflow_models::model(name)?;
    call(
        &mut engine,
        InstallModel,
        json!({"source":"offline","model_id":name,"path":std::path::PathBuf::from(source),"fingerprint":model.fingerprint(),"root":ws.model_root}),
    )?;
    let id = "project-open-mixed-03";
    let open = json!({"project_id":id});
    let ws = call(&mut engine, OpenProject, open.clone())?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let selection: Vec<_> = ["ntrs-patent", "ntrs-paper"]
        .into_iter()
        .flat_map(|profile| {
            ws.corpus
                .iter()
                .filter(move |d| d["source_profile"] == profile)
                .take(24)
                .map(|d| field(d, "doc_id"))
        })
        .collect();
    assert_eq!(selection.len(), 48);
    let mut start = starter(&ws);
    start.nodes[0].config = json!({"mode":"selected_documents","selected_doc_ids":selection});
    let template = SemanticTemplate {
        source: start.nodes[0].node_id.clone(),
        model: name.into(),
        preset: Preset::Research,
        discipline_field: "category_or_tag".into(),
        ..Default::default()
    };
    let edit = template.apply(&start, &ws)?;
    let mut flow = edit.graph;
    let study = flow
        .nodes
        .iter_mut()
        .find(|n| n.node_type == "semantic_research")
        .unwrap();
    let node_id = study.node_id.clone();
    for (key, value) in [
        ("min_similarity", json!(0.3)),
        ("top_k", json!(3)),
        ("cluster_k", json!(4)),
        ("prior_limit", json!(128)),
    ] {
        study.config[key] = value;
    }
    let preview = |flow: &Workflow| -> Result<String> {
        Ok(inspect_workflow(flow)
            .unwrap()
            .preview_input(ws.corpus.as_slice())
            .research_coverage
            .join(""))
    };
    let before = preview(&flow)?;
    assert!(before.contains("未识别 48 篇"), "{before}");
    let run = |engine: &mut Session, g: &Workflow| -> Result<_> {
        save_variant(engine, &project.id, g)?;
        Ok(call(
            engine,
            RunWorkflow,
            json!({"project_id":id,"execution_mode":"auto","run_mode":"incremental"}),
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
    };
    let first = run(&mut engine, &flow)?;
    let first_id = field(first.latest().unwrap(), "run_id");
    let coverage = |p: &Value| {
        p["node_runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["node_id"] == node_id)
            .unwrap()["research_coverage"]
            .clone()
    };
    let a = coverage(first.latest().unwrap());
    assert_eq!(a["papers"], 0, "{a}");
    assert_eq!(a["patents"], 0);
    assert_eq!(first.result_counts["research_novelty"], 48);
    assert_eq!(first.result_counts.get("research_transfer"), Some(&0));
    let notes = textflow_compute::exchange::semantic_notes(
        first.latest().unwrap()["execution_plan"]["operations"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.as_str(), &v["details"])),
    )
    .join("\n");
    assert!(
        notes.contains("论文与专利关联没有结果") && notes.contains("未匹配 48"),
        "{notes}"
    );
    assert!(
        a["empty_reasons"]["research_transfer"]
            .as_str()
            .unwrap()
            .contains("类型")
    );
    let study = flow.node_mut(&node_id).unwrap();
    study.config["kind_field"] = json!("source_profile");
    study.config["kind_aliases"] = json!("ntrs-paper=论文\nntrs-patent=专利");
    let after = preview(&flow)?;
    assert!(
        after.contains("论文 24 篇、专利 24 篇、未识别 0 篇"),
        "{after}"
    );
    let second = run(&mut engine, &flow)?;
    let b = coverage(second.latest().unwrap());
    assert_eq!(b["papers"], 24);
    assert_eq!(b["patents"], 24);
    for key in [
        "research_novelty",
        "research_disciplines",
        "research_institutions",
        "research_emerging",
        "research_drift",
    ] {
        assert_eq!(
            first.result_counts.get(key),
            second.result_counts.get(key),
            "{key}"
        );
    }
    if name == "multilingual-e5-small" {
        for (key, n) in [
            ("research_transfer", 42),
            ("research_routes", 14),
            ("research_convergence", 14),
            ("research_gaps", 1),
        ] {
            assert_eq!(second.result_counts[key], n, "{key}");
        }
    }
    let check_hot = |p: &Value| {
        let batch =
            &p["execution_plan"]["operations"]["semantic_embedding"]["details"]["batches"][0];
        assert_eq!(batch["inferred"], 0, "{batch}");
        assert_eq!(batch["cache_hits"], 48);
    };
    check_hot(second.latest().unwrap());
    flow.node_mut(&node_id).unwrap().config["research_group_field"] = json!("missing_groups");
    let third = run(&mut engine, &flow)?;
    let c = coverage(third.latest().unwrap());
    assert_eq!(c["grouping"]["method"], "supplied");
    assert_eq!(c["ungrouped"], 48);
    assert!(
        c["empty_reasons"]["research_gaps"]
            .as_str()
            .unwrap()
            .contains("组号")
    );
    check_hot(third.latest().unwrap());
    eprintln!(
        "model {name}, before {before}, after {after}, counts {:?}",
        second.result_counts
    );
    drop(engine);
    let mut engine = Session::new(config);
    call(&mut engine, LoadWorkspace, json!({}))?;
    let reopened = call(&mut engine, OpenProject, open)?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(coverage(reopened.latest().unwrap()), c);
    let old = reopened
        .run_history
        .iter()
        .find(|r| r["run_id"] == first_id)
        .unwrap();
    assert_eq!(coverage(old), a);
    Ok(())
}
