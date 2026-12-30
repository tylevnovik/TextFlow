//! Independent samples for paired release builds. Each invocation owns its
//! temporary workspace. Evidence mode shows rows only from the bundled NTRS project.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::rows,
};

fn bytes(root: &Path) -> Result<u64> {
    let mut total = 0;
    for e in std::fs::read_dir(root)? {
        let e = e?;
        let kind = e.file_type()?;
        total += if kind.is_dir() {
            bytes(&e.path())?
        } else if kind.is_file() {
            e.metadata()?.len()
        } else {
            0
        };
    }
    Ok(total)
}

fn main() -> Result<()> {
    let id = "project-open-papers-01";
    let mode = std::env::args().nth(1).unwrap_or_else(|| "cold".into());
    ensure!(
        matches!(
            mode.as_str(),
            "cold" | "hot" | "layout" | "inspect" | "style" | "evidence"
        ),
        "cold, hot, layout, inspect, style, evidence"
    );
    textflow_core::prefer_threads(4);
    let temp = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
    let list = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let path = &list
        .recent_projects
        .iter()
        .find(|p| p.id == id)
        .context("NTRS data unavailable")?
        .path;
    let ws = session
        .execute(OpenProject, &json!({"project_id":id}), |_| {})?
        .workspace
        .unwrap();
    let mut g = ws.workflow().context("missing graph")?.clone();
    let p = ws.current_project.as_ref().unwrap();
    let args = json!({"project_id":id,"run_mode":"incremental","execution_mode":"rust"});
    if !matches!(mode.as_str(), "cold" | "inspect" | "evidence") {
        session.execute(RunWorkflow, &args, |_| {})?;
    }
    if mode == "layout" || mode == "style" {
        if mode == "layout" {
            g.nodes[0].position.x += 50.;
        } else {
            g.nodes
                .iter_mut()
                .find(|n| n.node_type == "save_png")
                .context("expected a PNG sink")?
                .config["chart_dpi"] = 96.into();
        }
        session.execute(SaveProject, &p.workflow_patch(&g), |_| {})?;
    }
    let baseline = bytes(path)?;
    let clock = Instant::now();
    if mode == "inspect" {
        let mut times = Vec::new();
        for _ in 0..20 {
            let c = Instant::now();
            let check = textflow_core::inspect_workflow(&g)
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            std::hint::black_box(check);
            times.push(c.elapsed().as_secs_f64() * 1000.);
        }
        println!(
            "{}",
            json!({"mode":mode,"nodes":g.nodes.len(),"times_ms":times})
        );
        return Ok(());
    }
    let ws = session
        .execute(RunWorkflow, &args, |_| {})?
        .workspace
        .unwrap();
    let elapsed = clock.elapsed().as_secs_f64() * 1000.;
    let p = ws.current_project.unwrap();
    let r = p.latest().context("missing run")?;
    ensure!(r["status"] == "completed", "incomplete");
    if mode == "evidence" {
        for k in [
            "frequency_table",
            "graph_edge_table",
            "main_path_table",
            "clustering_result",
            "term_year_table",
            "term_document_table",
            "technology_indicator_table",
        ] {
            println!("{k} {}", p.results[k][0]);
        }
        return Ok(());
    }
    let delta = bytes(path)? as i64 - baseline as i64;
    let db = rusqlite::Connection::open_with_flags(
        path.join("project.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut select=db.prepare("SELECT result_key, payload_json_gz FROM result_tables WHERE result_key<>'report_files' ORDER BY result_key")?;
    let mut hash = Sha256::new();
    let mut cursor = select.query([])?;
    while let Some(row) = cursor.next()? {
        hash.update(row.get::<_, String>(0)?);
        hash.update(row.get::<_, Vec<u8>>(1)?);
    }
    println!(
        "{}",
        json!({"mode":mode,"nodes":g.nodes.len(),"elapsed_ms":elapsed,
        "added_bytes":delta,"hits":rows(&r["node_runs"]).iter().filter(|n|n["cache_hit"]==true).count(),
        "tables_sha256":hash.finalize().iter().fold(String::new(), |mut out,b| {use std::fmt::Write; write!(&mut out,"{b:02x}").unwrap();out}),"counts":p.result_counts})
    );
    Ok(())
}
