//! Run against an isolated, populated test project. Cross-check both readers,
//! including full tables that are deliberately omitted from the initial response.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::time::Instant;
use textflow_core::{
    engine::{Action, Config, Session},
    model::{Workspace, field, rows},
};

fn main() -> Result<()> {
    let cfg = Config::detect()?;
    ensure!(
        cfg.workspace
            .canonicalize()?
            .starts_with(std::env::temp_dir().canonicalize()?),
        "use a workspace copy under TEMP"
    );
    verify(cfg.clone(), None)?;
    if std::env::args().nth(1).as_deref() == Some("--with-replay") {
        // The extension exercise ends on a migrated project. Also keep
        // checking the original large-table scenario in the same workspace.
        verify(cfg, Some("城市与知识流动"))?;
    }
    Ok(())
}

fn verify(cfg: Config, name: Option<&str>) -> Result<()> {
    let mut py = Session::new(cfg.clone());
    let mut session = Session::new(cfg);
    if let Some(name) = name {
        let ws = session
            .execute(Action::LoadWorkspace, &json!({}), |_| {})?
            .workspace
            .context("no workspace")?;
        let project = ws
            .recent_projects
            .iter()
            .find(|p| p.name == name)
            .context("no matching replay project")?;
        session.execute(
            Action::OpenProject,
            &json!({"project_id":project.id}),
            |_| {},
        )?;
    }
    let mut open = || -> Result<Box<Workspace>> {
        let start = Instant::now();
        let ws = session
            .execute(Action::LoadWorkspace, &json!({}), |_| {})?
            .workspace
            .context("no workspace")?;
        ensure!(session.using_database(), "compatibility reader selected");
        println!(
            "rust snapshot {:.2} ms",
            start.elapsed().as_secs_f64() * 1000.
        );
        Ok(ws)
    };
    open()?;
    open()?;
    let ws = open()?;
    let start = Instant::now();
    let python = py.call(Action::LoadWorkspace, &json!({}), |_| {})?;
    println!(
        "python projection {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.
    );
    let reference: Workspace = serde_json::from_value(python)?;
    ensure!(
        ws.recent_projects == reference.recent_projects,
        "recent projects"
    );
    let p = ws.current_project.context("no active project")?;
    let old = reference
        .current_project
        .context("missing legacy project")?;
    ensure!(
        p.id == old.id && p.name == old.name && p.updated_at == old.updated_at,
        "project metadata"
    );
    ensure!(ws.corpus == reference.corpus, "corpus");
    // The Python reader has no local Wasm registry. Require the native
    // catalog to contain exactly the shared entries plus all enabled modules.
    let mut expected = reference
        .node_definitions
        .iter()
        .map(|d| d.kind.clone())
        .collect::<Vec<_>>();
    expected.extend(
        textflow_core::semantic::NODES
            .iter()
            .map(|&(id, _)| id.to_owned()),
    );
    expected.extend(
        ws.wasm_plugins
            .iter()
            .filter(|p| p["enabled"] == true)
            .map(|p| format!("wasm_{}", field(p, "sha256"))),
    );
    let mut actual = ws
        .node_definitions
        .iter()
        .map(|d| d.kind.clone())
        .collect::<Vec<_>>();
    expected.sort_unstable();
    actual.sort_unstable();
    ensure!(
        ws.profiles == reference.profiles && actual == expected,
        "catalog"
    );
    ensure!(
        p.workflow_definitions == old.workflow_definitions,
        "workflows"
    );
    ensure!(p.run_history == old.run_history, "run history");
    ensure!(p.artifact_records == old.artifact_records, "artifact index");
    ensure!(
        p.corpus_resources == old.corpus_resources
            && p.corpus_views == old.corpus_views
            && p.ingestion_specs == old.ingestion_specs,
        "resources"
    );
    ensure!(
        p.result_counts == old.result_counts,
        "result counts {:?} vs {:?}",
        p.result_counts,
        old.result_counts
    );
    let mut total = 0;
    let mut largest = (0, String::new(), String::new());
    for (kind, collection) in &p.dictionary_set.collections {
        let reference = &old.dictionary_set.collections[kind];
        ensure!(
            collection.tables.len() == reference.tables.len(),
            "table count {kind}"
        );
        for (t, u) in collection.tables.iter().zip(&reference.tables) {
            ensure!(
                t.id == u.id
                    && t.entry_count == u.entry_count
                    && t.enabled == u.enabled
                    && t.editable == u.editable,
                "table {}",
                t.id
            );
            total += t.entry_count;
            if t.entry_count > largest.0 {
                largest = (t.entry_count, kind.clone(), t.id.clone())
            }
        }
    }
    let check = |label: &str, value: &Value, expected: &Value| -> Result<()> {
        ensure!(
            value == expected,
            "{label} mismatch, {} / {} records",
            rows(value).len(),
            rows(expected).len()
        );
        Ok(())
    };
    let sheet = json!({"kind":largest.1,"table_id":largest.2,"project_id":p.id});
    let start = Instant::now();
    let native = session.call(Action::LoadTable, &sheet, |_| {})?;
    println!(
        "rust {} entries {:.2} ms",
        largest.0,
        start.elapsed().as_secs_f64() * 1000.
    );
    check(
        "dictionary",
        &native,
        &py.call(Action::LoadTable, &sheet, |_| {})?,
    )?;
    let mut values = 0;
    for key in p.result_keys() {
        let input = json!({"key":key,"project_id":p.id});
        let native = session.call(Action::LoadResult, &input, |_| {})?;
        let full = rows(&native["rows"]);
        let preview = rows(&p.results[key]);
        ensure!(
            full.starts_with(preview) && full.len() == p.result_counts[key],
            "{key} preview or total"
        );
        if full.len() == rows(&old.results[key]).len() {
            check(key, &native["rows"], &old.results[key])?;
        } else {
            check(key, &native, &py.call(Action::LoadResult, &input, |_| {})?)?;
        }
        values += full.len();
    }
    if let Some(a) = p
        .artifact_records
        .iter()
        .find(|a| a["row_count"].as_u64().unwrap_or(0) > 2)
    {
        let request = json!({"project_id":p.id,"artifact_id":field(a,"artifact_id"),"limit":3});
        for op in [Action::LoadArtifactPreview, Action::LoadArtifactPayload] {
            check(
                "artifact",
                &session.call(op, &request, |_| {})?,
                &py.call(op, &request, |_| {})?,
            )?;
        }
    }
    if std::env::var_os("TEXTFLOW_NATIVE_CATALOG").is_some() {
        ensure!(
            !session.started_sidecar(),
            "reading a native snapshot unexpectedly started the compatibility engine"
        );
    }
    println!(
        "verified {} documents, {} dictionary entries, {} result rows, {} historical artifacts, reader started sidecar: {}",
        ws.corpus.len(),
        total,
        values,
        p.artifact_records.len(),
        session.started_sidecar()
    );
    Ok(())
}
