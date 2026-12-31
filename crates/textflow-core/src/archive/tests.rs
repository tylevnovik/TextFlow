use super::*;
use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use std::io::Write;

fn gzip(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = GzEncoder::new(Vec::new(), Compression::fast());
    out.write_all(raw)?;
    Ok(out.finish()?)
}

fn fixture() -> Result<(Connection, Value, Vec<u8>, Vec<u8>)> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE artifacts(artifact_id TEXT PRIMARY KEY,run_id TEXT,node_id TEXT,
            kind TEXT,row_count INTEGER,payload_json_gz BLOB);
         CREATE TABLE workflow_origins(artifact_id TEXT PRIMARY KEY,run_id TEXT,payload_gz BLOB);",
    )?;
    let mut a = json!({"artifact_id":"a","run_id":"run","node_id":"owner",
        "result_key":"key","kind":"table","row_count":1,"has_origins":true});
    let blob = gzip(br#"[{"v":1}]"#)?;
    let links = gzip(br#"[["input"],[[[0,0]]]]"#)?;
    db.execute(
        "INSERT INTO artifacts VALUES('a','run','owner','table',1,?1)",
        [&blob],
    )?;
    db.execute(
        "INSERT INTO workflow_origins VALUES('a','run',?1)",
        [&links],
    )?;
    seal(&mut a, &blob, r#"[{"v":1}]"#, Some(&links))?;
    let run = json!({"run_id":"run","artifacts":[a],"execution_plan":{
        "analysis_outputs":{"key":{"node_id":"owner"}}}});
    Ok((db, run, blob, links))
}

#[test]
fn decoded_rows_enforce_both_sizes_and_the_frozen_output() -> Result<()> {
    let (db, mut run, blob, _) = fixture()?;
    let table = TableRef::find(&run, "key")?;
    assert!(table.matches_output("run", "owner", "key", 1));
    assert!(!table.matches_output("run", "owner", "key__2", 1));
    assert!(!table.matches_output("run", "other", "key", 1));
    assert!(!table.matches_output("old", "owner", "key", 1));
    assert!(!table.matches_output("run", "owner", "key", 2));
    assert_eq!(
        table.bounded_rows(&db, 1, blob.len())?,
        vec![json!({"v":1})]
    );
    assert!(table.bounded_rows(&db, 0, blob.len()).is_err());
    assert!(table.bounded_rows(&db, 1, blob.len() - 1).is_err());
    let text = serde_json::to_vec(&json!([{"s":"a".repeat(2048)}]))?;
    let bytes = gzip(&text)?;
    db.execute("UPDATE artifacts SET payload_json_gz=?1", [&bytes])?;
    let record = &mut run["artifacts"][0];
    record
        .as_object_mut()
        .unwrap()
        .remove("table_binding_sha256");
    record
        .as_object_mut()
        .unwrap()
        .remove("origins_binding_sha256");
    record
        .as_object_mut()
        .unwrap()
        .remove("preview_binding_sha256");
    seal(record, &bytes, "[]", Some(&[]))?;
    let large = TableRef::find(&run, "key")?;
    assert!(large.bounded_rows(&db, 1, text.len() - 1).is_err());
    assert_eq!(large.bounded_rows(&db, 1, text.len())?.len(), 1);
    Ok(())
}

#[test]
fn reject_crossed_equal_length_tables_and_origins_before_decoding() -> Result<()> {
    let (db, run, blob, links) = fixture()?;
    let table = TableRef::find(&run, "key")?;
    let limit = blob.len();
    assert_eq!(table.read(&db, Some(1), Some(limit))?, (1, blob));
    assert_eq!(table.read_origins(&db, links.len())?, links);
    assert!(table.current(&db)?);
    assert!(table.read(&db, Some(0), None).is_err());
    assert!(table.read(&db, None, Some(limit - 1)).is_err());
    assert!(table.read_origins(&db, links.len() - 1).is_err());
    // Matching owner and count are insufficient for two ports of one node.
    let mut other = run.clone();
    other["artifacts"][0]["result_key"] = "other".into();
    let different_port = TableRef::find(&other, "other")?;
    different_port.verify(&db)?;
    assert!(different_port.read(&db, None, None).is_err());
    assert!(different_port.read_origins(&db, links.len()).is_err());

    let switched = gzip(br#"[{"v":2}]"#)?;
    assert_eq!(switched.len(), limit);
    db.execute("UPDATE artifacts SET payload_json_gz=?1", [&switched])?;
    table.verify(&db)?; // planning checks metadata without fetching rows
    assert!(table.current(&db).is_err());
    assert!(table.read(&db, None, None).is_err());
    let other = gzip(br#"[["input"],[[[0,1]]]]"#)?;
    db.execute("UPDATE workflow_origins SET payload_gz=?1", [&other])?;
    assert!(table.read_origins(&db, links.len()).is_err());
    Ok(())
}

#[test]
fn reject_wrong_owners_counts_kinds_and_ambiguous_labels() -> Result<()> {
    let (db, run, _, _) = fixture()?;
    for (k, v) in [
        ("artifact_id", json!("missing")),
        ("node_id", json!("other")),
        ("row_count", json!(2)),
        ("run_id", json!("other")),
        ("kind", json!("export")),
        ("node_id", Value::Null),
        ("row_count", json!(-1)),
        ("preview_binding_sha256", json!("invalid")),
        ("table_binding_sha256", json!("invalid")),
        ("origins_binding_sha256", Value::Null),
    ] {
        let mut wrong = run.clone();
        wrong["artifacts"][0][k] = v;
        assert!(
            TableRef::find(&wrong, "key")
                .and_then(|t| t.verify(&db))
                .is_err(),
            "{k}"
        );
    }
    let mut repeated = run.clone();
    repeated["artifacts"]
        .as_array_mut()
        .unwrap()
        .push(run["artifacts"][0].clone());
    assert!(TableRef::find(&repeated, "key").is_err());
    let table = TableRef::find(&run, "key")?;
    db.execute("UPDATE artifacts SET node_id='other'", [])?;
    assert!(table.verify(&db).is_err());
    assert!(table.read(&db, None, None).is_err());
    assert!(table.read_origins(&db, 1000).is_err());
    Ok(())
}

#[test]
fn legacy_records_retain_their_own_limits_and_available_identity() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE artifacts(artifact_id TEXT,run_id TEXT,
        kind TEXT,row_count INTEGER,payload_json_gz BLOB);",
    )?;
    let old =
        json!({"run_id":"r","artifacts":[{"kind":"table","artifact_id":"a","result_key":"k"}]});
    let bytes = gzip(b"[]")?;
    db.execute(
        "INSERT INTO artifacts VALUES('a','r','table',0,?1)",
        [&bytes],
    )?;
    let table = TableRef::find(&old, "k")?;
    assert_eq!(table.read(&db, Some(0), None)?, (0, bytes));
    assert!(!table.current(&db)?);
    db.execute("UPDATE artifacts SET run_id='other'", [])?;
    assert!(table.read(&db, None, None).is_err());
    assert!(old["artifacts"][0].get("table_binding_sha256").is_none());
    Ok(())
}

/// Paired smoke measurement of the additional binding check only. Include
/// the ordinary SQLite copy but exclude decompression and downstream work.
#[test]
#[ignore = "manual archive binding cost probe"]
fn measure_archive_binding() -> Result<()> {
    use std::{hint::black_box, time::Instant};
    let (db, run, _, _) = fixture()?;
    let mut old = run["artifacts"][0].clone();
    old["has_origins"] = false.into();
    for name in [
        "table_binding_sha256",
        "origins_binding_sha256",
        "preview_binding_sha256",
    ] {
        old.as_object_mut().unwrap().remove(name);
    }
    // Compress a real JSON row stream that is much larger than the preview.
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(b"[")?;
    let n = 250_000;
    for i in 0..n {
        if i > 0 {
            encoder.write_all(b",")?;
        }
        serde_json::to_writer(&mut encoder, &json!({"i":i,"count":(i as u64*1009)%104729}))?;
    }
    encoder.write_all(b"]")?;
    let bytes = encoder.finish()?;
    old["row_count"] = n.into();
    db.execute(
        "UPDATE artifacts SET row_count=?1,payload_json_gz=?2",
        params![n, bytes],
    )?;
    let mut current = old.clone();
    seal(&mut current, &bytes, "[]", None)?;
    let tables = [
        TableRef::from_record(&run, &old)?,
        TableRef::from_record(&run, &current)?,
    ];
    let mut samples = [vec![], vec![]];
    for i in 0..18 {
        for index in [i % 2, 1 - i % 2] {
            let start = Instant::now();
            let (_, loaded) = tables[index].read(&db, None, None)?;
            let elapsed = start.elapsed().as_micros();
            assert_eq!(black_box(loaded), bytes);
            if i > 0 {
                samples[index].push(elapsed);
            }
        }
    }
    for values in &mut samples {
        values.sort_unstable();
    }
    eprintln!(
        "archive,rows={n},bytes={},pairs=17,median_legacy_us={},median_verified_us={}",
        bytes.len(),
        samples[0][8],
        samples[1][8]
    );
    Ok(())
}
