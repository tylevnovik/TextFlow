//! Measure opening cost and archive digest checks on a large historical project.
//! Subcommands keep cold process caches separate: run each in a fresh process.
//!   history_open_probe build <workspace> [runs]
//!   history_open_probe stats <workspace> <project_id>
//!   history_open_probe manifest <workspace> <project_id> [iterations]
//!   history_open_probe open <workspace> <project_id> [iterations]
//!   history_open_probe typed <workspace> <project_id> [iterations]
//!   history_open_probe json <workspace> <project_id> [iterations]
//!   history_open_probe verify <workspace> <project_id> [iterations]
//!   history_open_probe tamper <workspace> <project_id> <copied_workspace>
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    hint::black_box,
    path::{Path, PathBuf},
    time::Instant,
};
use textflow_core::{
    engine::{Action, Config, Session},
    model::{field, rows},
};

fn millis(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(&mut out, "{byte:02x}").unwrap();
        out
    })
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.;
    }
    let rank = ((sorted.len() as f64 - 1.) * p).round() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

fn summary(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let median = if samples.len() % 2 == 1 {
        samples[samples.len() / 2]
    } else if samples.is_empty() {
        0.
    } else {
        (samples[samples.len() / 2 - 1] + samples[samples.len() / 2]) / 2.
    };
    json!({
        "samples": samples.len(),
        "median_ms": median,
        "p95_ms": percentile(&samples, 0.95),
        "min_ms": samples.first().copied().unwrap_or(0.),
        "max_ms": samples.last().copied().unwrap_or(0.),
        "values_ms": samples,
    })
}

fn workspace_config(workspace: &Path) -> Result<Config> {
    Config::for_workspace(workspace)
}

fn project_dir(workspace: &Path, project_id: &str) -> Result<PathBuf> {
    let projects = workspace.join("projects");
    for entry in fs::read_dir(&projects)? {
        let entry = entry?;
        let dir = entry.path();
        if dir.extension().is_none_or(|e| e != "tfproj") || !dir.is_dir() {
            continue;
        }
        let manifest = dir.join("project.json");
        if manifest.is_file() {
            let value: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
            if value["id"] == project_id {
                return Ok(dir);
            }
        }
    }
    anyhow::bail!(
        "project {project_id} not found under {}",
        projects.display()
    )
}

fn read_manifest(dir: &Path) -> Result<(Vec<u8>, Value)> {
    let bytes = fs::read(dir.join("project.json"))?;
    let value = serde_json::from_slice(&bytes)?;
    Ok((bytes, value))
}

fn artifact_records(manifest: &Value) -> Vec<Value> {
    rows(&manifest["run_history"])
        .iter()
        .flat_map(|run| {
            rows(&run["artifacts"])
                .iter()
                .filter(|a| a["kind"] == "table")
                .map(|a| {
                    let mut record = a.clone();
                    record["run_id"] = run["run_id"].clone();
                    record
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn dir_bytes(root: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        total += if kind.is_dir() {
            dir_bytes(&entry.path())?
        } else if kind.is_file() {
            entry.metadata()?.len()
        } else {
            0
        };
    }
    Ok(total)
}

fn build(workspace: &Path, runs: usize) -> Result<Value> {
    ensure!(runs >= 1, "runs must be at least 1");
    ensure!(
        !workspace.exists(),
        "workspace must be a fresh path below target: {}",
        workspace.display()
    );
    if let Some(parent) = workspace.parent() {
        fs::create_dir_all(parent)?;
    }
    let started = Instant::now();
    let mut session = Session::new(workspace_config(workspace)?);
    let list = session
        .execute(Action::LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .context("workspace did not load")?;
    let project_id = list
        .recent_projects
        .iter()
        .find(|p| p.id == "project-open-mixed-03")
        .context("bundled mixed project unavailable")?
        .id
        .clone();
    session.execute(
        Action::OpenProject,
        &json!({"project_id":project_id}),
        |_| {},
    )?;
    let request = json!({"project_id":project_id,"run_mode":"incremental","execution_mode":"rust"});
    let mut ws = session
        .execute(Action::RunWorkflow, &request, |_| {})?
        .workspace
        .context("first run did not return workspace")?;
    ensure!(
        ws.current_project
            .as_ref()
            .unwrap()
            .latest()
            .context("missing run")?["status"]
            == "completed",
        "first run incomplete"
    );
    for index in 1..runs {
        let mut graph = ws
            .workflow()
            .context("bundled project missing workflow")?
            .clone();
        let png = graph
            .nodes
            .iter_mut()
            .find(|n| n.node_type == "save_png")
            .context("bundled workflow has no PNG output")?;
        png.config["chart_dpi"] = json!(96 + index as u64);
        let project = ws.current_project.as_ref().context("missing project")?;
        session.execute(Action::SaveProject, &project.workflow_patch(&graph), |_| {})?;
        ws = session
            .execute(Action::RunWorkflow, &request, |_| {})?
            .workspace
            .context("run did not return workspace")?;
        let current = ws.current_project.as_ref().context("missing project")?;
        let run = current.latest().context("missing latest run")?;
        ensure!(
            run["status"] == "completed",
            "run {index} incomplete: {:?}",
            run["error"]
        );
        ensure!(
            current.run_history.len() == index + 1,
            "unexpected run history length {} after run {index}",
            current.run_history.len()
        );
    }
    let dir = project_dir(workspace, &project_id)?;
    let (manifest_bytes, manifest) = read_manifest(&dir)?;
    let artifacts = artifact_records(&manifest);
    let db = dir.join("project.db");
    let stats = json!({
        "project_id": project_id,
        "workspace": workspace,
        "project_dir": dir,
        "build_ms": millis(started),
        "documents": manifest["document_count"],
        "runs": rows(&manifest["run_history"]).len(),
        "table_artifacts": artifacts.len(),
        "manifest_bytes": manifest_bytes.len(),
        "database_bytes": fs::metadata(&db)?.len(),
        "project_bytes": dir_bytes(&dir)?,
        "latest_run": ws.current_project.as_ref().unwrap().latest().map(|r| r["run_id"].clone()),
    });
    Ok(stats)
}

fn stats(workspace: &Path, project_id: &str) -> Result<Value> {
    let dir = project_dir(workspace, project_id)?;
    let (bytes, manifest) = read_manifest(&dir)?;
    let artifacts = artifact_records(&manifest);
    let bound = artifacts
        .iter()
        .filter(|a| a.get("table_binding_sha256").is_some())
        .count();
    let previews = artifacts
        .iter()
        .filter(|a| a.get("preview_binding_sha256").is_some())
        .count();
    let origins = artifacts
        .iter()
        .filter(|a| a.get("origins_binding_sha256").is_some())
        .count();
    let db = Connection::open_with_flags(dir.join("project.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let payload_bytes: i64 = db.query_row(
        "SELECT coalesce(sum(length(payload_json_gz)),0) FROM artifacts",
        [],
        |r| r.get(0),
    )?;
    let artifact_rows: i64 = db.query_row("SELECT count(*) FROM artifacts", [], |r| r.get(0))?;
    let result_total: i64 = db.query_row(
        "SELECT coalesce(sum(row_count),0) FROM result_tables",
        [],
        |r| r.get(0),
    )?;
    let corpus_docs: i64 =
        db.query_row("SELECT count(*) FROM corpus_documents", [], |r| r.get(0))?;
    Ok(json!({
        "project_id": project_id,
        "documents": corpus_docs,
        "runs": rows(&manifest["run_history"]).len(),
        "table_artifacts": artifacts.len(),
        "bound_table_artifacts": bound,
        "bound_previews": previews,
        "bound_origins": origins,
        "artifact_rows": artifact_rows,
        "compressed_payload_bytes": payload_bytes,
        "current_result_rows": result_total,
        "manifest_bytes": bytes.len(),
        "database_bytes": fs::metadata(dir.join("project.db"))?.len(),
        "project_bytes": dir_bytes(&dir)?,
    }))
}

fn measure_manifest(workspace: &Path, project_id: &str, iterations: usize) -> Result<Value> {
    let dir = project_dir(workspace, project_id)?;
    let path = dir.join("project.json");
    let bytes = fs::read(&path)?;
    let digest = Sha256::digest(&bytes);
    let first_start = Instant::now();
    let first_parse = serde_json::from_slice::<Value>(&bytes)?;
    let first_parse_ms = millis(first_start);
    let manifest_bytes = bytes.len();
    drop(bytes);
    let mut reads = Vec::with_capacity(iterations);
    let mut digests = Vec::with_capacity(iterations);
    let mut parses = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let data = fs::read(&path)?;
        reads.push(millis(start));
        let start = Instant::now();
        let value = Sha256::digest(&data);
        digests.push(millis(start));
        let start = Instant::now();
        let manifest: Value = serde_json::from_slice(&data)?;
        parses.push(millis(start));
        black_box((value, manifest));
    }
    Ok(json!({
        "project_id": project_id,
        "manifest_bytes": manifest_bytes,
        "manifest_sha256": hex(&digest),
        "manifest_parse_only_ms": first_parse_ms,
        "runs": rows(&first_parse["run_history"]).len(),
        "artifacts": artifact_records(&first_parse).len(),
        "read_ms": summary(reads),
        "sha256_ms": summary(digests),
        "parse_ms": summary(parses),
    }))
}

fn open_project(workspace: &Path, project_id: &str, iterations: usize) -> Result<Value> {
    let mut session = Session::new(workspace_config(workspace)?);
    let start = Instant::now();
    let first = session.execute(
        Action::OpenProject,
        &json!({"project_id": project_id}),
        |_| {},
    )?;
    let first_ms = millis(start);
    let first_ws = first
        .workspace
        .context("OpenProject did not return workspace")?;
    let first_project = first_ws
        .current_project
        .as_ref()
        .context("missing project")?;
    ensure!(first_project.id == project_id, "opened another project");
    let mut warm = Vec::with_capacity(iterations);
    let mut scripts = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let reply = session.execute(
            Action::OpenProject,
            &json!({"project_id": project_id}),
            |_| {},
        )?;
        scripts.push(millis(start));
        let ws = reply
            .workspace
            .context("OpenProject did not return workspace")?;
        ensure!(
            ws.current_project.as_ref().map(|p| p.id.as_str()) == Some(project_id),
            "wrong project"
        );
        warm.push(millis(start));
    }
    Ok(json!({
        "project_id": project_id,
        "operation": "open_project",
        "cold_process": {"ms": first_ms, "runs": first_project.run_history.len()},
        "warm": summary(warm),
    }))
}

fn load_typed(workspace: &Path, project_id: &str, iterations: usize) -> Result<Value> {
    let mut session = Session::new(workspace_config(workspace)?);
    let start = Instant::now();
    let ws = session
        .execute(Action::LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .context("LoadWorkspace returned no workspace")?;
    let cold_ms = millis(start);
    let project = ws.current_project.as_ref().context("no current project")?;
    ensure!(
        project.id == project_id,
        "current project mismatch: {}",
        project.id
    );
    let corpus_docs = ws.corpus.len();
    let runs = project.run_history.len();
    let results = project.result_counts.len();
    let mut warm = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let ws = session
            .execute(Action::LoadWorkspace, &json!({}), |_| {})?
            .workspace
            .context("LoadWorkspace returned no workspace")?;
        ensure!(
            ws.current_project.as_ref().map(|p| p.id.as_str()) == Some(project_id),
            "wrong project"
        );
        black_box(ws);
        warm.push(millis(start));
    }
    Ok(json!({
        "project_id": project_id,
        "operation": "load_workspace_typed",
        "cold_process": {"ms": cold_ms, "corpus_documents": corpus_docs, "runs": runs, "result_tables": results},
        "warm": summary(warm),
    }))
}

fn load_json(workspace: &Path, project_id: &str, iterations: usize) -> Result<Value> {
    let mut session = Session::new(workspace_config(workspace)?);
    let start = Instant::now();
    let value = session.call(Action::LoadWorkspace, &json!({}), |_| {})?;
    let cold_ms = millis(start);
    ensure!(
        value["current_project"]["id"] == project_id,
        "current project mismatch"
    );
    let bytes = serde_json::to_vec(&value)?.len();
    black_box(&value);
    drop(value);
    let mut warm = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let value = session.call(Action::LoadWorkspace, &json!({}), |_| {})?;
        black_box(&value);
        warm.push(millis(start));
    }
    Ok(json!({
        "project_id": project_id,
        "operation": "load_workspace_json",
        "projection_bytes": bytes,
        "cold_process": {"ms": cold_ms},
        "warm": summary(warm),
    }))
}

fn digest_of(source: &[u8], record: &Value, blob: &[u8]) -> String {
    let run = field(record, "run_id");
    let id = field(record, "artifact_id");
    let node = field(record, "node_id");
    let key = field(record, "result_key");
    let count = record["row_count"].as_i64().unwrap_or_default();
    let mut hash = Sha256::new()
        .chain_update(b"textflow-archive-v1")
        .chain_update(source);
    for part in [run, id, node, key] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(count.to_le_bytes());
    hash.update(blob);
    hex(hash.finalize().as_slice())
}

fn verify_archive(workspace: &Path, project_id: &str, iterations: usize) -> Result<Value> {
    let dir = project_dir(workspace, project_id)?;
    let (_, manifest) = read_manifest(&dir)?;
    let artifacts = artifact_records(&manifest);
    let by_id: HashMap<String, Value> = artifacts
        .iter()
        .filter(|a| a.get("table_binding_sha256").is_some())
        .map(|a| (field(a, "artifact_id").to_owned(), a.clone()))
        .collect();
    let db_path = dir.join("project.db");
    let mut samples = Vec::new();
    let mut compressed_bytes = 0u64;
    let mut preview_bytes = 0u64;
    let mut origins_bytes_total = 0u64;
    let mut hashed_bytes = 0u64;
    let mut rows_total = 0u64;
    let mut checked = 0usize;
    let mut origins_checked = 0usize;
    let mut previews_checked = 0usize;
    for pass in 0..=iterations {
        let db = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let start = Instant::now();
        let mut query = db.prepare(
            "SELECT artifact_id,run_id,node_id,kind,row_count,payload_json_gz,preview_json FROM artifacts ORDER BY artifact_id",
        )?;
        let mut cursor = query.query([])?;
        let mut pass_payload = 0u64;
        let mut pass_preview = 0u64;
        let mut pass_origin = 0u64;
        let mut pass_rows = 0u64;
        let mut pass_checked = 0usize;
        let mut pass_origins_checked = 0usize;
        let mut pass_previews = 0usize;
        let mut origins_query = db.prepare(
            "SELECT payload_gz FROM workflow_origins WHERE artifact_id=?1 AND run_id=?2",
        )?;
        while let Some(row) = cursor.next()? {
            let aid: String = row.get(0)?;
            let Some(record) = by_id.get(&aid) else {
                continue;
            };
            ensure!(record["kind"] == "table", "only table bindings are checked");
            let run_id: String = row.get(1)?;
            let node_id: Option<String> = row.get(2)?;
            let kind: String = row.get(3)?;
            let count: i64 = row.get(4)?;
            let payload: Vec<u8> = row.get(5)?;
            let preview: String = row.get(6)?;
            ensure!(run_id == field(record, "run_id"), "run mismatch for {aid}");
            ensure!(
                node_id.unwrap_or_default() == field(record, "node_id"),
                "node mismatch for {aid}"
            );
            ensure!(kind == "table", "kind mismatch for {aid}");
            ensure!(
                count == record["row_count"].as_i64().unwrap_or_default(),
                "count mismatch for {aid}"
            );
            let actual = digest_of(b"table", record, &payload);
            ensure!(
                actual == field(record, "table_binding_sha256"),
                "table digest mismatch for {aid}"
            );
            pass_payload += payload.len() as u64;
            pass_rows += count.max(0) as u64;
            pass_checked += 1;
            if record.get("preview_binding_sha256").is_some() {
                let actual = digest_of(b"preview", record, preview.as_bytes());
                ensure!(
                    actual == field(record, "preview_binding_sha256"),
                    "preview digest mismatch for {aid}"
                );
                pass_preview += preview.len() as u64;
                pass_previews += 1;
            }
            if let Some(expected) = record.get("origins_binding_sha256").and_then(Value::as_str) {
                let bytes: Vec<u8> = origins_query
                    .query_row(rusqlite::params![&aid, field(record, "run_id")], |r| {
                        r.get(0)
                    })?;
                let actual = digest_of(b"origins", record, &bytes);
                ensure!(actual == expected, "origins digest mismatch for {aid}");
                pass_origin += bytes.len() as u64;
                pass_origins_checked += 1;
            }
        }
        let elapsed = millis(start);
        let pass_hashed = pass_payload + pass_preview + pass_origin;
        if pass == 0 {
            compressed_bytes = pass_payload;
            preview_bytes = pass_preview;
            origins_bytes_total = pass_origin;
            hashed_bytes = pass_hashed;
            rows_total = pass_rows;
            checked = pass_checked;
            previews_checked = pass_previews;
            origins_checked = pass_origins_checked;
        }
        samples.push(json!({
            "pass": pass,
            "ms": elapsed,
            "payload_bytes": pass_payload,
            "origin_bytes": pass_origin,
            "preview_bytes": pass_preview,
            "hashed_bytes": pass_hashed,
            "rows": pass_rows,
            "tables": pass_checked,
            "previews": pass_previews,
            "origins": pass_origins_checked,
            "read_and_verify_mib_per_s": (pass_hashed as f64 / 1_048_576.) / (elapsed / 1000.).max(1e-9),
        }));
    }
    let directory = samples[0]["ms"].as_f64().unwrap_or_default();
    let warm = samples.get(1).and_then(|v| v["ms"].as_f64());
    let _ = origins_bytes_total;
    let mut session = Session::new(workspace_config(workspace)?);
    session.execute(Action::LoadWorkspace, &json!({}), |_| {})?;
    let mut targets: Vec<&Value> = by_id.values().collect();
    targets.sort_by_key(|a| a["row_count"].as_u64().unwrap_or(u64::MAX));
    let mut api_checks = Vec::new();
    for record in targets.into_iter().take(4) {
        let aid = field(record, "artifact_id");
        let start = Instant::now();
        let preview = session.call(
            Action::LoadArtifactPreview,
            &json!({"project_id":project_id,"artifact_id":aid,"limit":10}),
            |_| {},
        )?;
        let preview_ms = millis(start);
        let start = Instant::now();
        let payload = session.call(
            Action::LoadArtifactPayload,
            &json!({"project_id":project_id,"artifact_id":aid}),
            |_| {},
        )?;
        let payload_ms = millis(start);
        let payload_rows = payload.as_array().map(|a| a.len()).unwrap_or(0);
        ensure!(
            payload_rows == record["row_count"].as_u64().unwrap_or_default() as usize
                || payload_rows == 0,
            "unexpected payload shape for {aid}"
        );
        api_checks.push(json!({
            "artifact_id": aid,
            "result_key": field(record, "result_key"),
            "row_count": record["row_count"],
            "preview_ms": preview_ms,
            "preview_rows": rows(&preview["rows"]).len(),
            "payload_ms": payload_ms,
            "payload_rows": payload_rows,
        }));
    }
    Ok(json!({
        "project_id": project_id,
        "tables": checked,
        "previews": previews_checked,
        "origins": origins_checked,
        "rows": rows_total,
        "compressed_payload_bytes": compressed_bytes,
        "preview_bytes": preview_bytes,
        "origin_bytes": origins_bytes_total,
        "hashed_bytes": hashed_bytes,
        "passes": samples,
        "first_pass_ms": directory,
        "warm_pass_ms": warm,
        "read_and_verify_mib_per_s_first": samples[0]["read_and_verify_mib_per_s"],
        "read_and_verify_mib_per_s_warm": samples.get(1).map_or(Value::Null, |v| v["read_and_verify_mib_per_s"].clone()),
        "api_checks": api_checks,
    }))
}

fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let dest = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn pick_targets(manifest: &Value) -> Result<Vec<Value>> {
    let mut records: Vec<Value> = artifact_records(manifest)
        .into_iter()
        .filter(|a| {
            a.get("table_binding_sha256").is_some()
                && a.get("preview_binding_sha256").is_some()
                && a.get("result_key").and_then(Value::as_str).is_some()
        })
        .collect();
    records.sort_by_key(|a| a["row_count"].as_u64().unwrap_or(u64::MAX));
    ensure!(
        records.len() >= 4,
        "need at least four bound table artifacts"
    );
    Ok(records.into_iter().take(4).collect())
}

fn payload_load(session: &mut Session, project_id: &str, artifact: &str) -> (bool, String) {
    match session.call(
        Action::LoadArtifactPayload,
        &json!({"project_id":project_id,"artifact_id":artifact}),
        |_| {},
    ) {
        Ok(_) => (true, String::new()),
        Err(error) => (false, format!("{error:#}")),
    }
}

fn preview_load(session: &mut Session, project_id: &str, artifact: &str) -> (bool, String) {
    match session.call(
        Action::LoadArtifactPreview,
        &json!({"project_id":project_id,"artifact_id":artifact,"limit":5}),
        |_| {},
    ) {
        Ok(_) => (true, String::new()),
        Err(error) => (false, format!("{error:#}")),
    }
}

fn tamper(workspace: &Path, project_id: &str, copy: &Path) -> Result<Value> {
    ensure!(
        !copy.exists(),
        "copy path must not exist: {}",
        copy.display()
    );
    if let Some(parent) = copy.parent() {
        fs::create_dir_all(parent)?;
    }
    copy_tree(workspace, copy)?;
    let dir = project_dir(copy, project_id)?;
    let db_path = dir.join("project.db");
    let (_, manifest) = read_manifest(&dir)?;
    let targets = pick_targets(&manifest)?;
    let payload_target = field(&targets[0], "artifact_id").to_owned();
    let preview_target = field(&targets[1], "artifact_id").to_owned();
    let binding_target = field(&targets[2], "artifact_id").to_owned();
    let control_target = field(&targets[3], "artifact_id").to_owned();

    let mut baseline_session = Session::new(workspace_config(copy)?);
    baseline_session.execute(Action::LoadWorkspace, &json!({}), |_| {})?;
    let (baseline_payload, baseline_error) =
        payload_load(&mut baseline_session, project_id, &payload_target);
    let (baseline_preview, baseline_preview_error) =
        preview_load(&mut baseline_session, project_id, &preview_target);
    ensure!(
        baseline_payload && baseline_preview,
        "untampered copy failed: {baseline_error} / {baseline_preview_error}"
    );
    drop(baseline_session);

    // 1. Corrupt one compressed payload byte; the same-length digest must fail.
    {
        let db = Connection::open(&db_path)?;
        let mut blob: Vec<u8> = db.query_row(
            "SELECT payload_json_gz FROM artifacts WHERE artifact_id=?1",
            [&payload_target],
            |r| r.get(0),
        )?;
        let index = blob.len() / 2;
        blob[index] ^= 0x01;
        db.execute(
            "UPDATE artifacts SET payload_json_gz=?1 WHERE artifact_id=?2",
            rusqlite::params![blob, &payload_target],
        )?;
    }
    let mut session = Session::new(workspace_config(copy)?);
    session.execute(Action::LoadWorkspace, &json!({}), |_| {})?;
    let (ok, error) = payload_load(&mut session, project_id, &payload_target);
    let (control_ok, control_error) = preview_load(&mut session, project_id, &control_target);
    ensure!(
        !ok && error.contains("校验失败"),
        "payload tamper was not rejected: {error}"
    );
    ensure!(
        control_ok,
        "unrelated control artifact failed: {control_error}"
    );
    drop(session);

    // 2. Change preview bytes without touching payload bytes.
    {
        let db = Connection::open(&db_path)?;
        db.execute(
            "UPDATE artifacts SET preview_json = preview_json || ' ' WHERE artifact_id=?1",
            [&preview_target],
        )?;
    }
    let mut session = Session::new(workspace_config(copy)?);
    session.execute(Action::LoadWorkspace, &json!({}), |_| {})?;
    let (ok_preview, preview_error) = preview_load(&mut session, project_id, &preview_target);
    let (ok_payload, payload_error) = payload_load(&mut session, project_id, &preview_target);
    ensure!(
        !ok_preview && preview_error.contains("预览内容校验失败"),
        "preview tamper was not rejected: {preview_error}"
    );
    ensure!(
        ok_payload,
        "payload of preview-tampered artifact should still load: {payload_error}"
    );
    drop(session);

    // 3. Rewrite one manifest binding digest (wrong binding).
    {
        let path = dir.join("project.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let mut flipped = false;
        if let Some(runs) = value["run_history"].as_array_mut() {
            for run in runs {
                if let Some(artifacts) = run["artifacts"].as_array_mut() {
                    for artifact in artifacts {
                        if artifact["artifact_id"] == binding_target {
                            let digest = field(artifact, "table_binding_sha256").to_owned();
                            let mut bytes = digest.into_bytes();
                            let last = bytes.len() - 1;
                            bytes[last] = if bytes[last] == b'0' { b'1' } else { b'0' };
                            artifact["table_binding_sha256"] = String::from_utf8(bytes)?.into();
                            flipped = true;
                        }
                    }
                }
            }
        }
        ensure!(flipped, "binding target not found in manifest");
        fs::write(&path, serde_json::to_vec(&value)?)?;
    }
    let mut session = Session::new(workspace_config(copy)?);
    session.execute(Action::LoadWorkspace, &json!({}), |_| {})?;
    let (ok_binding, binding_error) = payload_load(&mut session, project_id, &binding_target);
    ensure!(
        !ok_binding && binding_error.contains("校验失败"),
        "binding tamper was not rejected: {binding_error}"
    );
    Ok(json!({
        "project_id": project_id,
        "copy": copy,
        "baseline": {"payload_ok": baseline_payload, "preview_ok": baseline_preview},
        "payload_tamper": {"rejected": !ok, "error": error, "control_preview_ok": control_ok},
        "preview_tamper": {"rejected": !ok_preview, "error": preview_error, "payload_still_ok": ok_payload},
        "binding_tamper": {"rejected": !ok_binding, "error": binding_error},
    }))
}

fn parse_count(args: &mut impl Iterator<Item = String>, default: usize) -> Result<usize> {
    args.next().map_or(Ok(default), |value| {
        value.parse::<usize>().context("expected a count")
    })
}

fn main() -> Result<()> {
    textflow_core::prefer_threads(4);
    let mut args = std::env::args().skip(1);
    let mode = args.next().context("missing mode")?;
    let workspace = PathBuf::from(args.next().context("missing workspace")?);
    match mode.as_str() {
        "build" => {
            let runs = parse_count(&mut args, 40)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&build(&workspace, runs)?)?
            );
        }
        "stats" => {
            let id = args.next().context("missing project id")?;
            println!(
                "{}",
                serde_json::to_string_pretty(&stats(&workspace, &id)?)?
            );
        }
        "manifest" => {
            let id = args.next().context("missing project id")?;
            let iterations = parse_count(&mut args, 20)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&measure_manifest(&workspace, &id, iterations)?)?
            );
        }
        "open" => {
            let id = args.next().context("missing project id")?;
            let iterations = parse_count(&mut args, 10)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&open_project(&workspace, &id, iterations)?)?
            );
        }
        "typed" => {
            let id = args.next().context("missing project id")?;
            let iterations = parse_count(&mut args, 10)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&load_typed(&workspace, &id, iterations)?)?
            );
        }
        "json" => {
            let id = args.next().context("missing project id")?;
            let iterations = parse_count(&mut args, 10)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&load_json(&workspace, &id, iterations)?)?
            );
        }
        "verify" => {
            let id = args.next().context("missing project id")?;
            let iterations = parse_count(&mut args, 2)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&verify_archive(&workspace, &id, iterations)?)?
            );
        }
        "tamper" => {
            let id = args.next().context("missing project id")?;
            let copy = PathBuf::from(args.next().context("missing copied workspace")?);
            println!(
                "{}",
                serde_json::to_string_pretty(&tamper(&workspace, &id, &copy)?)?
            );
        }
        _ => anyhow::bail!("unknown mode {mode}"),
    }
    Ok(())
}
