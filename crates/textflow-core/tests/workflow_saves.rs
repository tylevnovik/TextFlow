//! Separate windows keep their own snapshots but write the same v2 project.
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{Project, WorkflowEdit},
    workflow::Workflow,
};

fn open(session: &mut Session) -> Result<Project> {
    Ok(session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
}

fn save(session: &mut Session, patch: Value) -> Result<Project> {
    Ok(session
        .execute(SaveProject, &patch, |_| {})?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
}

#[test]
fn other_windows_new_and_edited_workflows_survive_reopen() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = Config::for_workspace(temp.path())?;
    let mut a = Session::new(cfg.clone());
    let mut b = Session::new(cfg.clone());
    open(&mut a)?;
    let project = a
        .execute(
            CreateProject,
            &json!({"name":"parallel","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let old = open(&mut b)?;
    assert_eq!(project.id, old.id);
    let mut second = Workflow {
        workflow_id: "another".into(),
        name: "A".into(),
        ..Default::default()
    };
    second
        .meta
        .insert("extension".into(), json!({"steps":[2,1]}));
    let first_save = save(&mut a, project.workflow_patch(&second))?;
    let mut first = old.workflow().unwrap().clone();
    first.name = "B".into();
    let b_saved = save(&mut b, old.workflow_patch(&first))?;
    let reopened = open(&mut Session::new(cfg.clone()))?;
    assert_eq!(
        reopened.workflow_definitions,
        [first.clone(), second.clone()]
    );
    assert_eq!(reopened.workflow(), Some(&first));

    second.name.push('2');
    save(&mut a, first_save.workflow_patch(&second))?;
    first.name.push('2');
    save(&mut b, b_saved.workflow_patch(&first))?;
    let latest = open(&mut Session::new(cfg))?;
    assert_eq!(latest.workflow_definitions, [first, second]);
    Ok(())
}

#[test]
fn stale_save_is_rejected_before_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = Config::for_workspace(temp.path())?;
    let mut a = Session::new(cfg.clone());
    let mut b = Session::new(cfg.clone());
    open(&mut a)?;
    let ws = a
        .execute(
            CreateProject,
            &json!({"name":"conflict","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let path = ws.active_summary().unwrap().path.join("project.json");
    let old = open(&mut b)?;
    let mut mine = old.workflow().unwrap().clone();
    mine.name = "B".into();
    let mut theirs = ws.workflow().unwrap().clone();
    theirs
        .meta
        .insert("extension".into(), json!({"flag": true}));
    save(&mut a, ws.current_project.unwrap().workflow_patch(&theirs))?;
    let before = fs::read(&path)?;
    let error = save(&mut b, old.workflow_patch(&mine)).unwrap_err();
    assert!(error.to_string().contains("冲突"), "{error:#}");
    assert_eq!(fs::read(&path)?, before);
    let mut mixed = old.workflow_patch(&mine);
    mixed["settings"] = json!({"default_language":"en"});
    let error = save(&mut b, mixed).unwrap_err();
    assert!(error.to_string().contains("冲突"), "{error:#}");
    assert_eq!(fs::read(&path)?, before);
    let latest = open(&mut Session::new(cfg))?;
    assert_eq!(latest.workflow(), Some(&theirs));
    assert!(latest.run_history.is_empty());
    // A legacy full list must not bypass the version check.
    assert!(save(&mut b, json!({"id":old.id,"workflow_definitions":[mine]})).is_err());
    assert_eq!(fs::read(&path)?, before);
    let copy = WorkflowEdit::Copy { draft: &mine }.patch(&old.id, &[]);
    let copied = save(&mut b, copy)?;
    assert_eq!(copied.workflow_definitions.len(), 2);
    assert_eq!(copied.workflow_definitions[0], theirs);
    assert_ne!(copied.active_workflow_id, mine.workflow_id);
    mine.workflow_id = copied.active_workflow_id.clone();
    assert_eq!(copied.workflow(), Some(&mine));
    assert!(copied.run_history.is_empty());
    Ok(())
}

#[test]
fn removed_graph_cannot_be_recreated_by_update_or_quick_draft_ancestry() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = Config::for_workspace(temp.path())?;
    let mut a = Session::new(cfg.clone());
    let mut b = Session::new(cfg.clone());
    open(&mut a)?;
    let ws = a
        .execute(
            CreateProject,
            &json!({"name":"deleted","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let path = ws.active_summary().unwrap().path.join("project.json");
    let old = open(&mut b)?;
    let mut mine = old.workflow().unwrap().clone();
    mine.name = "local".into();
    let quick = Workflow {
        workflow_id: "wf-quick-1".into(),
        name: "quick".into(),
        ..Default::default()
    };
    let remote = save(&mut a, ws.current_project.unwrap().workflow_patch(&quick))?;
    // Simulate an external editor removing the now-inactive flow in this fixture.
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    manifest["workflow_definitions"] = json!([quick]);
    let before = serde_json::to_vec(&manifest)?;
    fs::write(&path, &before)?;
    let error = save(&mut b, old.workflow_patch(&mine)).unwrap_err();
    assert!(error.to_string().contains("冲突"));
    assert_eq!(fs::read(&path)?, before);

    // Both windows chose the same quick ID. No earlier draft may leak into
    // the project on a failed save. An explicit copy can safely keep both.
    let mut local = quick.clone();
    local.name = "local quick".into();
    let create = WorkflowEdit::Create { draft: &local }.patch(&old.id, &[&mine]);
    let error = save(&mut b, create).unwrap_err();
    assert!(error.to_string().contains("冲突"));
    assert_eq!(fs::read(&path)?, before);
    let copy = WorkflowEdit::Copy { draft: &local }.patch(&old.id, &[&mine]);
    save(&mut b, copy)?;
    let latest = open(&mut Session::new(cfg))?;
    assert_eq!(latest.workflow_definitions.len(), 3);
    assert_eq!(&latest.workflow_definitions[0], remote.workflow().unwrap());
    assert_eq!(latest.workflow().unwrap().name, local.name);
    assert_ne!(latest.active_workflow_id, quick.workflow_id);
    assert!(
        latest
            .workflow_definitions
            .iter()
            .all(|g| g.workflow_id != mine.workflow_id)
    );
    assert_eq!(latest.workflow_definitions[2].name, "local · 草稿副本");
    assert_ne!(
        latest.workflow_definitions[2].workflow_id,
        latest.active_workflow_id
    );
    Ok(())
}
