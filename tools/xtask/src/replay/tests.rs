use super::*;
use flate2::{Compression, write::GzEncoder};

#[test]
fn manifest_selects_portable_unless_standalone_was_requested() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dist = dir.path();
    let config = load(root().join("textflow.config.json"))?;
    let version = config["product"]["version"].as_str().unwrap();
    let studio = format!("TextFlow-Studio-{version}-windows-x64");
    let compute = format!("TextFlow-Compute-{version}-windows-x64.zip");
    let portable = format!("{studio}-portable.zip");
    let setup = format!("{studio}-setup.exe");
    let line = |name: &str| format!("{}  {name}\r\n", digest(name));
    let check = |names: &[&str]| -> Result<Archive> {
        let contents: String = names.iter().map(|name| line(name)).collect();
        fs::write(dist.join("SHA256SUMS"), contents)?;
        check_archives(dist)
    };
    let expected = |name: &str| Archive {
        name: name.to_owned(),
        sha256: digest(name),
    };
    let all = [compute.as_str(), setup.as_str(), portable.as_str()];
    fs::write(dist.join(&portable), &portable)?;
    assert_eq!(check(&[&portable])?, expected(&portable));
    assert!(check(&all).unwrap_err().to_string().contains("missing"));
    for name in [&compute, &setup] {
        fs::write(dist.join(name), name)?;
    }
    assert_eq!(check(&[&compute, &portable])?, expected(&compute));
    assert_eq!(check(&[&setup, &portable])?, expected(&portable));
    assert_eq!(check(&all)?, expected(&compute));
    assert!(
        check(&[&compute, &setup])
            .unwrap_err()
            .to_string()
            .contains("missing")
    );
    assert!(
        check(&[&compute, &setup, &portable, &compute])
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    fs::write(dist.join(&compute), "changed")?;
    assert!(check(&all).unwrap_err().to_string().contains("SHA-256"));
    assert_eq!(check(&[&portable])?, expected(&portable));
    fs::write(dist.join("other.zip"), "unverified")?;
    assert!(
        check(&[&portable])
            .unwrap_err()
            .to_string()
            .contains("unexpected")
    );
    Ok(())
}

#[test]
fn extraction_rechecks_archive_bytes_and_only_writes_the_three_allowed_files() -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let dist = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let path = dist.path().join("portable.zip");
    let mut zip = ZipWriter::new(fs::File::create_new(&path)?);
    let allowed = [
        "textflow-compute.exe",
        "textflow-infer.exe",
        "term-share.wasm",
    ];
    for name in allowed.into_iter().chain([
        "textflow-studio.exe",
        "subfolder/term-share.wasm",
        "other.dll",
    ]) {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(name.as_bytes())?;
    }
    zip.finish()?;
    let archive = Archive {
        name: "portable.zip".into(),
        sha256: file_digest(&path)?,
    };
    extract(dist.path(), &archive, folder.path())?;
    assert_eq!(folder.path().read_dir()?.count(), 3);
    for name in allowed {
        assert_eq!(fs::read_to_string(folder.path().join(name))?, name);
    }
    fs::write(&path, "changed")?;
    assert!(
        extract(dist.path(), &archive, folder.path())
            .unwrap_err()
            .to_string()
            .contains("changed during verification")
    );
    Ok(())
}

fn gzip(value: &Value) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    serde_json::to_writer(&mut encoder, value)?;
    Ok(encoder.finish()?)
}

fn request(method: &str) -> Result<Vec<u8>> {
    gzip(
        &json!({"options":{"keyword_method":method,"table_steps":[{"action":{"config":{"sha256":"plugin"}}}]}}),
    )
}

fn manifest(plan: Value) -> String {
    json!({"settings":{"dictionary_baseline":"project"}, "run_history":[{"run_id":"r","execution_plan":plan}]}).to_string()
}

fn migration(original: &str) -> String {
    json!({"source_id":"old","documents":3,"original_manifest":original}).to_string()
}

fn fixture(replay: &Path) -> Result<PathBuf> {
    let project = replay.join("workspace/projects/迁移副本.tfproj");
    fs::create_dir_all(project.join("runs/r/outputs"))?;
    fs::create_dir_all(replay.join("frames/archive.tfproj"))?;
    fs::write(replay.join("frames/verified.txt"), "GPUI replay complete\n")?;
    fs::write(
        replay.join("frames/archive.tfproj/project.json"),
        r#"{"id":"old"}"#,
    )?;
    fs::write(project.join("source.json"), r#"{"id":"old"}"#)?;
    fs::write(project.join("migration.json"), migration("source.json"))?;
    fs::write(
        project.join("project.json"),
        manifest(json!({"input_sha256":"input"})),
    )?;
    fs::write(project.join("runs/r/request.json.gz"), request("yake")?)?;
    fs::write(
        project.join("runs/r/outputs/wasm_table.csv"),
        "term,tf,share_percent\n\"甲,乙\",2,25.0\n",
    )?;
    let db = Connection::open(project.join("project.db"))?;
    db.execute_batch(
        "CREATE TABLE dictionary_tables(built_in INTEGER);
        CREATE TABLE dictionary_entries(source TEXT);
        INSERT INTO dictionary_entries VALUES ('因此');
        CREATE TABLE result_tables(result_key TEXT, payload_json_gz BLOB);",
    )?;
    let payload = gzip(&json!([{"term":"甲,乙", "tf":2, "share_percent":25.0}]))?;
    for key in [
        "wasm_table",
        "keyword_result",
        "frequency_table",
        "report_files",
    ] {
        db.execute("INSERT INTO result_tables VALUES (?, ?)", (key, &payload))?;
    }
    Ok(project)
}

fn read(replay: &Path) -> Result<Fixture> {
    let home = scratch(replay, "snapshot-")?;
    read_fixture(replay, home.path())
}

#[test]
fn snapshots_are_read_only_and_check_source_dictionary_and_plugin_csv() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let replay = dir.path();
    let project = fixture(replay)?;
    let file = project.join("project.db");
    let before = file_digest(&file)?;
    let result = read(replay)?;
    let mut keys: Vec<_> = result
        .tables
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(keys, ["frequency_table", "keyword_result", "wasm_table"]);
    assert_eq!(result.module_id, "plugin");
    assert_eq!(result.input_id, "input");
    assert_eq!(result.keyword_method, "yake");
    fs::write(
        project.join("runs/r/outputs/wasm_table.csv"),
        "term,tf,share_percent\n甲,2,30\n",
    )?;
    assert!(read(replay).unwrap_err().to_string().contains("plugin CSV"));
    fs::write(project.join("source.json"), r#"{"id":"changed"}"#)?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("manifest changed")
    );
    fs::write(
        project.join("migration.json"),
        migration("../../../frames/archive.tfproj/project.json"),
    )?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("outside replay project")
    );
    assert_eq!(file_digest(&file)?, before);
    Ok(())
}

#[test]
fn picker_requires_matching_nc_value_request_and_corpus_audit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let replay = dir.path();
    let project = fixture(replay)?;
    fs::write(replay.join("frames/keyword-choice.png"), "marker")?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("keyword method")
    );
    fs::write(project.join("runs/r/request.json.gz"), request("nc_value")?)?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("NC-Value audit")
    );
    let plan = json!({"input_sha256":"input","operations":{"keyword_extraction":{"details":{
        "keyword_method":"nc_value","project_scoring":"corpus"
    }}}});
    fs::write(project.join("project.json"), manifest(plan))?;
    assert_eq!(read(replay)?.keyword_method, "nc_value");
    Ok(())
}

#[test]
fn compare_numeric_values_separately_from_typed_fingerprints() {
    let row = json!([{"tf":2,"share_percent":25.0}]);
    let other = json!([{"share_percent":25,"tf":2.0}]);
    assert!(same_values(&row, &other));
    assert_ne!(canonical(&row), canonical(&other));
    assert!(!same_values(&row, &json!([{"tf":2, "share_percent":"25"}])));
    assert!(!same_values(
        &row,
        &json!([{"tf":2, "share_percent":25,"added":null}])
    ));
    assert!(!same_values(&json!(-0.0), &json!(0)));
}

#[test]
fn wal_changes_are_checked_without_editing_the_project() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let replay = dir.path();
    let project = fixture(replay)?;
    let db = Connection::open(project.join("project.db"))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
        INSERT INTO dictionary_tables VALUES (1);",
    )?;
    let wal = project.join("project.db-wal");
    let before = file_digest(&wal)?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("built-in dictionaries")
    );
    assert_eq!(file_digest(&wal)?, before);
    db.execute_batch("DELETE FROM dictionary_tables; DELETE FROM dictionary_entries;")?;
    assert!(
        read(replay)
            .unwrap_err()
            .to_string()
            .contains("incorrect migrated dictionary")
    );
    Ok(())
}
