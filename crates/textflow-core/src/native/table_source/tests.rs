use super::*;
use std::fs;

#[test]
fn path_grants_follow_sqlite_commit_even_when_manifest_recovery_is_needed() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let work = workspace.path();
    let root = work.join("projects/test.tfproj");
    fs::create_dir_all(&root)?;
    let original = work.join("table.csv");
    fs::write(&original, "key,value\nabc,2\n")?;
    let info = json!({"id":"table-src-test","storage":"reference","format":"csv",
        "sha256":sha(&fs::read(&original)?),"source_bytes":original.metadata()?.len(),
        "row_count":1,"columns":["key","value"],"options":{}});
    let manifest = root.join("project.json");
    store::atomic(
        &manifest,
        &json!({"id":"p","schema_version":"2.0.0","dictionary_set":{"storage":"project.db"},
            "results":{"storage":"project.db"},"workflow_definitions":[],"run_history":[]}),
    )?;
    let db = Connection::open(root.join("project.db"))?;
    db.execute_batch(
        "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
         INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');",
    )?;
    let write = || save_source(work, &root, "p", &info, &original, &[]);
    let path = granted(work, "p", "table-src-test", false)?;
    // Counting documents fails after both the source and the grant were staged.
    let error = write().unwrap_err();
    assert!(format!("{error:#}").contains("corpus_documents"));
    assert!(!path.exists());
    assert!(!db.table_exists(None, "workflow_sources")?);
    db.execute_batch("CREATE TABLE corpus_documents(id TEXT PRIMARY KEY);")?;

    // Grant collisions must neither overwrite nor delete a previous grant.
    fs::write(&path, "stable")?;
    assert!(write().is_err());
    assert_eq!(fs::read_to_string(&path)?, "stable");
    fs::remove_file(&path)?;

    // Publishing metadata fails after commit. A reopen must retain access.
    let blocker = root.join("metadata");
    fs::write(&blocker, "busy")?;
    let error = write().unwrap_err().context("wrapped");
    assert!(error.is::<crate::outcome::Committed>());
    assert!(path.is_file());
    assert!(crate::repository::file(&manifest)?["table_sources"].is_null());
    fs::remove_file(&blocker)?;
    assert!(crate::native::recover(&root)?);
    let published = crate::repository::file(&manifest)?;
    assert_eq!(published["table_sources"][0], info);
    let frame = read(&db, work, "p", "table-src-test", &RunControl::default())?;
    assert_eq!(frame.rows[0]["key"], "abc");
    forget(work, "p", &published)?;
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(&original)?, "key,value\nabc,2\n");
    Ok(())
}
