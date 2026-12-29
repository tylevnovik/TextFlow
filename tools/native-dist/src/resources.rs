//! Allow-list the teaching templates. Validate typed SQLite contents, independent
//! of the page layout used by the host's bundled SQLite version.
use super::*;
use flate2::read::GzDecoder;
use rusqlite::{Connection, OpenFlags, types::ValueRef};

const TABLES: [&str; 8] = [
    "schema_meta",
    "dictionary_sets",
    "dictionary_collections",
    "dictionary_tables",
    "artifacts",
    "corpus_documents",
    "result_tables",
    "dictionary_entries",
];

fn digest_tables(db: &Connection) -> Result<Value> {
    let mut result = json!({});
    for table in TABLES {
        let mut query = db.prepare(&format!("SELECT * FROM {table} ORDER BY 1"))?;
        let width = query.column_count();
        let mut rows = query.query([])?;
        let mut hash = Sha256::new();
        while let Some(row) = rows.next()? {
            for col in 0..width {
                let number;
                let (tag, bytes) = match row.get_ref(col)? {
                    ValueRef::Null => {
                        hash.update(b"N");
                        continue;
                    }
                    ValueRef::Blob(bytes) => (b'B', bytes),
                    ValueRef::Text(bytes) => (b'T', bytes),
                    ValueRef::Integer(n) => {
                        number = n.to_string();
                        (b'I', number.as_bytes())
                    }
                    ValueRef::Real(_) => bail!("Unexpected floating point cell in {table}"),
                };
                hash.update([tag]);
                hash.update(u32::try_from(bytes.len())?.to_le_bytes());
                hash.update(bytes);
            }
        }
        result[table] = hex(hash).into();
    }
    Ok(result)
}

fn validate_database(db: &Connection, expected: &Value, count: u64) -> Result<()> {
    let integrity: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    ensure!(
        integrity == "ok",
        "Teaching database failed integrity check: {integrity}"
    );
    let (actual, teaching): (i64, i64) = db.query_row(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE doc_id GLOB 'DEMO-*') FROM corpus_documents",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        actual == i64::try_from(count)? && actual == teaching && actual > 0,
        "Teaching example contains unexpected documents"
    );
    let found = digest_tables(db)?;
    for table in TABLES {
        ensure!(
            found[table] == expected[table],
            "Unexpected values in {table} (expected {}, found {})",
            expected[table],
            found[table]
        );
    }
    Ok(())
}

pub(super) fn check_restored(source: &Path, projects: &Path) -> Result<Value> {
    let expected = read_json(&source.join("teaching-checksums.json"))?;
    let mut observed = json!({});
    for entry in fs::read_dir(projects)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.path().extension().is_none_or(|e| e != "tfproj") {
            continue;
        }
        let dir = entry.path();
        ensure!(!dir.join("seed.db").exists(), "Seed file not consumed");
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid project name")?;
        let db =
            Connection::open_with_flags(dir.join("project.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let manifest = read_json(&dir.join("project.json"))?;
        validate_database(
            &db,
            &expected[name],
            manifest["document_count"]
                .as_u64()
                .context("No document count")?,
        )?;
        observed[name] = expected[name].clone();
    }
    ensure!(observed == expected, "Some teaching projects did not load");
    Ok(observed)
}

// Only reviewed synthetic input may accompany Studio. These are intentionally
// separate from the restored projects, so a new learner can practice importing.
fn coach_files(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let dir = root.join("coach");
    ensure!(dir.symlink_metadata()?.is_dir(), "Invalid practice folder");
    let approved = [
        (
            "short.csv",
            134,
            "907277bbac85f5a63a0fc61f3b62dd845867759a25526a5b955020d99bdc233e",
        ),
        (
            "transport.csv",
            2870,
            "0130af2deda87f584e6d14c10974b8021c84317413ead6ad4c3ab4bc7db4c013",
        ),
        (
            "patents.csv",
            2768,
            "023201a47f5ea5e6767942ab6c5615192bfb67ee3e9c10beff6b1ca19cd7ab86",
        ),
        (
            "institutions.csv",
            2870,
            "d3cd0e2e7d328cb3e875a381f3a7329e25a4fcd91e8ebf0857a681b04b947dd8",
        ),
    ];
    let files = file_list(&dir)?;
    ensure!(
        files == BTreeSet::from(approved.map(|(name, _, _)| PathBuf::from(name))),
        "Unexpected or missing practice CSV"
    );
    for (name, size, expected) in approved {
        let path = dir.join(name);
        ensure!(
            path.metadata()?.len() == size && digest(&path)? == expected,
            "Unreviewed practice CSV: {name}"
        );
        let source = fs::read_to_string(path)?;
        let mut lines = source.lines();
        let (header, count) = if name == "short.csv" {
            ("id,title,text", 3)
        } else {
            ("编号,标题,摘要,年份,机构", 18)
        };
        ensure!(
            lines.next() == Some(header) && lines.count() == count,
            "Expected {count} practice documents in {name}"
        );
    }
    Ok(files
        .into_iter()
        .map(|f| Path::new("coach").join(f))
        .collect())
}

pub(super) fn validate(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let catalog = read_json(&root.join("native-catalog.json"))?;
    let template = root.join("bundled_sample_workspace");
    let manifest = read_json(&template.join("bundled_workspace.json"))?;
    let index = read_json(&template.join("projects/workspace.json"))?;
    let expected = read_json(&root.join("teaching-checksums.json"))?;
    ensure!(
        catalog["product_version"] == VERSION
            && catalog["schema_version"] == "1.0"
            && catalog["profiles"].as_array().is_some_and(|p| p.len() == 7)
            && catalog["plugin_errors"] == json!([]),
        "Native catalog mismatch"
    );
    let mut types = BTreeSet::new();
    for node in catalog["node_definitions"]
        .as_array()
        .context("Missing definitions")?
    {
        let name = node["type"].as_str().context("Missing node type")?;
        ensure!(
            !name.is_empty() && types.insert(name),
            "Invalid or duplicate node {name}"
        );
    }
    ensure!(types.len() == 49, "Expected 49 base entries");
    ensure!(
        manifest["source_set"] == "generated-teaching"
            && manifest["seed_format"] == "sqlite-delta-v1"
            && manifest["builtin_samples_revision"].is_u64()
            && manifest["builtin_samples_revision"] == catalog["builtin_samples_revision"]
            && manifest["builtin_samples_revision"] == index["builtin_samples_revision"]
            && manifest["project_count"] == 3
            && expected.as_object().is_some_and(|v| v.len() == 3),
        "Inconsistent teaching template"
    );
    let projects = template.join("projects");
    let mut files: BTreeSet<PathBuf> = [
        "bundled_workspace.json",
        "projects/workspace.json",
        "blank/project.json",
        "blank/project.db.gz",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let blank = read_json(&template.join("blank/project.json"))?;
    ensure!(
        blank["document_count"] == 0 && blank["run_history"] == json!([]),
        "Blank project contains data"
    );
    let scratch = tempfile::tempdir()?;
    let base = scratch.path().join("template.db");
    let mut decoder = GzDecoder::new(fs::File::open(template.join("blank/project.db.gz"))?);
    io::copy(&mut decoder, &mut fs::File::create_new(&base)?)?;
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(&projects)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid seed directory")?;
        ensure!(
            name.ends_with(".tfproj") && expected[name].is_object(),
            "Unknown project directory: {name}"
        );
        let info = read_json(&path.join("project.json"))?;
        let count = info["document_count"]
            .as_u64()
            .context("Missing document count")?;
        ensure!(
            info["run_count"] == 0
                && info["run_history"] == json!([])
                && info["workflow_definitions"][0]["meta"]["execution_profile"] == "rust-v1",
            "Unexpected project state: {name}"
        );
        ids.insert(info["id"].as_str().context("Missing ID")?.to_owned());
        names.insert(info["name"].as_str().context("Missing name")?.to_owned());
        for file in [
            "project.json",
            "seed.db",
            "metadata/corpus_views.json",
            "metadata/import_template.json",
            "metadata/ingestion_specs.json",
        ] {
            if file.ends_with(".json") {
                read_json(&path.join(file))?;
            }
            files.insert(Path::new("projects").join(name).join(file));
        }
        let restored = scratch.path().join(format!("{}.db", ids.len()));
        fs::copy(&base, &restored)?;
        let db = Connection::open(&restored)?;
        db.execute_batch("PRAGMA trusted_schema=OFF;")?;
        // Work on a private copy. No side files may be written into versioned assets.
        let delta = scratch.path().join("delta.db");
        fs::copy(path.join("seed.db"), &delta)?;
        db.execute("ATTACH DATABASE ?1 AS seed", [to_utf8(&delta)?])?;
        let (originals,tables):(i64,i64)=db.query_row(
            "SELECT (SELECT count(*) FROM main.corpus_documents), (SELECT count(*) FROM seed.sqlite_schema WHERE type='table')",
            [],|r| Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(
            originals == 0 && tables == 3,
            "Invalid seed or blank project"
        );
        db.execute_batch(
            "BEGIN; DELETE FROM main.result_tables;
            INSERT INTO main.corpus_documents SELECT * FROM seed.corpus_documents;
            INSERT OR REPLACE INTO main.dictionary_entries SELECT * FROM seed.dictionary_entries;
            INSERT INTO main.result_tables SELECT * FROM seed.result_tables;
            COMMIT;",
        )?;
        validate_database(&db, &expected[name], count)
            .with_context(|| format!("Restoring {name}"))?;
    }
    ensure!(
        ids.len() == 3
            && names.len() == 3
            && ids
                == serde_json::from_value::<BTreeSet<String>>(index["recent_project_ids"].clone())?
            && names
                == serde_json::from_value::<BTreeSet<String>>(manifest["project_names"].clone())?
            && index["current_project_id"] == index["recent_project_ids"][0],
        "Project index does not match seed manifests"
    );
    let actual = file_list(&template)?;
    ensure!(
        actual == files,
        "Unexpected or missing teaching files: {:?}",
        actual.symmetric_difference(&files).collect::<Vec<_>>()
    );
    let mut approved = BTreeSet::from([PathBuf::from("native-catalog.json")]);
    approved.extend(coach_files(root)?);
    approved.extend(
        files
            .into_iter()
            .map(|path| Path::new("bundled_sample_workspace").join(path)),
    );
    Ok(approved)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn digests_distinguish_types_and_use_primary_order() -> Result<()> {
        let db = Connection::open_in_memory()?;
        for table in TABLES {
            db.execute_batch(&format!("CREATE TABLE {table}(id INTEGER PRIMARY KEY, value); INSERT INTO {table} VALUES (3,'one'),(1,2);"))?;
        }
        let before = digest_tables(&db)?;
        db.execute_batch(
            "DELETE FROM schema_meta; INSERT INTO schema_meta VALUES (1,2),(3,'one');",
        )?;
        assert_eq!(before, digest_tables(&db)?);
        db.execute_batch("UPDATE schema_meta SET value='2' WHERE id=1;")?;
        assert_ne!(before, digest_tables(&db)?);
        Ok(())
    }

    #[test]
    fn checked_in_teaching_resources_are_complete() -> Result<()> {
        let root = crate::workspace::current_root()?.join("resources");
        let approved = validate(&root)?;
        assert_eq!(approved.len(), 24);
        assert!(approved.contains(Path::new("coach/short.csv")));
        assert!(!approved.contains(Path::new("teaching-checksums.json")));
        Ok(())
    }

    #[test]
    fn practice_materials_reject_extra_and_modified_sources() -> Result<()> {
        let root = crate::workspace::current_root()?.join("resources");
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("coach");
        fs::create_dir(&dir)?;
        for rel in coach_files(&root)? {
            fs::copy(root.join(&rel), tmp.path().join(rel))?;
        }
        assert_eq!(coach_files(tmp.path())?.len(), 4);
        let private = dir.join("other.csv");
        fs::write(&private, "unexpected")?;
        assert!(coach_files(tmp.path()).is_err());
        fs::remove_file(private)?;
        let path = dir.join("transport.csv");
        let text = fs::read_to_string(&path)?.replace("T01", "X01");
        fs::write(path, text)?;
        assert!(coach_files(tmp.path()).is_err());
        Ok(())
    }
}
