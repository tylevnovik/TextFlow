use super::*;
use rusqlite::{Connection, OpenFlags};
use textflow_core::model::Workspace;

fn schema(dir: &Path, empty: bool) -> Result<Vec<String>> {
    let db = Connection::open_with_flags(dir.join("project.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if empty {
        for table in [
            "corpus_documents",
            "dictionary_tables",
            "dictionary_entries",
            "artifacts",
            "result_tables",
        ] {
            let n: i64 =
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            assert_eq!(n, 0, "{table} unexpectedly populated");
        }
    }
    let mut query =
        db.prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type, name")?;
    Ok(query
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|sql| sql.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn check_empty(ws: &Workspace) -> Result<()> {
    let p = ws.current_project.as_ref().context("project not opened")?;
    assert!(p.source_files.is_empty() && ws.corpus.is_empty());
    assert!(p.run_history.is_empty() && p.artifact_records.is_empty());
    assert!(p.result_keys().is_empty() && p.result_counts.values().all(|n| *n == 0));
    assert!(
        p.corpus_resources.is_empty() && p.corpus_views.is_empty() && p.ingestion_specs.is_empty()
    );
    assert!(p.review_tasks.is_empty() && p.experiment_specs.is_empty());
    assert_eq!(p.settings["dictionary_baseline"], "project");
    assert_eq!(p.dictionary_set.collections.len(), 8);
    assert!(
        p.dictionary_set
            .collections
            .values()
            .all(|c| c.tables.is_empty())
    );
    assert_eq!(p.workflow_definitions.len(), 1);
    let graph = p.workflow().context("missing empty canvas")?;
    assert!(graph.native_profile() && graph.nodes.is_empty() && graph.edges.is_empty());
    assert!(graph.meta["meta"].get("template_id").is_none());
    Ok(())
}

#[test]
#[ignore = "Compares empty projects to the sealed v2 database in an isolated workspace"]
fn empty_project_survives_save_restart_and_template_without_implicit_defaults() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cfg = Config::for_workspace(tmp.path())?;
    let mut session = Session::new(cfg.clone());
    execute(&mut session, LoadWorkspace, json!({}))?;
    let preset = execute(&mut session, CreateProject, json!({"name":"旧调用"}))?
        .workspace
        .unwrap();
    assert!(!preset.workflow().unwrap().nodes.is_empty());
    assert!(
        preset
            .current_project
            .as_ref()
            .unwrap()
            .dictionary_set
            .collections["stopwords"]
            .tables
            .iter()
            .any(|t| t.built_in && t.entry_count > 0)
    );
    let original = preset.active_summary().unwrap();
    let previous = fs::read(original.path.join("project.json"))?;
    let created = execute(
        &mut session,
        CreateProject,
        json!({"name":"从头开始","empty":true}),
    )?
    .workspace
    .unwrap();
    check_empty(&created)?;
    let summary = created.active_summary().unwrap();
    assert_eq!(schema(&summary.path, true)?, schema(&original.path, false)?);
    let mut patch = created
        .current_project
        .as_ref()
        .unwrap()
        .workflow_patch(created.workflow().unwrap());
    patch["settings"] = json!({"default_language":"zh"});
    let saved = execute(&mut session, SaveProject, patch)?
        .workspace
        .unwrap();
    check_empty(&saved)?;
    drop(session);

    let mut session = Session::new(cfg);
    let reopened = execute(&mut session, LoadWorkspace, json!({}))?
        .workspace
        .unwrap();
    check_empty(&reopened)?;
    let id = &summary.id;
    assert_eq!(&reopened.active_summary().unwrap().id, id);
    assert_eq!(schema(&summary.path, true)?, schema(&original.path, false)?);
    let template = execute(
        &mut session,
        SaveProjectTemplate,
        json!({"project_id":id,"name":"空画布"}),
    )?
    .value;
    assert!(
        execute(
            &mut session,
            CreateProject,
            json!({"template_id":template["id"],"name":"错误组合","empty":true})
        )
        .is_err()
    );
    let from_template = execute(
        &mut session,
        CreateProjectFromTemplate,
        json!({"template_id":template["id"],"name":"空画布副本"}),
    )?
    .workspace
    .unwrap();
    check_empty(&from_template)?;
    assert_eq!(
        from_template.recent_projects.len(),
        reopened.recent_projects.len() + 1
    );
    assert_eq!(fs::read(original.path.join("project.json"))?, previous);

    // The first user additions still use the standard graph and dictionary APIs.
    execute(&mut session, OpenProject, json!({"project_id":id}))?;
    let table = execute(
        &mut session,
        EditTable,
        json!({"project_id":id,"kind":"stopwords","operation":"create","name":"第一张词表"}),
    )?
    .value;
    execute(
        &mut session,
        EditTable,
        json!({"project_id":id,"kind":"stopwords","operation":"append",
               "table_id":table["table_id"],"entries":[{"source":"本文"}]}),
    )?;
    let mut graph = reopened.workflow().unwrap().clone();
    graph.add(
        reopened.definition("corpus_input").unwrap(),
        Default::default(),
    );
    let patch = reopened
        .current_project
        .as_ref()
        .unwrap()
        .workflow_patch(&graph);
    let edited = execute(&mut session, SaveProject, patch)?
        .workspace
        .unwrap();
    assert_eq!(edited.workflow().unwrap().nodes.len(), 1);
    let sheets = &edited
        .current_project
        .as_ref()
        .unwrap()
        .dictionary_set
        .collections["stopwords"]
        .tables;
    assert_eq!(sheets.len(), 1);
    assert!(!sheets[0].built_in && sheets[0].entry_count == 1);
    Ok(())
}
