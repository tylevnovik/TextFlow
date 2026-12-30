//! Compare a completed GPUI extension replay with the Compute binary and plugin
//! from one or more trusted release archives. Never run a plugin from the replay.
use crate::{
    archive::read_zip,
    common::{
        canonical, csv_rows, digest, file_digest, isolated, load, output, parse_json, root,
        save_report, scratch,
    },
};
use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod tests;

#[derive(clap::Args)]
pub struct Args {
    /// Root of a completed GPUI replay containing frames/ and workspace/.
    replay: PathBuf,
    /// Release directory to check. Repeat to compare releases. Defaults to dist/native.
    #[arg(long, value_name = "RELEASE")]
    dist: Vec<PathBuf>,
    /// Save the verification report to a new JSON file.
    #[arg(long)]
    report: Option<PathBuf>,
    /// Parent of the temporary SQLite snapshot and extracted binaries.
    #[arg(long)]
    scratch: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
struct Archive {
    name: String,
    sha256: String,
}

fn check_archives(dist: &Path) -> Result<Archive> {
    let config = load(root().join("textflow.config.json"))?;
    let version = config["product"]["version"]
        .as_str()
        .context("missing product version")?;
    let studio = format!("TextFlow-Studio-{version}-windows-x64");
    let compute = format!("TextFlow-Compute-{version}-windows-x64.zip");
    let portable = format!("{studio}-portable.zip");
    let installer = format!("{studio}-setup.exe");
    let allowed = [portable.as_str(), installer.as_str(), compute.as_str()];
    let mut actual = BTreeSet::new();
    for entry in fs::read_dir(dist)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if !kind.is_dir()
            && entry.path().extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("exe")
            })
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            ensure!(
                kind.is_file() && allowed.contains(&name.as_str()),
                "unexpected release artifact: {name}"
            );
            actual.insert(name);
        }
    }
    // Same-version optional packages from an earlier build may remain on disk.
    // Only this manifest can select them for the current verification.
    let manifest = dist.join("SHA256SUMS");
    ensure!(
        manifest.symlink_metadata()?.is_file(),
        "invalid checksum file"
    );
    let text = fs::read_to_string(manifest)?;
    let mut files = BTreeMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let (hash, name) = line.split_once("  ").context("invalid SHA256SUMS entry")?;
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                && allowed.contains(&name)
                && files.insert(name, hash).is_none(),
            "invalid or duplicate SHA256SUMS entry"
        );
    }
    ensure!(
        files.contains_key(portable.as_str()),
        "missing portable Studio checksum"
    );
    for (&name, &hash) in &files {
        ensure!(actual.contains(name), "missing release artifact: {name}");
        ensure!(
            file_digest(dist.join(name))? == hash,
            "SHA-256 mismatch: {name}"
        );
    }
    let name = if files.contains_key(compute.as_str()) {
        compute
    } else {
        portable
    };
    Ok(Archive {
        sha256: files[name.as_str()].to_owned(),
        name,
    })
}

fn project_file(base: &Path, relative: impl AsRef<Path>) -> Result<PathBuf> {
    let resolved = base.join(relative).canonicalize()?;
    let parent = base.canonicalize()?;
    ensure!(
        resolved != parent && resolved.starts_with(parent),
        "path outside replay project"
    );
    Ok(resolved)
}

fn compressed_json(bytes: &[u8]) -> Result<Value> {
    let mut json = Vec::new();
    MultiGzDecoder::new(bytes).read_to_end(&mut json)?;
    parse_json(&json)
}

fn snapshot_tables(project: &Path, home: &Path) -> Result<Value> {
    // SQLite may create shared memory beside a WAL database even in read-only
    // mode. Copy both files before opening it so the original remains intact.
    let copy = home.join("project.db");
    fs::copy(project_file(project, "project.db")?, &copy)?;
    if project.join("project.db-wal").try_exists()? {
        fs::copy(
            project_file(project, "project.db-wal")?,
            home.join("project.db-wal"),
        )?;
    }
    let db = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let built_in: i64 = db.query_row(
        "SELECT COUNT(*) FROM dictionary_tables WHERE built_in=1",
        [],
        |r| r.get(0),
    )?;
    ensure!(built_in == 0, "unexpected built-in dictionaries");
    let entries = db
        .prepare("SELECT source FROM dictionary_entries")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(entries == ["因此"], "incorrect migrated dictionary");
    let mut tables = Map::new();
    let mut query = db.prepare("SELECT result_key,payload_json_gz FROM result_tables")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let data = compressed_json(row.get_ref(1)?.as_blob()?)?;
        if key != "report_files" {
            ensure!(data.is_array(), "invalid replay table: {key}");
            ensure!(tables.insert(key, data).is_none(), "duplicate replay table");
        }
    }
    for key in ["keyword_result", "wasm_table", "frequency_table"] {
        ensure!(
            tables
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty()),
            "missing {key}"
        );
    }
    Ok(Value::Object(tables))
}

// CSV and SQLite may represent the same number as 25 and 25.0. Compare
// values here, then separately verify the typed JSON fingerprint for Compute.
fn same_values(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => {
            a.as_f64().map(f64::to_bits) == b.as_f64().map(f64::to_bits)
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_values(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, x)| b.get(key).is_some_and(|y| same_values(x, y)))
        }
        _ => left == right,
    }
}

fn check_csv(path: &Path, saved: &Value) -> Result<()> {
    let mut records = csv_rows(&fs::read(path)?)?;
    for row in &mut records {
        let tf = row["tf"]
            .as_str()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())
            .context("invalid plugin CSV frequency")?;
        let share = row["share_percent"]
            .as_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|s| s.is_finite())
            .context("invalid plugin CSV share")?;
        let term = row["term"].as_str().context("invalid plugin CSV term")?;
        *row = json!({"term":term,"tf":tf,"share_percent":share});
    }
    ensure!(
        same_values(&Value::Array(records), saved),
        "plugin CSV differs from saved plugin table"
    );
    Ok(())
}

#[derive(Debug)]
struct Fixture {
    request: PathBuf,
    input_id: String,
    module_id: String,
    tables: Value,
    keyword_method: &'static str,
}

fn read_fixture(replay: &Path, home: &Path) -> Result<Fixture> {
    let frames = replay.join("frames");
    ensure!(
        fs::read_to_string(frames.join("verified.txt"))?.trim() == "GPUI replay complete",
        "incomplete GPUI replay"
    );
    let projects = replay.join("workspace/projects");
    let mut found = Vec::new();
    for entry in fs::read_dir(&projects)? {
        let name = entry?.file_name();
        let text = name.to_string_lossy();
        if text.contains("迁移") && text.ends_with(".tfproj") {
            found.push(name);
        }
    }
    ensure!(found.len() == 1, "expected one migrated replay fixture");
    let project = project_file(&projects, &found[0])?;
    let manifest = load(project_file(&project, "project.json")?)?;
    let migration = load(project_file(&project, "migration.json")?)?;
    ensure!(
        migration["source_id"] == "old" && migration["documents"] == 3,
        "wrong migration source or document count"
    );
    ensure!(
        manifest["settings"]["dictionary_baseline"] == "project",
        "did not preserve original dictionary"
    );
    let original = project_file(
        &project,
        migration["original_manifest"]
            .as_str()
            .context("missing original manifest")?,
    )?;
    ensure!(
        fs::read(original)? == fs::read(frames.join("archive.tfproj/project.json"))?,
        "original manifest changed"
    );

    let tables = snapshot_tables(&project, home)?;
    let history = manifest["run_history"]
        .as_array()
        .and_then(|runs| runs.last())
        .context("missing run history")?;
    let id = history["run_id"].as_str().context("missing run ID")?;
    let directory = project_file(&project, Path::new("runs").join(id))?;
    let request = project_file(&directory, "request.json.gz")?;
    let options = &compressed_json(&fs::read(&request)?)?["options"];
    let plan = &history["execution_plan"];
    // Older replays saved YAKE. The long-picker replay selects NC-Value.
    let keyword_method = if frames.join("keyword-choice.png").try_exists()? {
        "nc_value"
    } else {
        "yake"
    };
    ensure!(
        options["keyword_method"] == keyword_method,
        "wrong keyword method in saved request"
    );
    if keyword_method == "nc_value" {
        let details = &plan["operations"]["keyword_extraction"]["details"];
        ensure!(
            details["keyword_method"] == keyword_method && details["project_scoring"] == "corpus",
            "wrong NC-Value audit in saved execution plan"
        );
    }
    let module_id = options["table_steps"][0]["action"]["config"]["sha256"]
        .as_str()
        .context("missing plugin fingerprint")?;
    let input_id = plan["input_sha256"]
        .as_str()
        .context("missing input fingerprint")?;
    check_csv(
        &project_file(&directory, "outputs/wasm_table.csv")?,
        &tables["wasm_table"],
    )?;
    Ok(Fixture {
        request,
        input_id: input_id.to_owned(),
        module_id: module_id.to_owned(),
        tables,
        keyword_method,
    })
}

fn extract(dist: &Path, archive: &Archive, folder: &Path) -> Result<()> {
    let bytes = fs::read(dist.join(&archive.name))?;
    ensure!(
        digest(&bytes) == archive.sha256,
        "release archive changed during verification"
    );
    read_zip(&bytes, |name, data| {
        if matches!(
            name,
            "textflow-compute.exe" | "textflow-infer.exe" | "term-share.wasm"
        ) {
            let mut options = fs::File::options();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o700);
            }
            options.open(folder.join(name))?.write_all(data)?;
        }
        Ok(())
    })
}

fn verify(replay: &Path, distributions: &[PathBuf], parent: &Path) -> Result<Value> {
    let home = scratch(parent, "tf-replay-")?;
    let fixture = read_fixture(replay, home.path())?;
    let tables = fixture
        .tables
        .as_object()
        .context("missing replay tables")?;
    let keys: BTreeSet<_> = tables.keys().collect();
    let rows: usize = tables
        .values()
        .filter_map(Value::as_array)
        .map(Vec::len)
        .sum();
    let hash = digest(canonical(&fixture.tables));
    let mut checks = Vec::new();
    let timeout = Duration::from_secs(180);
    for dist in distributions {
        let archive = check_archives(dist)?;
        let folder = scratch(home.path(), "compute-")?;
        let dir = folder.path();
        extract(dist, &archive, dir)?;
        let plugin = dir.join("term-share.wasm");
        let exe = dir.join("textflow-compute.exe");
        ensure!(
            file_digest(&plugin)? == fixture.module_id,
            "wrong plugin version"
        );
        let compute = || {
            let mut command = isolated(dir, &exe);
            command.arg("--input").arg(&fixture.request);
            command
        };
        let rejected = output(&mut compute(), None, true, timeout)?;
        ensure!(
            String::from_utf8_lossy(&rejected).contains(&fixture.module_id),
            "missing-plugin error did not identify the required module"
        );
        let package = dist
            .file_name()
            .context("missing package name")?
            .to_string_lossy();
        for threads in [1, 6] {
            let mut cmd = compute();
            cmd.arg("--threads")
                .arg(threads.to_string())
                .arg("--plugin")
                .arg(&plugin);
            let result = parse_json(&output(&mut cmd, None, false, timeout)?)?;
            ensure!(
                result["input_sha256"] == fixture.input_id,
                "input digest differs from Studio"
            );
            let actual = &result["tables"];
            let values = actual.as_object().context("missing Compute tables")?;
            ensure!(
                values.keys().collect::<BTreeSet<_>>() == keys,
                "different table keys"
            );
            for (key, saved) in tables {
                ensure!(
                    same_values(&values[key], saved),
                    "different values in {key} with {threads} thread(s)"
                );
            }
            ensure!(
                digest(canonical(actual)) == hash,
                "table fingerprint mismatch"
            );
            checks.push(json!({
                "package":package, "archive_sha256":archive.sha256, "threads":threads,
                "input_sha256":fixture.input_id, "compared":keys.len(), "rows":rows, "tables_sha256":hash
            }));
            println!(
                "{package} · {threads} thread(s) · {} tables verified",
                keys.len()
            );
        }
    }
    Ok(json!({
        "documents":3, "preserves_manifest":true, "uses_saved_dictionary":true, "enabled_only":true,
        "keyword_method":fixture.keyword_method, "module_sha256":fixture.module_id,
        "keyword_rows":tables["keyword_result"].as_array().context("missing keyword rows")?.len(),
        "plugin_csv_rows":tables["wasm_table"].as_array().context("missing plugin rows")?.len(),
        "tables":keys, "checks":checks
    }))
}

pub fn run(mut args: Args) -> Result<()> {
    if let Some(path) = &args.report {
        ensure!(!path.try_exists()?, "choose a new report path");
    }
    if args.dist.is_empty() {
        args.dist.push(root().join("dist/native"));
    }
    for dist in &mut args.dist {
        *dist = std::path::absolute(&*dist)?;
    }
    let scratch = args.scratch.unwrap_or_else(std::env::temp_dir);
    let report = verify(&args.replay, &args.dist, &scratch)?;
    if let Some(path) = &args.report {
        save_report(path, &report)?;
    }
    Ok(())
}
