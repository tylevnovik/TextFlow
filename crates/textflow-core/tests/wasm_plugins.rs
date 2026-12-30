//! Exercise the same engine session and graph editor APIs as Studio. Keep the
//! installed copy, the file under review and the project entirely disposable.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf, sync::Arc};
use textflow_compute::{exchange, wasm};
use textflow_core::{
    engine::{Action, Action::*, Config, Reply, Session},
    model::{Workspace, field, rows},
    workflow::{Position, Workflow},
};

fn call(session: &mut Session, action: Action, payload: Value) -> Result<Reply> {
    let response = session.execute(action, &payload, |_| {});
    response.with_context(|| format!("Executing {action:?}"))
}

fn rejected(session: &mut Session, action: Action, payload: Value, why: &str) -> Result<()> {
    let error = call(session, action, payload)
        .err()
        .with_context(|| format!("{action:?} unexpectedly succeeded"))?;
    ensure!(
        format!("{error:#}").contains(why),
        "Expected {why} in {error:#}"
    );
    Ok(())
}

fn graph(ws: &Workspace, flow: &mut Workflow, kind: &str) -> Result<[String; 2]> {
    // Keep the active workflow's identity, build its nodes from the current catalog.
    for n in std::mem::take(&mut flow.nodes) {
        flow.remove(&n.node_id);
    }
    let add = |flow: &mut Workflow, kind: &str| -> Result<String> {
        let def = ws
            .node_definitions
            .iter()
            .find(|n| n.kind == kind)
            .with_context(|| format!("Missing catalog entry {kind}"))?;
        Ok(flow.add(def, Position::default()))
    };
    let source = add(flow, "corpus_input")?;
    let tokens = add(flow, "tokenize")?;
    flow.node_mut(&tokens).unwrap().config["language_mode"] = "en".into();
    let filter = add(flow, "filter_terms")?;
    let frequency = add(flow, "frequency_statistics")?;
    let first = add(flow, kind)?;
    let second = add(flow, kind)?;
    assert_eq!(
        flow.node(&first).unwrap().config,
        json!({"min_tf":2,"show_count":true})
    );
    flow.node_mut(&second).unwrap().config = json!({"min_tf":3,"show_count":false});
    let save = add(flow, "save_csv")?;
    let map = add(flow, "map_terms")?;
    let cloud = add(flow, "word_cloud")?;
    flow.node_mut(&map).unwrap().config["weight_field"] = "share_percent".into();
    for (from, out, to, input) in [
        (&source, "corpus", &tokens, "corpus_in"),
        (&tokens, "token_corpus", &filter, "token_corpus_in"),
        (
            &filter,
            "filtered_token_corpus",
            &frequency,
            "token_corpus_in",
        ),
        (&frequency, "frequency_table", &first, "table_in"),
        (&frequency, "frequency_table", &second, "table_in"),
        (&first, "wasm_table", &save, "table_in"),
        (&second, "wasm_table", &save, "table_in"),
        (&first, "wasm_table", &map, "table_in"),
        (&map, "weighted_terms", &cloud, "terms_in"),
    ] {
        flow.connect(from, out, to, input, &ws.port_compatibility)?;
    }
    let info =
        textflow_core::inspect_workflow(flow).expect("Native graph with two catalog plugins");
    assert_eq!(info.outputs.len(), 1);
    assert_eq!(info.outputs[0].1, 2);
    Ok([first, second])
}

#[test]
#[ignore = "Needs the sealed native catalog and TEXTFLOW_TEST_WASM pointing to term_share.wasm"]
fn wasm_plugins_round_trip_through_native_engine() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("workspace");
    let config = Config::for_workspace(&root)?;
    let source = PathBuf::from(
        env::var_os("TEXTFLOW_TEST_WASM")
            .context("Set TEXTFLOW_TEST_WASM to the Rust term-share sample")?,
    );
    let bytes = wasm::read(&source)?;
    let file = temp.path().join("词频占比.wasm");
    fs::write(&file, &bytes)?;
    let mut session = Session::new(config.clone());
    call(&mut session, LoadWorkspace, json!({}))?;
    let inspected = call(&mut session, InspectPlugin, json!({"path":file}))?.value;
    assert_eq!(inspected["manifest"]["id"], "studio.term-share");
    let hash = field(&inspected, "sha256");
    assert_eq!(hash, wasm::digest(&bytes));
    let kind = format!("wasm_{hash}");
    let catalog_count = |session: &mut Session| -> Result<usize> {
        let catalog = call(session, GetNodeCatalog, json!({}))?.value;
        Ok(catalog["node_definitions"]
            .as_array()
            .context("Missing node catalog")?
            .iter()
            .filter(|node| node["type"] == kind)
            .count())
    };
    let install = json!({"path":file,"sha256":hash});
    // The supplied file can change between inspection and confirmation.
    fs::write(&file, b"changed")?;
    rejected(&mut session, InstallPlugin, install.clone(), "改变")?;
    fs::write(&file, &bytes)?;
    for _ in 0..2 {
        let reply = call(&mut session, InstallPlugin, install.clone())?;
        assert_eq!(reply.value["enabled"], true);
        let ws = reply.workspace.context("No plugin list after installing")?;
        assert_eq!(ws.wasm_plugins.len(), 1);
        assert_eq!(catalog_count(&mut session)?, 1);
        assert_eq!(
            ws.node_definitions
                .iter()
                .filter(|d| d.kind == kind)
                .count(),
            1
        );
    }
    let raw_catalog = session.call(GetNodeCatalog, &json!({}), |_| {})?;
    assert!(
        rows(&raw_catalog["node_definitions"])
            .iter()
            .any(|n| n["type"] == kind)
    );
    let installed = root.join("wasm-plugins").join(format!("{hash}.wasm"));
    assert_eq!(fs::read(&installed)?, bytes);
    // Reload from the persisted registry. No request carries executable bytes.
    drop(session);
    let mut session = Session::new(config);
    call(&mut session, LoadWorkspace, json!({}))?;
    let ws = call(
        &mut session,
        CreateProject,
        json!({"name":"Wasm 插件隔离测试"}),
    )?
    .workspace
    .unwrap();
    let project = ws.current_project.as_ref().context("No project")?;
    let dir = &ws
        .recent_projects
        .iter()
        .find(|p| p.id == project.id)
        .unwrap()
        .path;
    let id = &project.id;
    let mut workflows = project.workflow_definitions.clone();
    let flow = workflows
        .iter_mut()
        .find(|w| w.workflow_id == project.active_workflow_id)
        .context("No active workflow")?;
    let nodes = graph(&ws, flow, &kind)?;
    call(
        &mut session,
        SaveProject,
        json!({"id":id,"workflow_definitions":workflows}),
    )?;
    call(
        &mut session,
        UpdateCorpusDocument,
        json!({"project_id":id,"document":{"title":"Sample","raw_text":"river river river lake lake tree"}}),
    )?;
    let run = |mode: &str| json!({"project_id":id,"run_mode":mode,"execution_mode":"auto"});
    for mode in ["reference", "compatibility"] {
        rejected(
            &mut session,
            RunWorkflow,
            json!({"project_id":id,"execution_mode":mode}),
            "此计算模式已停用",
        )?;
    }
    let saved = call(&mut session, RunWorkflow, run("full"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let latest = saved.latest().context("No run")?;
    assert_eq!(saved.results["term_cloud"][0]["term"], "river");
    assert_eq!(saved.results["term_cloud"][1]["weight"], 33.33);
    let plan = &latest["execution_plan"];
    assert_eq!(latest["status"], "completed");
    assert_eq!(plan["mode"], "rust");
    let request = dir.join(field(plan, "request_path"));
    // A saved request only names the module by digest. Replaying without
    // the caller's explicit opt-in must fail.
    assert!(textflow_compute::analyze(exchange::load(&request)?).is_err());
    let mut query = exchange::load(&request)?;
    let program = Arc::new(wasm::Plugin::compile(&bytes)?);
    let mut resolves = 0;
    query.options.bind_plugins(|requested| {
        assert_eq!(requested, hash);
        resolves += 1;
        Ok(program.clone())
    })?;
    assert_eq!(resolves, 1);
    let replay = textflow_compute::analyze(query)?;
    assert_eq!(replay.input_sha256, plan["input_sha256"]);
    let mut artifacts = Vec::new();
    let expected = [
        json!([{"term":"river","tf":3,"share_percent":50.0},{"term":"lake","tf":2,"share_percent":33.33}]),
        json!([{"term":"river","share_percent":50.0}]),
    ];
    for (i, node) in nodes.iter().enumerate() {
        let op = &plan["operations"][format!("@{node}")];
        let details = &op["details"];
        let key = field(details, "output_table");
        assert!(matches!(key, "wasm_table" | "wasm_table__2"), "{op}");
        assert_eq!(details["input_table"], "frequency_table");
        assert_eq!(details["plugin_id"], "studio.term-share");
        assert_eq!(details["version"], "1.0.0");
        assert_eq!(details["sha256"], hash);
        assert_eq!(details["params"]["min_tf"], i + 2);
        assert_eq!(details["params"]["show_count"], i == 0);
        assert_eq!(plan["analysis_outputs"][key]["node_id"], *node);
        assert_eq!(plan["analysis_outputs"][key]["plugin_sha256"], hash);
        assert_eq!(op["input_count"], 3);
        assert_eq!(op["output_count"], 2 - i);
        let trace = rows(&latest["node_runs"])
            .iter()
            .find(|n| n["node_id"] == *node)
            .context("No node audit")?;
        assert_eq!(trace["output_previews"]["wasm_table"]["rows"], expected[i]);
        assert_eq!(saved.result_counts[key], 2 - i);
        let result = call(&mut session, LoadResult, json!({"project_id":id,"key":key}))?.value;
        assert_eq!(result["rows"], expected[i]);
        assert_eq!(replay.tables.view(key, 10)?.1, rows(&expected[i]));
        let artifact = rows(&latest["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .context("No plugin artifact")?;
        artifacts.push(artifact["artifact_id"].clone());
        let suffix = format!("{key}.csv");
        let relative = rows(&saved.results["report_files"])
            .iter()
            .filter_map(Value::as_str)
            .find(|v| v.ends_with(&suffix))
            .context("Missing plugin CSV")?;
        let mut csv = csv::Reader::from_path(dir.join(relative))?;
        let header = csv.headers()?.clone();
        assert_eq!(header.iter().any(|k| k == "tf"), i == 0);
        let values = csv
            .deserialize::<std::collections::HashMap<String, String>>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(values.len(), 2 - i);
        assert_eq!(values[0]["term"], "river");
        assert_eq!(values[0]["share_percent"].parse::<f64>()?, 50.);
    }
    assert_ne!(artifacts[0], artifacts[1]);
    let again = call(&mut session, RunWorkflow, run("incremental"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(
        again.latest().unwrap()["execution_plan"]["input_sha256"],
        plan["input_sha256"]
    );
    // Parameter edits must invalidate result reuse even though preparation
    // and the installed Wasm module are unchanged.
    let active = workflows
        .iter_mut()
        .find(|w| w.workflow_id == project.active_workflow_id)
        .unwrap();
    active.node_mut(&nodes[1]).unwrap().config["min_tf"] = 1.into();
    call(
        &mut session,
        SaveProject,
        json!({"id":id,"workflow_definitions":workflows}),
    )?;
    let updated = call(&mut session, RunWorkflow, run("incremental"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let rerun = &updated.latest().unwrap()["execution_plan"];
    assert_ne!(rerun["input_sha256"], plan["input_sha256"]);
    assert_eq!(rerun["reused_documents"], 1);
    let changed = field(
        &rerun["operations"][format!("@{}", nodes[1])]["details"],
        "output_table",
    );
    assert_eq!(updated.result_counts[changed], 3);
    // A matrix can override a plugin and an ordinary node in the same
    // variant. Validate the later variants before publishing any history.
    let frequency = updated
        .workflow()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.node_type == "frequency_statistics")
        .unwrap();
    let experiment = json!({"project_id":id,"experiment":{
        "name":"插件最低词频",
        "variant_matrix":[
            {"label":"最低词频 2","node_overrides":{(&nodes[0]):{"min_tf":2}}},
            {"label":"最低词频 3","node_overrides":{
                (&nodes[0]):{"min_tf":3,"show_count":false},(&frequency.node_id):{"top_n":10}
            }}
        ]
    }});
    for (bad, reason) in [
        (json!({"show_count":"false"}), "类型错误"),
        (json!({"extra":1}), "未声明"),
    ] {
        let mut invalid = experiment.clone();
        invalid["experiment"]["variant_matrix"][1]["node_overrides"][&nodes[0]] = bad;
        rejected(&mut session, SaveExperimentSpec, invalid, reason)?;
    }
    let spec = call(&mut session, SaveExperimentSpec, experiment.clone())?.value;
    let matrix = json!({"project_id":id,"experiment_id":spec["experiment"]["experiment_id"],"execution_mode":"auto"});
    let result = call(&mut session, RunExperimentMatrix, matrix.clone())?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(result.workflow(), updated.workflow());
    assert_eq!(result.experiment_specs.len(), 1);
    assert_eq!(result.run_history.len(), updated.run_history.len() + 2);
    let runs = &result.run_history[updated.run_history.len()..];
    for (i, v) in runs.iter().enumerate() {
        assert_eq!(v["variant_index"], i);
        let op = &v["execution_plan"]["operations"][format!("@{}", nodes[0])];
        assert_eq!(op["output_count"], 2 - i);
        assert_eq!(op["details"]["sha256"], hash);
        assert_eq!(
            op["details"]["params"],
            json!({"min_tf":2+i,"show_count":i==0})
        );
    }
    assert_ne!(
        runs[0]["execution_plan"]["input_sha256"],
        runs[1]["execution_plan"]["input_sha256"]
    );
    let toggle = |enabled: bool| json!({"sha256":hash,"enabled":enabled});
    let disabled = call(&mut session, SetPluginEnabled, toggle(false))?
        .workspace
        .unwrap();
    assert_eq!(disabled.wasm_plugins[0]["enabled"], false);
    assert_eq!(catalog_count(&mut session)?, 0);
    assert!(!disabled.node_definitions.iter().any(|d| d.kind == kind));
    rejected(&mut session, RunWorkflow, run("incremental"), "停用")?;
    rejected(&mut session, SaveExperimentSpec, experiment, "停用")?;
    rejected(&mut session, RunExperimentMatrix, matrix.clone(), "停用")?;
    call(&mut session, SetPluginEnabled, toggle(true))?;
    // Alter the disposable registry copy only. Cached runs cannot bypass
    // revalidation, while saved artifacts are still readable without code.
    fs::write(&installed, b"modified")?;
    rejected(&mut session, RunWorkflow, run("incremental"), "修改")?;
    rejected(&mut session, RunExperimentMatrix, matrix, "修改")?;
    let kept = call(&mut session, LoadWorkspace, json!({}))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(kept.run_history.len(), result.run_history.len());
    call(&mut session, SetPluginEnabled, toggle(false))?;
    rejected(&mut session, SetPluginEnabled, toggle(true), "修改")?;
    for (artifact, want) in artifacts.iter().zip(expected) {
        let restored = call(
            &mut session,
            LoadArtifactPayload,
            json!({"project_id":id,"artifact_id":artifact}),
        )?
        .value;
        assert_eq!(restored, want);
    }
    call(&mut session, InstallPlugin, install)?;
    let repaired = call(&mut session, RunWorkflow, run("full"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(repaired.latest().unwrap()["status"], "completed");
    assert_eq!(fs::read(&installed)?, bytes);
    // A disjoint CSV may complete, but the disabled module must neither
    // execute nor publish an old row under the new attempt.
    let mut sibling = repaired.workflow().unwrap().clone();
    let freq = sibling
        .nodes
        .iter()
        .find(|n| n.node_type == "frequency_statistics")
        .unwrap()
        .node_id
        .clone();
    let another = sibling.add(ws.definition("save_csv").unwrap(), Default::default());
    sibling.connect(
        &freq,
        "frequency_table",
        &another,
        "table_in",
        &ws.port_compatibility,
    )?;
    call(&mut session, SaveProject, repaired.workflow_patch(&sibling))?;
    let without = call(&mut session, SetPluginEnabled, toggle(false))?
        .workspace
        .unwrap();
    assert!(
        !without
            .inspect_workflow(&sibling)
            .unwrap()
            .independent
            .is_empty()
    );
    let partial = call(&mut session, RunWorkflow, run("incremental"))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let r = partial.latest().unwrap();
    assert_eq!(r["status"], "partial", "{:?}", r["node_runs"]);
    for node in rows(&r["node_runs"]) {
        if nodes.iter().any(|id| node["node_id"] == *id) {
            assert_eq!(node["status"], "failed");
            assert!(field(node, "error_message").contains("停用"));
        } else if node["node_id"] == another {
            assert_eq!(node["status"], "completed");
        } else if node["node_type"] == "word_cloud" || node["node_type"] == "save_csv" {
            assert_eq!(node["status"], "blocked");
        }
    }
    assert!(!partial.result_counts.contains_key("wasm_table"));
    assert_eq!(rows(&partial.results["report_files"]).len(), 1);
    assert_eq!(partial.workflow().unwrap().nodes.len(), sibling.nodes.len());
    Ok(())
}

// A real import-free ABI v1 module. The host/compiler pair need not share an
// SDK or a toolchain. Only test projects install this fixture.
fn typed_guest(output: &str) -> Result<Vec<u8>> {
    let manifest = json!({"id":"test.typed","name":"结构检查","version":"1",
        "schema":{"input":[{"key":"term","kind":"text","role":"term"}],
        "output":[{"key":"word","kind":"text","role":"term"},
        {"key":"n","kind":"integer","role":"count","unit":"次"}],"deterministic":true}})
    .to_string();
    let position = ((4096u64) << 32) | output.len() as u64;
    Ok(wat::parse_str(format!(
        r#"(module
        (memory (export "memory") 1)
        (data (i32.const 0) {manifest:?})
        (data (i32.const 4096) {output:?})
        (func (export "textflow_manifest_v1") (result i64) i64.const {})
        (func (export "textflow_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "textflow_run") (result i64) i64.const {position}))"#,
        manifest.len()
    ))?)
}

#[test]
fn optional_columns_survive_empty_outputs_and_do_not_grant_authority() -> Result<()> {
    for text_source in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("workspace");
        let path = temp.path().join("schema.wasm");
        let module = typed_guest("[]")?;
        fs::write(&path, &module)?;
        let hash = wasm::digest(&module);
        let kind = format!("wasm_{hash}");
        let config = Config::for_workspace(&root)?;
        let mut s = Session::new(config.clone());
        call(&mut s, LoadWorkspace, json!({}))?;
        call(&mut s, InstallPlugin, json!({"path":path,"sha256":hash}))?;
        let ws = call(
            &mut s,
            CreateProject,
            json!({"name":"结构检查","empty":true}),
        )?
        .workspace
        .unwrap();
        let p = ws.current_project.as_ref().unwrap();
        let mut g = ws.workflow().unwrap().clone();
        let def = |k: &str| ws.definition(k).unwrap();
        let (source, out) = if text_source {
            call(
                &mut s,
                UpdateCorpusDocument,
                json!({"project_id":p.id,"document":{"title":"Test","raw_text":"river lake"}}),
            )?;
            let corpus = g.add(def("corpus_input"), Default::default());
            let tokens = g.add(def("tokenize"), Default::default());
            let filter = g.add(def("filter_terms"), Default::default());
            let frequency = g.add(def("frequency_statistics"), Default::default());
            for (a, port, b, inlet) in [
                (&corpus, "corpus", &tokens, "corpus_in"),
                (&tokens, "token_corpus", &filter, "token_corpus_in"),
                (
                    &filter,
                    "filtered_token_corpus",
                    &frequency,
                    "token_corpus_in",
                ),
            ] {
                g.connect(a, port, b, inlet, &ws.port_compatibility)?;
            }
            (frequency, "frequency_table")
        } else {
            let id = g.add(def("table_input"), Default::default());
            g.node_mut(&id).unwrap().config["table_text"] = json!("term,n\nriver,1");
            (id, "source_rows")
        };
        let guest = g.add(def(&kind), Default::default());
        let sort = g.add(def("sort_rows"), Default::default());
        g.node_mut(&sort).unwrap().config["field"] = json!("n");
        g.connect(&source, out, &guest, "table_in", &ws.port_compatibility)?;
        g.connect(
            &guest,
            "wasm_table",
            &sort,
            "table_in",
            &ws.port_compatibility,
        )?;
        let header = ["word", "n"];
        assert_eq!(
            textflow_core::views::input_columns(&g, &sort, 0, |_| vec![]),
            header
        );
        let preview = ws.inspect_workflow(&g).unwrap();
        assert!(preview.bindings.nodes[&guest].settings["全部输出列"].contains("计数 · 次"));
        if !text_source {
            let mut bad = g.clone();
            bad.node_mut(&source).unwrap().config["table_text"] = json!("words,n\nriver,1");
            let err = ws.inspect_workflow(&bad).unwrap_err();
            assert_eq!(err.node_id.as_deref(), Some(guest.as_str()));
            assert!(err.message.contains("缺少「term」"), "{err:?}");
        }
        // Project metadata is untrusted. A forged display hint cannot change
        // a module's execution schema, the persisted artifact, or the host registry.
        g.node_mut(&guest).unwrap().outputs[0].extra["columns"] = json!([{"key":"other"}]);
        let preview = ws.inspect_workflow(&g).unwrap();
        assert!(
            !preview.bindings.nodes[&sort]
                .notices
                .iter()
                .any(|e| e.contains("缺少"))
        );
        call(&mut s, SaveProject, p.workflow_patch(&g))?;
        let run = json!({"project_id":p.id,"execution_mode":"rust","run_mode":"incremental"});
        call(&mut s, RunWorkflow, run.clone())?;
        drop(s);
        let mut s = Session::new(config);
        call(&mut s, LoadWorkspace, json!({}))?;
        let reopened = call(&mut s, OpenProject, json!({"project_id":p.id}))?
            .workspace
            .unwrap();
        let last = reopened.current_project.as_ref().unwrap().latest().unwrap();
        assert_eq!(last["status"], "completed", "{}", last["node_runs"]);
        let artifact = rows(&last["artifacts"])
            .iter()
            .find(|a| a["node_id"] == guest)
            .unwrap();
        assert_eq!(artifact["columns"], json!(header));
        assert_eq!(
            last["execution_plan"]["operations"][format!("@{guest}")]["details"]["schema"]["output"]
                [1]["role"],
            "count"
        );
        // Reuse an archived, empty plugin output as an independent table root.
        let project = reopened.current_project.as_ref().unwrap();
        let mut history = reopened.workflow().unwrap().clone();
        for n in &g.nodes {
            history.remove(&n.node_id);
        }
        let saved = history.add(def("table_input"), Default::default());
        history.node_mut(&saved).unwrap().config["artifact_id"] = artifact["artifact_id"].clone();
        let next = history.add(def("sort_rows"), Default::default());
        history.node_mut(&next).unwrap().config["field"] = json!("n");
        history.connect(
            &saved,
            "source_rows",
            &next,
            "table_in",
            &ws.port_compatibility,
        )?;
        reopened.inspect_workflow(&history).unwrap();
        call(&mut s, SaveProject, project.workflow_patch(&history))?;
        let output = call(&mut s, RunWorkflow, run.clone())?
            .workspace
            .unwrap()
            .current_project
            .unwrap();
        let result = output.latest().unwrap();
        assert_eq!(result["status"], "completed");
        assert!(
            rows(&result["artifacts"])
                .iter()
                .any(|a| a["node_id"] == next
                    && a["columns"] == json!(header)
                    && a["row_count"] == 0)
        );
        call(&mut s, SaveProject, output.workflow_patch(&g))?;
        let index = root.join("wasm-plugins/index.json");
        let mut meta: Value = serde_json::from_slice(&fs::read(&index)?)?;
        meta[0]["manifest"]["schema"]["output"][1]["unit"] = json!("份");
        fs::write(index, serde_json::to_vec(&meta)?)?;
        if text_source {
            let result = call(&mut s, RunWorkflow, run);
            match result {
                Ok(reply) => {
                    let saved = reply.workspace.unwrap().current_project.unwrap();
                    let last = saved.latest().unwrap();
                    assert_eq!(last["status"], "partial");
                    assert!(last.to_string().contains("插件说明已改变"));
                }
                Err(err) => ensure!(format!("{err:#}").contains("插件说明已改变"), "{err:#}"),
            }
        } else {
            rejected(&mut s, RunWorkflow, run, "插件说明已改变")?;
        }
    }
    Ok(())
}
