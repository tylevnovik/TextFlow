use super::*;
use crate::native::table_source::sha;
use serde_json::json;
use std::{fs, io::Write};

const ORIGINAL: &[u8] = br#"[{"doc_id":"a","raw_text":"first"}]"#;
const OTHER: &[u8] = br#"[{"doc_id":"a","raw_text":"other"}]"#;

fn fixture() -> Result<(tempfile::TempDir, Value, Snapshot)> {
    let temp = tempfile::tempdir()?;
    let run = json!({"run_id":"original","execution_plan":{"corpus_sha256":sha(ORIGINAL)}});
    fs::create_dir_all(temp.path().join("runs/original"))?;
    let snapshot = Snapshot::for_run(temp.path(), &run)?;
    fs::write(&snapshot.path, ORIGINAL)?;
    Ok((temp, run, snapshot))
}

#[test]
fn checked_reader_detects_in_place_edits_without_file_protection() -> Result<()> {
    let (temp, _, snapshot) = fixture()?;
    let path = &snapshot.path;
    let before = path.metadata()?.modified()?;
    // An existing writable handle prevents Windows from excluding writers.
    let mut writer = File::options().write(true).open(path)?;
    let (bytes, receipt) = snapshot.load()?;
    assert_eq!(bytes, ORIGINAL);
    #[cfg(windows)]
    assert!(receipt.protected.is_none());
    assert!(snapshot.current(&receipt)?);
    writer.write_all(OTHER)?;
    writer.set_modified(before)?;
    drop(writer);
    assert_eq!(path.metadata()?.len(), ORIGINAL.len() as u64);
    assert_eq!(path.metadata()?.modified()?, before);
    assert!(snapshot.current(&receipt).is_err());
    assert!(snapshot.load().is_err());
    assert!(
        snapshot
            .scan(|file| Ok(serde_json::from_reader::<_, Value>(file)?))
            .is_err()
    );
    temp.close()?;
    Ok(())
}

#[test]
fn unbound_legacy_snapshots_are_never_promoted_to_verified_data() -> Result<()> {
    let (temp, mut run, current) = fixture()?;
    run["execution_plan"]["corpus_sha256"] = Value::Null;
    assert!(Snapshot::for_run(temp.path(), &run).is_err());
    run["execution_plan"]
        .as_object_mut()
        .unwrap()
        .remove("corpus_sha256");
    let old = Snapshot::for_run(temp.path(), &run)?;
    assert!(current != old);
    let (_, receipt) = old.load()?;
    fs::write(&old.path, OTHER)?;
    assert!(!old.current(&receipt)?);
    assert_eq!(old.load()?.0, OTHER);
    assert!(current.load().is_err());
    assert!(run["execution_plan"].get("corpus_sha256").is_none());
    temp.close()?;
    Ok(())
}

#[cfg(windows)]
#[test]
fn protected_reads_allow_copy_and_deletion_and_drop_releases_the_writer() -> Result<()> {
    let (temp, _, snapshot) = fixture()?;
    let path = &snapshot.path;
    let (_, receipt) = snapshot.load()?;
    assert!(receipt.protected.is_some());
    assert!(snapshot.current(&receipt)?);
    assert!(File::options().write(true).open(path).is_err());
    fs::copy(path, path.with_extension("backup"))?;
    drop(receipt);
    File::options().write(true).open(path)?;
    let (_, during_delete) = snapshot.load()?;
    fs::remove_file(path)?;
    assert!(snapshot.current(&during_delete).is_err());
    drop(during_delete);
    temp.close()?;
    Ok(())
}

#[test]
fn digest_tracks_only_bytes_actually_transferred() -> Result<()> {
    let mut short = [0; 3];
    let mut out = DigestIo::new(short.as_mut_slice());
    assert_eq!(out.write(b"abcdef")?, 3);
    assert_eq!(hex(out.finish()), sha(b"abc"));
    let mut input = DigestIo::new(short.as_slice());
    let mut oversized = [0; 15];
    assert_eq!(input.read(&mut oversized)?, 3);
    assert_eq!(hex(input.finish()), sha(b"abc"));
    Ok(())
}
