//! End-to-end integration against the sealed catalog and real default dictionaries.
//! Each test uses private workspace directories.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs, path::Path};
use textflow_core::engine::{Action, Action::*, Config, Reply, Session};

#[path = "standalone/empty.rs"]
mod empty;
#[path = "standalone/quick.rs"]
mod quick;

fn execute(session: &mut Session, action: Action, p: Value) -> Result<Reply> {
    session
        .execute(action, &p, |_| {})
        .with_context(|| format!("Executing {action:?}"))
}

#[test]
#[ignore = "Uses the bundled teaching project and records a local run"]
fn legacy_profile_needs_per_run_confirmation_and_preserves_history() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(temp.path())?);
    let data = session.call(LoadWorkspace, &json!({}), |_| {})?;
    let ws = execute(&mut session, LoadWorkspace, json!({}))?
        .workspace
        .unwrap();
    let project = ws.current_project.context("missing teaching project")?;
    let id = &project.id;
    assert_eq!(data["current_project"]["id"], *id);
    assert_eq!(data["corpus"].as_array().unwrap(), ws.corpus.as_slice());
    assert_eq!(
        data["node_definitions"].as_array().unwrap().len(),
        ws.node_definitions.len()
    );
    let root = &ws
        .recent_projects
        .iter()
        .find(|p| p.id == *id)
        .unwrap()
        .path;
    let mut flows = project.workflow_definitions.clone();
    let old = flows
        .iter_mut()
        .find(|g| g.workflow_id == project.active_workflow_id)
        .unwrap();
    old.meta.get_mut("meta").unwrap()["execution_profile"] = json!("reference");
    old.meta.get_mut("meta").unwrap()["custom"] = json!({"audit":1});
    execute(
        &mut session,
        SaveProject,
        json!({"id":id,"workflow_definitions":flows}),
    )?;
    let manifest = root.join("project.json");
    let original = fs::read(&manifest)?;
    let automatic = json!({"project_id":id,"execution_mode":"auto"});
    let rejected = session.call(RunWorkflow, &automatic, |_| {}).unwrap_err();
    assert!(format!("{rejected:#}").contains("旧流程"));
    assert_eq!(fs::read(&manifest)?, original);

    let reply = execute(
        &mut session,
        RunWorkflow,
        json!({"project_id":id,"execution_mode":"rust"}),
    )?;
    let result = reply.workspace.unwrap().current_project.unwrap();
    assert_eq!(result.workflow_definitions, flows);
    assert!(result.run_history.starts_with(&project.run_history));
    let run = result.latest().context("missing run")?;
    let params = root
        .join("runs")
        .join(run["run_id"].as_str().unwrap())
        .join("params_snapshot.json");
    let audit: Value = serde_json::from_slice(&fs::read(params)?)?;
    assert_eq!(audit["runtime_profile"]["execution_mode"], "rust");
    assert_eq!(audit["runtime_profile"]["confirmed_legacy_workflow"], true);
    assert_eq!(
        audit["workflow_definition"]["meta"]["execution_profile"],
        "reference"
    );
    assert_eq!(audit["workflow_definition"]["meta"]["custom"]["audit"], 1);
    assert!(session.call(RunWorkflow, &automatic, |_| {}).is_err());
    Ok(())
}

fn cancel_package(
    session: &mut Session,
    action: Action,
    payload: Value,
    root: &Path,
    project: &Path,
) -> Result<()> {
    fn listing(dir: &Path) -> std::io::Result<std::collections::BTreeSet<std::ffi::OsString>> {
        fs::read_dir(dir)?
            .map(|e| e.map(|f| f.file_name()))
            .collect()
    }
    let projects = root.join("workspace/projects");
    let before = listing(&projects)?;
    let files = listing(root)?;
    let manifest = fs::read(project.join("project.json"))?;
    let package = || payload["path"].as_str().map(fs::read).transpose();
    let old = package()?;
    for at in [0.35, 0.97] {
        assert!(action.stoppable());
        let watch = textflow_core::engine::RunControl::watched();
        let mut previous = 0.;
        let result = session.execute_watched(action, &payload, watch.clone(), |progress| {
            assert!(progress.progress >= previous);
            previous = progress.progress;
            if previous >= at && watch.is_running() {
                assert!(watch.request_stop());
            }
        })?;
        assert!(previous >= at);
        assert_eq!(result.value["stopped"], true);
        assert_eq!(old, package()?);
        assert_eq!(before, listing(&projects)?);
        assert_eq!(files, listing(root)?);
        assert_eq!(manifest, fs::read(project.join("project.json"))?);
    }
    Ok(())
}

#[test]
#[ignore = "Runs the bundled native project lifecycle"]
fn native_project_lifecycle() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ws = temp.path().join("workspace");
    let cfg = Config::for_workspace(&ws)?;
    let mut session = Session::new(cfg);
    let reply = execute(&mut session, LoadWorkspace, json!({}))?;
    let home = reply.workspace.unwrap();
    assert_eq!(home.recent_projects.len(), 3);
    let prev = &home.current_project.unwrap().id;
    let mut call = |a, p| execute(&mut session, a, p);
    let reply = call(
        CreateProject,
        json!({"name":"原生 测试","description":"local"}),
    )?;
    let snapshot = reply.workspace.unwrap();
    let dir = &snapshot.recent_projects[0].path;
    let project = snapshot.current_project.unwrap();
    let id = project.id;
    let template = project.import_template;
    assert!(snapshot.corpus.is_empty());
    assert_eq!(
        project.workflow_definitions[0].meta["meta"]["execution_profile"],
        "rust-v1"
    );
    assert!(project.dictionary_set.collections.len() >= 8);
    let source = temp.path().join("城市.csv");
    fs::write(&source, include_str!("../../../fixtures/native-smoke.csv"))?;
    let bad = temp.path().join("bad.csv");
    fs::write(&bad, "a,b\n1\n")?;
    let data = json!({"project_id":id,"file_paths":[source],"import_template":template});
    let mut batch = data.clone();
    batch["file_paths"] = json!([source, bad]);
    assert!(call(ImportProjectFiles, batch).is_err());
    assert_eq!(fs::read_dir(dir.join("corpus/imported"))?.count(), 0);
    assert!(
        call(LoadWorkspace, json!({}))?
            .workspace
            .unwrap()
            .corpus
            .is_empty()
    );
    let preview = call(InspectSources, data.clone())?.value;
    assert_eq!(preview["samples"][0]["count"], 18);
    assert_eq!(
        preview["samples"][0]["examples"][0]["text_sources"],
        json!(["title", "text"])
    );
    let imported = call(ImportProjectFiles, data.clone())?;
    assert_eq!(imported.value["imported_documents"], 18);
    let docs = imported.workspace.unwrap().corpus;
    assert_eq!(docs.len(), 18);
    assert_eq!(docs[0]["doc_id"], "A01");
    assert_eq!(
        preview["samples"][0]["examples"][0]["mapped"]["raw_text"],
        docs[0]["raw_text"]
    );
    let duplicate = call(ImportProjectFiles, data)?;
    assert_eq!(duplicate.value["skipped_rows"], 18);
    assert_eq!(
        duplicate.value["validation_issues"][0]["reason"],
        "duplicate_raw_text"
    );
    assert_eq!(fs::read_dir(dir.join("corpus/imported"))?.count(), 1);
    let response = call(
        UpdateCorpusDocument,
        json!({"project_id":id,"document":{"title":"test","raw_text":"临时文档"}}),
    )?;
    assert_eq!(response.workspace.unwrap().corpus.len(), 19);
    let doc = &response.value["doc_id"];
    let update = call(
        UpdateCorpusDocument,
        json!({"project_id":id,"document":{"doc_id":doc,"year":2005}}),
    )?;
    let next = update.workspace.unwrap();
    assert_eq!(next.corpus[18]["title"], "test");
    assert_eq!(next.corpus[18]["year"], 2005);
    call(DeleteCorpusDocument, json!({"project_id":id,"doc_id":doc}))?;
    call(
        SaveProject,
        json!({"id":id,"name":"renamed","description":"updated"}),
    )?;
    call(OpenProject, json!({"project_id":prev}))?;
    let reopened = call(OpenProject, json!({"project_id":id}))?
        .workspace
        .unwrap();
    assert_eq!(reopened.corpus.len(), 18);
    assert_eq!(reopened.current_project.unwrap().name, "renamed");

    let table = "stopwords-project-custom";
    let mut patch = json!({"project_id":id,"kind":"stopwords","table_id":table,"operation":"append",
        "entries":[{"source":"本文","notes":"行文用语"},{"source":" "} ]});
    assert!(call(EditTable, patch.clone()).is_err());
    let select = json!({"project_id":id,"kind":"stopwords","table_id":table});
    assert_eq!(call(LoadTable, select.clone())?.value["entries"], json!([]));
    patch["entries"].as_array_mut().unwrap().pop();
    call(EditTable, patch.clone())?;
    let loaded = call(LoadTable, select.clone())?.value;
    assert_eq!(loaded["entries"][0]["source"], "本文");
    patch["table_id"] = json!("builtin-stopwords-zh");
    assert!(call(EditTable, patch).is_err());
    let mut export = select;
    export["path"] = json!(temp.path().join("自定义词表.json"));
    call(ExportDictionarySheet, export.clone())?;
    assert!(call(ExportDictionarySheet, export.clone()).is_err());
    let key = call(ImportDictionarySheet, export)?.value["table_id"].clone();
    assert_ne!(key, table);
    call(
        EditTable,
        json!({"project_id":id,"kind":"stopwords","table_id":key,"operation":"enable","enabled":false}),
    )?;
    let copy = call(
        LoadTable,
        json!({"project_id":id,"kind":"stopwords","table_id":key}),
    )?
    .value;
    assert_eq!(copy["enabled"], false);
    assert_eq!(copy["entries"][0]["notes"], "行文用语");
    assert_ne!(copy["entries"][0]["id"], loaded["entries"][0]["id"]);

    let mut view = call(
        CreateCorpusView,
        json!({"project_id":id,"view":{"name":"固定范围","doc_ids":["A01","A02"]}}),
    )?
    .value;
    view["name"] = json!("名称调整");
    let reply = call(UpdateCorpusView, json!({"project_id":id,"view":view}))?;
    assert_eq!(
        reply
            .workspace
            .unwrap()
            .current_project
            .unwrap()
            .corpus_views[0]["name"],
        "名称调整"
    );
    let spec = call(SaveIngestionSpec, json!({"project_id":id,"spec":template}))?.value;
    assert!(spec["spec_hash"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(
        call(ListIngestionSpecs, json!({"project_id":id}))?.value[0],
        spec
    );
    let map = call(
        SaveImportTemplate,
        json!({"template":template,"name":"城市文献","template_id":"local-map"}),
    )?
    .value;
    assert_eq!(
        call(LoadImportTemplate, json!({"template_id":map["id"]}))?.value,
        map
    );
    assert_eq!(call(ListImportTemplates, json!({}))?.value[0], map);
    assert!(call(LoadImportTemplate, json!({"template_id":"../unsafe"})).is_err());
    let saved = call(
        SaveProjectTemplate,
        json!({"project_id":id,"name":"研究步骤"}),
    )?
    .value;
    assert_eq!(
        call(ListProjectTemplates, json!({}))?.value[0]["id"],
        saved["id"]
    );
    let created = call(
        CreateProjectFromTemplate,
        json!({"template_id":saved["id"],"name":"原生 测试"}),
    )?
    .workspace
    .unwrap();
    let other = created.current_project.unwrap();
    let next = &other.id;
    assert_ne!(*next, id);
    assert_eq!(other.import_template, template);
    assert!(created.corpus.is_empty() && other.run_history.is_empty());
    assert_eq!(
        other.workflow_definitions[0].meta["meta"]["execution_profile"],
        "rust-v1"
    );
    assert_eq!(
        call(
            LoadTable,
            json!({"project_id":next,"kind":"stopwords","table_id":table})
        )?
        .value["entries"],
        loaded["entries"]
    );
    assert_eq!(
        call(
            LoadTable,
            json!({"project_id":next,"kind":"stopwords","table_id":key})
        )?
        .value["enabled"],
        false
    );

    let topic = temp.path().join("例子.txt");
    let json_source = temp.path().join("标注.json");
    let excel = temp.path().join("年度资料.xlsx");
    fs::write(&topic, "中文标题与正文")?;
    fs::write(
        &json_source,
        r#"[{"id":"Q1","title":"方法","text":"来源字段","extra":{"number":1},"year":"2021-12-01"},{"id":"Q1","title":"重号","text":"不同内容"}]"#,
    )?;
    let cells = [
        json!({"id":"001","title":"样本","text":"年度调查文本","year":2023,"institution":"实验室"}),
    ];
    let sheet = textflow_files::Sheet::json("data", "数据", &cells)?;
    textflow_files::write_workbook(&[sheet], &excel)?;
    let files = json!({"project_id":next,"file_paths":[topic,json_source,excel],"import_template":template});
    let sample = call(InspectSources, files.clone())?.value;
    let all = call(ImportProjectFiles, files)?.value;
    assert_eq!(all["imported_documents"], 3);
    assert_eq!(all["validation_issues"][0]["reason"], "duplicate_doc_id");
    let again = call(LoadWorkspace, json!({}))?.workspace.unwrap();
    for i in 0..3 {
        assert_eq!(
            again.corpus[i]["raw_text"],
            sample["samples"][i]["examples"][0]["mapped"]["raw_text"]
        );
    }
    assert_eq!(again.corpus[1]["year"], 2021);
    assert_eq!(again.corpus[1]["extra_metadata"]["extra"]["number"], 1);
    assert_eq!(again.corpus[2]["doc_id"], "001");
    assert_eq!(again.corpus[2]["institution"], "实验室");
    call(DeleteProject, json!({"project_id":next}))?;

    let duplicate_request = json!({"project_id":id,"name":"项目副本"});
    cancel_package(
        &mut session,
        DuplicateProject,
        duplicate_request.clone(),
        temp.path(),
        dir,
    )?;
    let duplicate = execute(&mut session, DuplicateProject, duplicate_request)?
        .workspace
        .unwrap();
    let dupe = duplicate.current_project.unwrap();
    assert_ne!(dupe.id, id);
    assert_eq!(dupe.run_history.len(), 0);
    assert_eq!(duplicate.corpus, docs);
    execute(&mut session, DeleteProject, json!({"project_id":dupe.id}))?;
    fs::create_dir_all(dir.join("cache/test"))?;
    fs::write(dir.join("cache/test/scratch.txt"), "discard")?;
    let path = temp.path().join("研究备份.tfproj");
    let backup = json!({"project_id":id,"path":path,"replace_existing":true});
    fs::write(&path, "保留已有的项目包")?;
    cancel_package(
        &mut session,
        ExportProjectBackup,
        backup.clone(),
        temp.path(),
        dir,
    )?;
    let watch = textflow_core::engine::RunControl::watched();
    let mut finished = false;
    session.execute_watched(ExportProjectBackup, &backup, watch.clone(), |event| {
        if event.progress >= 0.99 {
            assert!(!watch.request_stop());
            finished = true;
        }
    })?;
    assert!(finished);
    let saved = fs::read(&path)?;
    assert!(
        execute(
            &mut session,
            ExportProjectBackup,
            json!({"project_id":id,"path":path})
        )
        .is_err()
    );
    assert_eq!(saved, fs::read(&path)?);
    cancel_package(
        &mut session,
        ImportProjectPackage,
        json!({"path":path}),
        temp.path(),
        dir,
    )?;
    let mut call = |a, p| execute(&mut session, a, p);
    let restored = call(ImportProjectPackage, json!({"path":path}))?
        .workspace
        .unwrap();
    assert_ne!(restored.recent_projects[0].id, id);
    assert_eq!(restored.corpus, docs);
    assert_eq!(
        restored.current_project.as_ref().unwrap().corpus_views[0]["name"],
        "名称调整"
    );
    assert!(
        !restored.recent_projects[0]
            .path
            .join("cache/test/scratch.txt")
            .exists()
    );
    assert!(
        restored.recent_projects[0]
            .path
            .join("corpus/imported/城市.csv")
            .is_file()
    );
    call(
        DeleteProject,
        json!({"project_id":restored.recent_projects[0].id}),
    )?;
    assert_eq!(
        call(LoadWorkspace, json!({}))?
            .workspace
            .unwrap()
            .current_project
            .unwrap()
            .id,
        id
    );

    let run = call(
        RunWorkflow,
        json!({"project_id":id,"run_mode":"full","execution_mode":"auto"}),
    )?;
    let first = run.workspace.unwrap().current_project.unwrap();
    let latest = first.latest().unwrap();
    assert_eq!(latest["status"], "completed");
    assert_eq!(latest["node_runs"].as_array().unwrap().len(), 21);
    assert_eq!(latest["execution_plan"]["mode"], "rust");
    assert_eq!(latest["execution_plan"]["io"]["rules_reused"], false);
    assert_eq!(latest["execution_plan"]["frequency_top_n"], 200);
    assert_eq!(
        latest["execution_plan"]["groups"][0]["node_ids"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(latest["processed_document_count"], 18);
    assert!(first.result_counts["frequency_table"] > 50);
    assert!(first.result_counts["clustering_result"] == 18);
    assert!(!first.artifact_records.is_empty());
    let request = dir.join(latest["execution_plan"]["request_path"].as_str().unwrap());
    let query = textflow_compute::exchange::load(&request)?;
    let repeated = textflow_compute::analyze(query)?;
    assert_eq!(
        repeated.input_sha256,
        latest["execution_plan"]["input_sha256"]
    );
    for (k, &n) in &first.result_counts {
        if k == "report_files" || n == 0 {
            continue;
        }
        let full = call(LoadResult, json!({"project_id":id,"key":k}))?.value;
        let (count, expected) = repeated.tables.view(k, usize::MAX)?;
        assert_eq!(n, count, "{k}");
        for (i, (actual, wanted)) in full["rows"]
            .as_array()
            .unwrap()
            .iter()
            .zip(expected.iter())
            .enumerate()
        {
            assert_eq!(actual, wanted, "{k} row {i}");
        }
        let artifact = latest["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["result_key"] == k.as_str())
            .unwrap();
        let restored = call(
            LoadArtifactPayload,
            json!({"project_id":id,"artifact_id":artifact["artifact_id"]}),
        )?
        .value;
        assert_eq!(restored, full["rows"]);
    }
    let exported = call(
        ExportProject,
        json!({"project_id":id,"formats":["csv","png","xlsx","html"]}),
    )?
    .value;
    assert_eq!(exported["missing_formats"], json!([]));
    let original = fs::read_to_string(
        Path::new(exported["export_dir"].as_str().unwrap()).join("report.html"),
    )?;
    let recorded = &latest["execution_plan"]["report_notes"];
    assert_eq!(latest["execution_plan"]["project_name"], first.name);
    assert!(recorded.as_array().is_some_and(|items| !items.is_empty()));
    assert!(
        latest["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "export")
            .all(|a| a["output_keys"].is_array() && a["output_format"].is_string())
    );
    assert!(
        exported["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| Path::new(f["path"].as_str().unwrap()).is_file())
    );
    let audit = call(
        LoadTable,
        json!({"project_id":id,"kind":"stopwords","table_id":table,"with_audit":true}),
    )?
    .value;
    assert_eq!(audit["entries"][0]["source"], "本文");
    println!(
        "native run {} documents, {} tokens, {} tables, {} artifacts, {} ms",
        first.run_history[0]["processed_document_count"],
        repeated.token_count,
        first.result_counts.len(),
        first.artifact_records.len(),
        latest["execution_plan"]["elapsed_ms"]
    );

    for (kind, patch) in [
        (
            "document_patch",
            json!({"doc_id":"A01","document_patch":{"author":"署名更正","extra_metadata":{"reviewed":true}}}),
        ),
        (
            "institution_merge",
            json!({"source_values":["海岚大学"],"canonical_institution":"海岚大学(总校)"}),
        ),
        (
            "cluster_rename",
            json!({"cluster_id":"1","result_key":"clustering_result","label":"文档研究组"}),
        ),
        (
            "dictionary_patch",
            json!({"dictionary_kind":"custom_lexicon","source_term":"城市交通"}),
        ),
        (
            "keyword_merge",
            json!({"source_term":"客流","target_term":"乘客流量"}),
        ),
    ] {
        let proposal = call(
            CreateReviewTask,
            json!({"project_id":id,"task":{"review_type":kind,"payload":patch}}),
        )?
        .value;
        let payload = json!({"project_id":id,"review_id":proposal["task"]["review_id"],"resolution":{"decision":"resolve"}});
        let decision = call(ApplyReviewResolution, payload.clone())?;
        assert_eq!(decision.value["task"]["status"], "resolved");
        assert!(
            !decision.value["task"]["resolution"]["applied_changes"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(call(ResolveReviewTask, payload).is_err());
    }
    let tasks = call(
        ListReviewTasks,
        json!({"project_id":id,"status":"resolved"}),
    )?
    .value;
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 5);
    let snapshot = call(LoadWorkspace, json!({}))?.workspace.unwrap();
    assert_eq!(snapshot.corpus[0]["author"], "署名更正");
    assert_eq!(snapshot.corpus[0]["extra_metadata"]["reviewed"], true);
    assert_eq!(snapshot.corpus[0]["institution"], "海岚大学(总校)");
    let reviewed = snapshot.current_project.unwrap();
    assert_eq!(
        reviewed.results["cluster_label_map"]["clustering_result"]["1"],
        "文档研究组"
    );
    let before = &reviewed.workflow_definitions[0];
    let mut spec = json!({"project_id":id,"experiment":{"name":"最小词长","variant_matrix":[
      {"label":"基准","node_overrides":{}},
      {"label":"长度 3","node_overrides":{"node-filter-terms":{"min_token_length":3}}}]}});
    let mut invalid = spec.clone();
    invalid["experiment"]["variant_matrix"][1]["node_overrides"]["node-filter-terms"]["min_token_length"] =
        "3".into();
    assert!(call(SaveExperimentSpec, invalid).is_err());
    let saved = call(SaveExperimentSpec, spec.take())?.value;
    let experiment = &saved["experiment"]["experiment_id"];
    let list = call(ListExperimentSpecs, json!({"project_id":id}))?.value;
    assert_eq!(list["experiments"][0]["experiment_id"], *experiment);
    let history = call(
        RunExperimentMatrix,
        json!({"project_id":id,"experiment_id":experiment,"execution_mode":"auto"}),
    )?
    .workspace
    .unwrap()
    .current_project
    .unwrap();
    assert_eq!(history.run_history.len(), 3);
    assert_eq!(&history.workflow_definitions[0], before);
    let a = &history.run_history[1];
    let b = &history.run_history[2];
    assert_ne!(a["workflow_hash"], b["workflow_hash"]);
    assert_eq!(b["run_mode"], "incremental");
    assert_eq!(b["execution_plan"]["reused_documents"], 18);
    assert_eq!(b["execution_plan"]["io"]["rules_reused"], true);
    assert_eq!(b["execution_plan"]["cache_hits"], 4);
    assert_eq!(b["incremental_scope"]["previous_run_id"], a["run_id"]);
    assert_eq!(b["incremental_scope"]["changed_doc_ids"], json!([]));
    assert_eq!(
        b["variant_overrides"]["node_overrides"]["node-filter-terms"]["min_token_length"],
        3
    );
    let diff = call(
        CompareRuns,
        json!({"project_id":id,"left_run_id":a["run_id"],"right_run_id":b["run_id"]}),
    )?
    .value;
    assert_eq!(diff["top_term_diff"]["available"], true);
    assert_eq!(diff["frequency_comparison"]["right"]["source"], "完整归档");
    assert!(
        diff["workflow_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["node_id"] == "node-filter-terms"
                && change["key"] == "min_token_length"
                && change["right"] == 3)
    );
    assert_eq!(diff["keyword_comparison"]["left"]["source"], "完整归档");
    assert_eq!(a["comparison_snapshot"]["keyword_scope"], "project");
    for (side, record) in [("left", a), ("right", b)] {
        let archive = record["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["result_key"] == "keyword_result")
            .context("missing keywords")?;
        let saved = call(
            LoadArtifactPayload,
            json!({"project_id":id,"artifact_id":archive["artifact_id"]}),
        )?
        .value;
        let mut project = saved
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["scope"] == "project")
            .collect::<Vec<_>>();
        project.sort_by_key(|v| v["rank"].as_u64());
        assert_eq!(diff["keyword_comparison"][side]["total"], project.len());
        let top = project
            .iter()
            .take(25)
            .map(|v| &v["keyword"])
            .collect::<Vec<_>>();
        assert_eq!(record["comparison_snapshot"]["keyword_result"], json!(top));
    }
    assert!(
        !diff["top_term_diff"]["removed"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let old = call(
        ListRunArtifacts,
        json!({"project_id":id,"run_id":latest["run_id"]}),
    )?
    .value;
    assert_eq!(old.as_array().unwrap().len(), first.artifact_records.len());
    assert!(
        old.as_array()
            .unwrap()
            .iter()
            .all(|v| v["run_id"] == latest["run_id"])
    );

    call(
        UpdateCorpusDocument,
        json!({"project_id":id,"document":{"doc_id":"A01","raw_text":"变更一篇正文。新的城市交通研究。","year":2024}}),
    )?;
    let rerun = call(
        RunWorkflow,
        json!({"project_id":id,"run_mode":"incremental"}),
    )?
    .workspace
    .unwrap()
    .current_project
    .unwrap();
    let changed = rerun.latest().unwrap();
    let term = &first.results["filtered_documents"]
        .as_array()
        .context("missing token preview")?
        .iter()
        .find(|row| row["doc_id"] == "A01")
        .context("missing A01")?["filtered_tokens"][0];
    let found = call(
        Concordance,
        json!({"project_id":id,"run_id":latest["run_id"],
        "target":{"term":term,"document":"A01"}}),
    )?
    .concordance
    .unwrap();
    assert_eq!(found.documents.len(), 1);
    assert_eq!(found.documents[0].id, "A01");
    assert!(found.documents[0].original.contains("换乘网络"));
    assert_eq!(found.documents[0].year, Some(2016));
    assert!(!found.documents[0].original.contains("变更一篇"));
    let params = json!({"project_id":id,"handle":found.handle});
    let exported = call(ExportConcordance, params.clone())?.value;
    let csv_path = exported["files"][0]["path"].as_str().context("KWIC CSV")?;
    let rows = csv::Reader::from_path(csv_path)?
        .records()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), found.occurrences);
    assert_eq!(&rows[0][0], latest["run_id"].as_str().unwrap());
    assert_eq!(&rows[0][1], "A01");
    assert_eq!(&rows[0][9], term.as_str().unwrap());
    drop(found);
    assert!(call(ExportConcordance, params).is_err());
    assert_eq!(changed["processed_document_count"], 18);
    assert_eq!(changed["execution_plan"]["reused_documents"], 17);
    assert_eq!(changed["execution_plan"]["io"]["rules_reused"], true);
    assert_eq!(changed["execution_plan"]["io"]["request_reused"], false);
    assert_eq!(changed["execution_plan"]["io"]["program_reused"], true);
    assert_eq!(
        changed["incremental_scope"]["changed_doc_ids"],
        json!(["A01"])
    );
    let recomputed = textflow_compute::analyze(textflow_compute::exchange::load(
        &dir.join(changed["execution_plan"]["request_path"].as_str().unwrap()),
    )?)?;
    for (key, &n) in &rerun.result_counts {
        if key == "report_files" || n == 0 {
            continue;
        }
        let actual = call(LoadResult, json!({"project_id":id,"key":key}))?.value;
        let (_, expected) = recomputed.tables.view(key, usize::MAX)?;
        anyhow::ensure!(
            actual["rows"].as_array() == Some(&expected),
            "{key} incremental mismatch"
        );
    }
    let mut workflows = rerun.workflow_definitions.clone();
    let active = workflows
        .iter_mut()
        .find(|wf| wf.workflow_id == rerun.active_workflow_id)
        .unwrap();
    let mut copy = active
        .nodes
        .iter()
        .find(|v| v.node_type == "save_csv")
        .unwrap()
        .clone();
    let from = copy.node_id.clone();
    copy.node_id = "second-output".into();
    active.nodes.push(copy);
    let mut extra = active
        .edges
        .iter()
        .find(|e| e.to_node == from && e.from_port == "frequency_table")
        .unwrap()
        .clone();
    extra.edge_id = "second-output-edge".into();
    extra.to_node = "second-output".into();
    active.edges.push(extra);
    let info = textflow_core::inspect_workflow(active).unwrap();
    assert_eq!(info.outputs.len(), 5);
    assert_eq!(info.fused[0].len(), 4);
    call(
        SaveProject,
        json!({"id":id,"workflow_definitions":workflows}),
    )?;
    let again = call(
        RunWorkflow,
        json!({"project_id":id,"run_mode":"incremental",
            "require_dictionary_from_run":rerun.latest().unwrap()["run_id"]}),
    )?
    .workspace
    .unwrap()
    .current_project
    .unwrap();
    let trace = &again.latest().unwrap()["execution_plan"];
    assert_eq!(trace["reused_documents"], 18);
    assert!(trace["io"]["reused_files"].as_u64().unwrap() > 4);
    let saved = call(ExportProject, json!({"project_id":id,"formats":["csv"]}))?.value;
    let twins = saved["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["path"].as_str())
        .filter(|s| s.ends_with("frequency_table.csv"))
        .collect::<Vec<_>>();
    assert_eq!(twins.len(), 2);
    assert_ne!(twins[0], twins[1]);
    assert_eq!(fs::read(twins[0])?, fs::read(twins[1])?);
    call(
        EditTable,
        json!({"project_id":id,"kind":"stopwords","table_id":table,"operation":"append","entries":[{"source":"数据"}]}),
    )?;
    let guarded = json!({"project_id":id,"run_mode":"incremental",
        "require_dictionary_from_run":again.latest().unwrap()["run_id"]});
    for _ in 0..2 {
        let rejected = call(RunWorkflow, guarded.clone())
            .err()
            .context("changed dictionary accepted")?;
        assert!(
            rejected
                .chain()
                .any(|cause| cause.to_string().contains("词表和第一次运行时不同")),
            "{rejected:#}"
        );
    }
    let untouched = call(LoadWorkspace, json!({}))?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(untouched.run_history.len(), again.run_history.len());
    assert_eq!(
        untouched.latest().unwrap()["run_id"],
        again.latest().unwrap()["run_id"]
    );
    let changed = call(
        RunWorkflow,
        json!({"project_id":id,"run_mode":"incremental"}),
    )?
    .workspace
    .unwrap()
    .current_project
    .unwrap();
    assert_eq!(
        changed.latest().unwrap()["execution_plan"]["reused_documents"],
        0
    );
    assert_eq!(
        changed.latest().unwrap()["incremental_scope"]["dictionary_changed"],
        true
    );
    assert_eq!(
        changed.latest().unwrap()["execution_plan"]["io"]["rules_reused"],
        false
    );
    assert_eq!(
        changed.latest().unwrap()["execution_plan"]["io"]["program_reused"],
        false
    );
    let after = call(ExportProject, json!({"project_id":id,"formats":["csv"]}))?.value;
    let now = after["files"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|r| {
            r["path"]
                .as_str()
                .filter(|s| s.ends_with("frequency_table.csv"))
        })
        .unwrap();
    assert_ne!(fs::read(now)?, fs::read(twins[0])?);
    let saved_first=call(ExportProject,json!({"project_id":id,"from_snapshot":true,"run_id":latest["run_id"],"formats":["html","xlsx","csv","png"]}))?.value;
    assert_eq!(saved_first["run_id"], latest["run_id"]);
    assert_eq!(saved_first["missing_formats"], json!([]));
    let old = std::path::PathBuf::from(saved_first["export_dir"].as_str().unwrap());
    assert!(!old.join("audit_table.csv").exists());
    assert!(!old.join("filtered_documents.csv").exists());
    assert!(old.join("tables.xlsx").is_file());
    let rebuilt = fs::read_to_string(old.join("report.html"))?;
    for note in recorded.as_array().unwrap() {
        let escaped = note
            .as_str()
            .unwrap()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;");
        assert!(
            original.contains(&escaped) && rebuilt.contains(&escaped),
            "method note missing from HTML: {escaped}"
        );
    }
    for marker in [
        &first.name[..],
        latest["run_id"].as_str().unwrap(),
        latest["run_scope_summary"].as_str().unwrap(),
        "NMF",
        "球面 K 均值",
        "收敛",
    ] {
        assert!(
            original.contains(marker) && rebuilt.contains(marker),
            "missing report detail {marker}"
        );
    }
    assert!(rebuilt.contains("重建时间") && !original.contains("重建时间"));
    let old_csv = fs::read_to_string(old.join("frequency_table.csv"))?;
    assert!(
        old_csv
            .lines()
            .any(|line| line.split(',').any(|v| v == "数据"))
    );
    assert!(
        !fs::read_to_string(now)?
            .lines()
            .any(|line| line.split(',').any(|v| v == "数据"))
    );
    let with_audit=call(ExportProject,json!({"project_id":id,"from_snapshot":true,"include_audit":true,"run_id":latest["run_id"],"formats":["csv"]}))?.value;
    let audited = std::path::Path::new(with_audit["export_dir"].as_str().unwrap());
    assert!(audited.join("audit_table.csv").is_file());
    assert!(audited.join("filtered_documents.csv").is_file());
    for payload in [
        json!({"project_id":id,"from_snapshot":true,"run_id":"missing","formats":["xlsx"]}),
        json!({"project_id":id,"run_id":latest["run_id"],"formats":["csv"]}),
    ] {
        assert!(call(ExportProject, payload).is_err());
    }
    let compatibility = call(
        RunWorkflow,
        json!({"project_id":id,"execution_mode":"compatibility"}),
    );
    assert!(compatibility.is_err());
    // A user stop during a run keeps the prior DB, manifest and published
    // directory intact, including when the snapshot has already been written.
    let get_files = || -> Result<std::collections::BTreeSet<std::ffi::OsString>> {
        Ok(fs::read_dir(dir.join("runs"))?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<std::io::Result<_>>()?)
    };
    let original = get_files()?;
    let manifest = fs::read(dir.join("project.json"))?;
    let original_rows = call(LoadResult, json!({"project_id":id,"key":"frequency_table"}))?.value;
    // Stop while assembling an old table, after rendering a workbook and
    // after copying current files. No staging directory may leak on any path.
    let exported = || -> Result<std::collections::BTreeSet<std::ffi::OsString>> {
        Ok(fs::read_dir(dir.join("exports"))?
            .map(|e| e.map(|f| f.file_name()))
            .collect::<std::io::Result<_>>()?)
    };
    let previous = exported()?;
    let published = fs::read(now)?;
    for (history, at) in [(true, 0.25), (true, 0.97), (false, 0.97)] {
        let control = textflow_core::engine::RunControl::watched();
        let run = if history {
            latest
        } else {
            changed.latest().unwrap()
        };
        let request = json!({"project_id":id,"formats":["csv","xlsx"],"from_snapshot":history,"run_id":run["run_id"]});
        let mut progress = 0.;
        let reply = session.execute_watched(ExportProject, &request, control.clone(), |event| {
            assert!(event.progress >= progress);
            progress = event.progress;
            if progress >= at && control.is_running() {
                assert!(control.request_stop());
            }
        })?;
        assert!(progress >= at);
        assert_eq!(reply.value["stopped"], true);
        assert_eq!(exported()?, previous);
        assert_eq!(fs::read(now)?, published);
        assert_eq!(fs::read(dir.join("project.json"))?, manifest);
    }
    let control = textflow_core::engine::RunControl::watched();
    let mut committed = false;
    let saved = session.execute_watched(
        ExportProject,
        &json!({"project_id":id,"from_snapshot":true,
        "formats":["csv"],"run_id":latest["run_id"]}),
        control.clone(),
        |event| {
            if event.progress >= 0.99 {
                committed = true;
                assert!(!control.request_stop());
            }
        },
    )?;
    assert!(committed && saved.value["stopped"] != true);
    assert_eq!(exported()?.len(), previous.len() + 1);
    let retried = std::path::Path::new(saved.value["export_dir"].as_str().unwrap());
    assert_eq!(
        fs::read(retried.join("frequency_table.csv"))?,
        fs::read(old.join("frequency_table.csv"))?
    );
    let stop = textflow_core::engine::RunControl::watched();
    let cancel = session.execute_watched(
        RunWorkflow,
        &json!({"project_id":id,"run_mode":"incremental"}),
        stop.clone(),
        |event| {
            if event.progress >= 0.71 && stop.is_running() {
                assert!(stop.request_stop())
            }
        },
    )?;
    assert_eq!(cancel.value["stopped"], true);
    assert_eq!(manifest, fs::read(dir.join("project.json"))?);
    assert_eq!(original, get_files()?);
    assert_eq!(
        original_rows,
        execute(
            &mut session,
            LoadResult,
            json!({"project_id":id,"key":"frequency_table"})
        )?
        .value
    );
    let stop = textflow_core::engine::RunControl::watched();
    let cancel = session.execute_watched(
        RunExperimentMatrix,
        &json!({"project_id":id,"experiment_id":experiment}),
        stop.clone(),
        |event| {
            if event.progress > 0.51 && stop.is_running() {
                assert!(stop.request_stop())
            }
        },
    )?;
    assert_eq!(cancel.value["stopped"], true);
    let kept = cancel.workspace.unwrap().current_project.unwrap();
    assert_eq!(kept.run_history.len(), changed.run_history.len() + 1);
    assert_eq!(kept.latest().unwrap()["variant_index"], 0);
    assert_eq!(original.len() + 1, get_files()?.len());
    let mut call = |a, p| execute(&mut session, a, p);
    let deleted = call(DeleteProject, json!({"project_id":id}))?
        .workspace
        .unwrap();
    assert_eq!(&deleted.current_project.unwrap().id, prev);
    assert!(!dir.exists());
    // A stale recent list, a missing database, and an old sample
    // revision do not block running other projects in the pure edition.
    let root = ws.join("projects");
    let old = root.join("broken.tfproj");
    fs::create_dir(&old)?;
    fs::write(old.join("project.json"), b"{invalid")?;
    let state = root.join("workspace.json");
    let mut index: Value = serde_json::from_slice(&fs::read(&state)?)?;
    index["builtin_samples_revision"] = json!(1);
    index["recent_project_ids"] = json!(["missing", prev, prev]);
    index["current_project_id"] = json!("missing");
    let stale = serde_json::to_vec(&index)?;
    fs::write(&state, &stale)?;
    let ws2 = call(LoadWorkspace, json!({}))?.workspace.unwrap();
    assert_eq!(ws2.index_warnings.len(), 1);
    assert!(ws2.index_warnings[0].contains("broken.tfproj"));
    assert_eq!(ws2.recent_projects.len(), 3);
    assert!(ws2.current_project.is_none());
    assert_eq!(fs::read(&state)?, stale);
    let restored = call(OpenProject, json!({"project_id":prev}))?
        .workspace
        .unwrap();
    assert_eq!(&restored.current_project.unwrap().id, prev);
    assert_eq!(fs::read(old.join("project.json"))?, b"{invalid");
    assert!(!ws.join("cache/engine.log").exists());
    Ok(())
}
