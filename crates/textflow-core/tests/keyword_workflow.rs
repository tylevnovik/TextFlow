//! Same input port, independent analysis nodes, one archived Studio run.
#[path = "keyword_workflow/sources.rs"]
mod sources;
use anyhow::{Context, Result};
use serde_json::json;
use std::{fs, path::Path};
use textflow_compute::{analyze, exchange, result_key};
use textflow_core::{
    engine::{Action::*, Config, Session},
    inspect_workflow,
    model::{Workspace, field, rows},
    workflow::Workflow,
};

// Operator, output ordinal, persisted setting, name in the algorithm notes.
const METHODS: [(&str, usize, &str, &str); 5] = [
    ("keyword_extraction", 1, "c_value", "C-Value"),
    ("keyword_extraction", 2, "tfidf", "TF-IDF"),
    ("keyword_extraction", 3, "positionrank", "PositionRank"),
    ("similarity_analysis", 1, "jaccard", "Jaccard"),
    ("similarity_analysis", 2, "dice", "Dice"),
];

fn ports(operator: &str) -> (&'static str, &'static str, &'static str) {
    match operator {
        "keyword_extraction" => ("keyword_method", "keyword_table", "keyword_result"),
        "similarity_analysis" => ("similarity_method", "similarity_table", "similarity_table"),
        _ => unreachable!(),
    }
}

fn graph(ws: &Workspace) -> Result<(Workflow, Vec<String>)> {
    let mut flow = ws.workflow().context("missing active workflow")?.clone();
    flow.nodes.clear();
    flow.edges.clear();
    let add = |flow: &mut Workflow, kind: &str| {
        flow.add(ws.definition(kind).unwrap(), Default::default())
    };
    let input = add(&mut flow, "corpus_input");
    let tokenize = add(&mut flow, "tokenize");
    flow.node_mut(&tokenize).unwrap().config["language_mode"] = "en".into();
    flow.node_mut(&tokenize).unwrap().config["enable_ngrams"] = true.into();
    flow.node_mut(&tokenize).unwrap().config["keep_original_order"] = true.into();
    let filter = add(&mut flow, "filter_terms");
    let html = add(&mut flow, "save_html_report");
    let compat = &ws.port_compatibility;
    flow.connect(&input, "corpus", &tokenize, "corpus_in", compat)?;
    flow.connect(
        &tokenize,
        "token_corpus",
        &filter,
        "token_corpus_in",
        compat,
    )?;
    let mut ids = vec![];
    for (kind, _, method, _) in METHODS {
        let id = add(&mut flow, kind);
        let (setting, output, _) = ports(kind);
        let node = flow.node_mut(&id).unwrap();
        // Use neutral labels so an algorithm name in HTML must come from the run.
        node.label = format!("方案 {}", ids.len() + 1);
        node.config[setting] = method.into();
        flow.connect(
            &filter,
            "filtered_token_corpus",
            &id,
            "token_corpus_in",
            compat,
        )?;
        flow.connect(&id, output, &html, "report_in", compat)?;
        ids.push(id);
    }
    flow.nodes.reverse();
    flow.edges.reverse();
    let inspection = inspect_workflow(&flow).unwrap();
    assert_eq!(inspection.analysis_passes.len(), 3);
    assert_eq!(inspection.outputs[0].1, METHODS.len());
    Ok((flow, ids))
}

#[test]
#[ignore = "requires the sealed native workflow catalog"]
fn repeated_methods_keep_owners_through_replay_and_historical_export() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let config = Config::for_workspace(temp.path().join("workspace"))?;
    let mut studio = Session::new(config.clone());
    studio.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = studio
        .execute(CreateProject, &json!({"name":"关键词方法复核"}), |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let root = &ws.active_summary().unwrap().path;
    let id = &project.id;
    let (mut flow, nodes) = graph(&ws)?;
    studio.execute(SaveProject, &project.workflow_patch(&flow), |_| {})?;
    for text in [
        "solar energy and wind power",
        "solar energy and battery storage",
        "wind power and battery storage",
    ] {
        studio.execute(
            UpdateCorpusDocument,
            &json!({"project_id":id,"document":{"title":text,"raw_text":text}}),
            |_| {},
        )?;
    }
    let run = |studio: &mut Session, mode: &str| -> Result<_> {
        Ok(studio
            .execute(
                RunWorkflow,
                &json!({"project_id":id,"execution_mode":"rust","run_mode":mode}),
                |_| {},
            )?
            .workspace
            .unwrap()
            .current_project
            .unwrap())
    };
    let saved = run(&mut studio, "full")?;
    let history = saved.latest().context("missing saved run")?;
    let plan = &history["execution_plan"];
    assert_eq!(plan["analysis_passes"], 3);
    assert_eq!(plan["shared_inputs"]["tfidf"], 2);
    assert_eq!(plan["keyword_prefixes"]["filtered_documents"]["rows"], 3);
    let request = root.join(field(plan, "request_path"));
    let query = exchange::load(&request)?;
    assert!(query.options.text_routes.is_empty());
    assert_eq!(query.options.analysis_passes.len(), 2);
    let replay = analyze(exchange::load(&request)?)?;
    assert_eq!(replay.input_sha256, plan["input_sha256"]);
    let mut descriptions = vec![];

    for ((kind, ordinal, method, name), node) in METHODS.into_iter().zip(&nodes) {
        let (setting, port, base) = ports(kind);
        let key = result_key(base, ordinal);
        let owner = &plan["analysis_outputs"][&key];
        assert_eq!(owner["node_id"], *node);
        assert_eq!(owner["pass"], ordinal);
        assert_eq!(owner["route"], 1);
        let (options, op) = if ordinal == 1 {
            (&query.options, &plan["operations"][kind])
        } else {
            let pass = &query.options.analysis_passes[ordinal - 2];
            assert!(
                pass.bindings
                    .iter()
                    .any(|b| { b.node_id == *node && b.operator == kind && b.ordinal == ordinal })
            );
            (&pass.options, &plan["operations"][format!("@{node}")])
        };
        let keywords = kind == "keyword_extraction";
        let requested = if keywords {
            json!(options.keyword_method)
        } else {
            json!(options.similarity_method)
        };
        assert_eq!(requested, method);
        assert_eq!(op["details"][setting], method);
        assert_eq!(plan["algorithms"][node]["method"], op["method"]);
        let title = field(op, "method");
        assert!(title.contains(name));
        descriptions.push(if ordinal == 1 {
            title.to_owned()
        } else {
            assert_eq!(op["details"]["output_ordinal"], ordinal);
            format!("{title} · 输出 {ordinal}")
        });

        // Replay each operator alone, detecting interference even if a full
        // replay would reproduce an incorrect assignment to a sibling table.
        let mut single = exchange::load(&request)?;
        single.options = options.clone();
        single.options.analysis_passes.clear();
        single.options.keywords = keywords;
        single.options.similarity = !keywords;
        let expected = analyze(single)?.tables.view(base, usize::MAX)?;
        assert!(expected.0 > 0);
        assert_eq!(expected, replay.tables.view(&key, usize::MAX)?);
        let stored = studio.call(LoadResult, &json!({"project_id":id,"key":key}), |_| {})?;
        assert_eq!(rows(&stored["rows"]), expected.1, "{key}");
        assert_eq!(op["output_count"], expected.0);
        let trace = rows(&history["node_runs"])
            .iter()
            .find(|r| r["node_id"] == *node)
            .unwrap();
        let preview = &trace["output_previews"][port];
        assert_eq!(preview["row_count"], expected.0);
        assert_eq!(rows(&preview["rows"]), &expected.1[..expected.0.min(5)]);
    }

    // Change the second output of each family, preserving the token stream.
    flow.node_mut(&nodes[1]).unwrap().config["keyword_method"] = "rake".into();
    flow.node_mut(&nodes[4]).unwrap().config["similarity_method"] = "cosine".into();
    studio.execute(SaveProject, &project.workflow_patch(&flow), |_| {})?;
    let current = run(&mut studio, "incremental")?;
    assert_eq!(
        current.latest().unwrap()["execution_plan"]["reused_documents"],
        3
    );
    for key in ["keyword_result__2", "similarity_table__2"] {
        assert_ne!(saved.results[key], current.results[key]);
    }
    for key in ["keyword_result", "keyword_result__3", "similarity_table"] {
        assert_eq!(saved.results[key], current.results[key]);
    }
    drop(studio);
    let mut reopened = Session::new(config);
    reopened.execute(LoadWorkspace, &json!({}), |_| {})?;
    reopened.execute(OpenProject, &json!({"project_id":id}), |_| {})?;
    // The second projection used TF-IDF in the saved run, then RAKE in the
    // incremental run. Both share the exact same retained token table.
    for (run, key, expected) in [
        (history, "keyword_result", 2),
        (history, "keyword_result__2", 4),
        (history, "keyword_result__3", 2),
        (current.latest().unwrap(), "keyword_result__2", 2),
    ] {
        let view = reopened
            .execute(
                Concordance,
                &json!({
                    "project_id":id, "run_id":run["run_id"], "result_key":key,
                    "target":{"term":"solar energy"}
                }),
                |_| {},
            )?
            .concordance
            .context("missing keyword concordance")?;
        assert_eq!(view.occurrences, expected, "{key}");
        assert_eq!(view.documents.len(), 2);
        assert!(view.documents.iter().all(|doc| {
            doc.tokens.iter().any(|token| token == "solar_energy") == (expected == 4)
        }));
    }
    for ((kind, ordinal, _, _), node) in METHODS.into_iter().zip(&nodes) {
        let key = result_key(ports(kind).2, ordinal);
        let artifact = rows(&history["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .unwrap();
        assert_eq!(artifact["node_id"], *node);
        let old = reopened.call(
            LoadArtifactPayload,
            &json!({"project_id":id,"artifact_id":artifact["artifact_id"]}),
            |_| {},
        )?;
        assert_eq!(rows(&old), replay.tables.view(&key, usize::MAX)?.1);
    }
    let export = reopened.call(
        ExportProject,
        &json!({"project_id":id,"from_snapshot":true,"run_id":history["run_id"],"formats":["html"]}),
        |_| {},
    )?;
    let page = fs::read_to_string(Path::new(field(&export, "export_dir")).join("report.html"))?;
    assert!(page.contains(field(history, "run_id")));
    let original = saved.results["report_files"][0]
        .as_str()
        .context("missing HTML output")?;
    let live = fs::read_to_string(root.join(original))?;
    for description in descriptions {
        assert!(
            live.contains(&description),
            "missing {description} in original HTML"
        );
        assert!(
            page.contains(&description),
            "missing {description} in historical HTML"
        );
    }
    assert!(!page.contains("RAKE") && !page.contains("余弦"));
    Ok(())
}
