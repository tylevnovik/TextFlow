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

/// Alternate the same file and input to separate digest work from disk,
/// parsing and compute. Times cover buffered writes through flush, with
/// neither fsync nor serialization. The warm check omits projection work.
#[test]
#[ignore = "manual corpus binding cost probe"]
fn measure_corpus_binding() -> Result<()> {
    use std::{io::BufWriter, time::Instant};
    let (_temp, _, mut snapshot) = fixture()?;
    let mut input = vec![b'x'; 16 << 20];
    let header = br#"[{"doc_id":"a","raw_text":""#;
    input[..header.len()].copy_from_slice(header);
    input
        .last_chunk_mut::<3>()
        .unwrap()
        .copy_from_slice(br#""}]"#);
    let digest = sha(&input);
    let write = |target: &mut dyn Write| -> Result<()> {
        let mut out = BufWriter::with_capacity(65536, target);
        for part in input.chunks(1024) {
            out.write_all(part)?;
        }
        out.flush()?;
        Ok(())
    };
    let mut timings: [Vec<u128>; 6] = Default::default();
    for i in 0..12 {
        for mode in [i % 2, 1 - i % 2] {
            snapshot.expected = (mode == 1).then(|| digest.clone());
            let mut file = File::create(&snapshot.path)?;
            let start = Instant::now();
            if mode == 1 {
                let mut hashed = DigestIo::new(&mut file);
                write(&mut hashed)?;
                assert_eq!(hex(hashed.finish()), digest);
            } else {
                write(&mut file)?;
            }
            let written = start.elapsed();
            drop(file);
            let start = Instant::now();
            let (loaded, receipt) = snapshot.load()?;
            let read = start.elapsed();
            assert_eq!(loaded, input);
            drop(loaded);
            if i == 0 {
                continue;
            }
            timings[mode].push(written.as_micros());
            timings[mode + 2].push(read.as_micros());
            if mode == 1 {
                let start = Instant::now();
                assert!(snapshot.current(&receipt)?);
                timings[4].push(start.elapsed().as_micros());
                let start = Instant::now();
                assert!(snapshot.current(&Receipt::default())?);
                timings[5].push(start.elapsed().as_micros());
            }
        }
    }
    let medians = timings.map(|mut samples| {
        samples.sort_unstable();
        samples[samples.len() / 2]
    });
    eprintln!(
        "corpus,bytes={},pairs=11,median_us[write,write_bound,read,read_bound,warm,fallback]={medians:?}",
        input.len()
    );
    Ok(())
}
