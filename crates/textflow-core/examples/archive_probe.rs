//! Cross-build compatibility probe. Build this same example against two
//! checkouts. Run the reader with the writer executable as its only argument.
//! All three NTRS projects live in a disposable directory owned by the reader.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path, process::Command};
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{field, rows},
};

const PROJECTS: [&str; 3] = [
    "project-open-papers-01",
    "project-open-patents-02",
    "project-open-mixed-03",
];

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        write!(&mut out, "{b:02x}").unwrap();
        out
    })
}

fn inspect(session: &mut Session, project: &str, run: &Value) -> Result<Value> {
    let mut counts = json!({});
    let mut digest = Sha256::new();
    let mut total = 0;
    for a in rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "table")
    {
        let key = field(a, "result_key");
        let table = session.call(
            LoadArtifactPayload,
            &json!({"project_id":project,"artifact_id":a["artifact_id"]}),
            |_| {},
        )?;
        let len = table.as_array().context("Expected a table")?.len();
        ensure!(a["row_count"] == len, "Count changed at {key}");
        total += len;
        counts[key] = len.into();
        digest.update(serde_json::to_vec(&(key, &a["node_id"], &table))?);
    }
    let run_id = &run["run_id"];
    let proof = session.call(
        TraceEvidence,
        &json!({"project_id":project,"run_id":run_id,"result_key":"frequency_table","index":0}),
        |_| {},
    )?;
    ensure!(
        proof["documents"].is_number() && proof["occurrences"].is_number(),
        "Missing archived concordance for {project}"
    );
    let exported = session.call(
        ExportProject,
        &json!({"project_id":project,"run_id":run_id,"current_table":"frequency_table",
            "scope":"current","formats":["csv","xlsx"]}),
        |_| {},
    )?;
    let mut formats = json!({});
    for file in rows(&exported["files"]) {
        let table = textflow_files::read(Path::new(field(file, "path")), 100_000)?;
        ensure!(
            counts["frequency_table"] == table.count && table.count == table.rows.len(),
            "Export lost rows"
        );
        let signature = Sha256::digest(serde_json::to_vec(&(table.fields, table.rows))?);
        formats[field(file, "format")] = hex(&signature).into();
    }
    ensure!(
        formats["csv"].is_string() && formats["xlsx"].is_string(),
        "Expected both exports"
    );
    let digest = digest.finalize();
    Ok(json!({
        "tables":counts.as_object().unwrap().len(), "rows":total,
        "records":hex(&digest),"exports":formats,
        "occurrences":proof["occurrences"],"documents":proof["documents"],
        "workflow_hash":run["workflow_hash"]
    }))
}

fn collect(workspace: &Path, seed: bool) -> Result<Value> {
    let mut session = Session::new(Config::for_workspace(workspace)?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let mut report = json!({});
    for id in PROJECTS {
        let request = json!({"project_id":id,"execution_mode":"rust","run_mode":"full"});
        let mut opened = session.execute(OpenProject, &request, |_| {})?;
        if seed {
            opened = session.execute(RunWorkflow, &request, |_| {})?;
        }
        let ws = opened.workspace.context("Expected workspace")?;
        let project = ws.current_project.as_ref().context("Missing project")?;
        let old = project.latest().context("Missing historical run")?;
        ensure!(old["status"] == "completed", "Incomplete workflow");
        let reference = inspect(&mut session, id, old)?;
        if !seed {
            // A newly committed run must not alter or shadow the earlier one.
            session.execute(RunWorkflow, &request, |_| {})?;
            let ws = session
                .execute(OpenProject, &request, |_| {})?
                .workspace
                .unwrap();
            let current = ws.current_project.as_ref().unwrap();
            ensure!(current.run_history.len() == project.run_history.len() + 1);
            let archived = current
                .run_history
                .iter()
                .find(|r| r["run_id"] == old["run_id"])
                .context("Lost previous run")?;
            ensure!(archived == old, "Changed the historical record");
            ensure!(
                inspect(&mut session, id, archived)? == reference,
                "Lost archived data"
            );
        }
        report[id] = reference;
    }
    Ok(report)
}

fn main() -> Result<()> {
    textflow_core::prefer_threads(4);
    let mut args = env::args_os().skip(1);
    let writer = args
        .next()
        .context("Expected a trusted archive_probe writer executable")?;
    if writer == "--seed" {
        let parent = args.next().context("Missing new workspace")?;
        ensure!(args.next().is_none());
        // Refuse to create data in any pre-existing workspace.
        fs::create_dir(&parent)?;
        println!("{}", collect(Path::new(&parent), true)?);
        return Ok(());
    }
    ensure!(args.next().is_none());
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("workspace");
    let out = Command::new(writer).arg("--seed").arg(&root).output()?;
    ensure!(
        out.status.success(),
        "Writer failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected: Value = serde_json::from_slice(&out.stdout)?;
    let actual = collect(&root, false)?;
    ensure!(
        actual == expected,
        "Archive mismatch\nWriter {expected}\nReader {actual}"
    );
    println!("{}", serde_json::to_string_pretty(&actual)?);
    Ok(())
}
