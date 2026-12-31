use super::*;
use textflow_core::workflow::Target;
fn request(c: &Case, key: &str, i: usize) -> Value {
    let run = c.last();
    let a = rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == key)
        .unwrap();
    json!({"project_id":c.pid,"run_id":run["run_id"],"result_key":key,"artifact_id":a["artifact_id"],"mode":"versions","index":i})
}
#[test]
fn verify_real_historical_text_after_an_edit_and_pin_exact_versions() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let g = c.ws.workflow().unwrap().clone();
    let filter = g
        .nodes
        .iter()
        .find(|n| n.node_type == "filter_terms")
        .unwrap();
    c.g = g.for_targets(&[Target::new(filter, "filtered_token_corpus")])?;
    c.run()?;
    let original = c.stored("filtered_documents")?;
    let i = original.len() - 1;
    let doc = &original[i]["doc_id"];
    let mut p = request(&c, "filtered_documents", i);
    let check = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    let v = &check["review"];
    assert_eq!(rows(&v["pairs"]).len(), 5);
    assert_eq!(v["scope"]["doc_id"], *doc);
    assert_eq!(v["scope"]["total"], original.len());
    assert_eq!(
        v["pairs"][4]["new_count"],
        rows(&original[i]["filtered_tokens"]).len()
    );
    assert!(check["rows"].is_null());
    assert!(c.session.execute(PinEvidence, &p, |_| {}).is_err());
    c.session.execute(
        UpdateCorpusDocument,
        &json!({"project_id":c.pid,"document":{"doc_id":doc,"title":"edited","raw_text":"edited"}}),
        |_| {},
    )?;
    c.open()?;
    let again = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert!(v == &again["review"]);
    p["sha256"] = check["sha256"].clone();
    let mut jump = p.clone();
    jump["jump"] = json!({"by":"before","phase":"clean","at":5});
    let shown = c.session.execute(TraceEvidence, &jump, |_| {})?.value;
    assert_eq!(shown["review"]["pairs"][0]["before"]["first"], 5);
    assert_eq!(shown["sha256"], check["sha256"]);
    assert_eq!(shown["query"], check["query"]);
    jump["jump"]["phase"] = json!("unavailable");
    assert!(c.session.execute(TraceEvidence, &jump, |_| {}).is_err());
    jump["jump"]["phase"] = json!("clean");
    jump["sha256"] = json!("stale");
    assert!(c.session.execute(TraceEvidence, &jump, |_| {}).is_err());
    let fixed = c.session.execute(PinEvidence, &p, |_| {})?.value;
    assert_eq!(fixed["source"]["snapshot_bytes"], check["snapshot_bytes"]);
    c.open()?;
    c.g = Workflow::default();
    let input = c.node("table_input", json!({"artifact_id":fixed["source"]["id"]}));
    let save = c.node("save_csv", json!({}));
    c.wire(&input, &save)?;
    c.run()?;
    let rows = c.stored("source_rows")?;
    assert_ne!(rows[0]["raw_text"], "edited");
    let archived: Value = serde_json::from_str(field(&rows[0], "filtered_tokens"))?;
    assert_eq!(archived, original[i]["filtered_tokens"]);
    assert!(field(&rows[0], "change_ranges").contains("normalize"));
    // Alter only our isolated fixture. Same output is insufficient when
    // processing settings or corpus bytes do not match their run receipt.
    let path =
        c.ws.active_summary()
            .unwrap()
            .path
            .join("runs")
            .join(field(&p, "run_id"))
            .join("request.json.gz");
    let mut q = textflow_compute::exchange::load(&path)?;
    q.options.preview_stages = !q.options.preview_stages;
    let mut out =
        flate2::write::GzEncoder::new(std::fs::File::create(path)?, flate2::Compression::fast());
    serde_json::to_writer(&mut out, &q)?;
    out.finish()?;
    let e = c.session.execute(TraceEvidence, &p, |_| {}).err().unwrap();
    assert!(e.to_string().contains("摘要"), "{e:#}");
    Ok(())
}
#[test]
fn selected_text_only_does_not_tokenize_or_substitute_other_artifacts() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let g = c.ws.workflow().unwrap().clone();
    let n = g
        .nodes
        .iter()
        .find(|n| n.node_type == "normalize_text")
        .unwrap();
    c.g = g.for_targets(&[Target::new(n, "normalized_corpus")])?;
    c.run()?;
    let mut p = request(&c, "text_documents", 0);
    let check = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(check["review"]["scope"]["has_tokens"], false);
    assert_eq!(rows(&check["review"]["pairs"]).len(), 2);
    p["indices"] = json!([0, 1]);
    assert!(c.session.execute(TraceEvidence, &p, |_| {}).is_err());
    Ok(())
}

#[test]
fn two_paths_use_different_frequency_populations_and_reject_a_mismatched_final_stream() -> Result<()>
{
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let input = c.node("corpus_input", json!({}));
    for min_df in [1, 5] {
        let tok = c.node("tokenize", json!({"enable_ngrams":min_df==5}));
        let filter = c.node(
            "filter_terms",
            json!({"min_token_length":2,"min_document_frequency":min_df}),
        );
        let f = c.node("frequency_statistics", json!({}));
        c.edge(&input, "corpus", &tok, "corpus_in")?;
        c.edge(&tok, "token_corpus", &filter, "token_corpus_in")?;
        c.edge(&filter, "filtered_token_corpus", &f, "token_corpus_in")?;
    }
    c.run()?;
    let mut seen = vec![];
    let mut queries = vec![];
    for (i, key) in ["filtered_documents", "filtered_documents__2"]
        .iter()
        .enumerate()
    {
        let table = c.stored(key)?;
        let p = request(&c, key, 1);
        let out = c.session.execute(TraceEvidence, &p, |_| {})?.value;
        let scope = &out["review"]["scope"];
        assert_eq!(scope["route"], i + 1);
        assert_eq!(scope["doc_id"], table[1]["doc_id"]);
        assert_eq!(
            out["review"]["pairs"][4]["new_count"],
            rows(&table[1]["filtered_tokens"]).len()
        );
        if scope["filter"]["min_df"] == 5 {
            assert_eq!(scope["global_filter"], true);
            assert_eq!(scope["ngrams"], true);
            assert!(scope["removed"]["min_df"].as_u64().is_some_and(|n| n > 0));
        }
        seen.push(scope["filter"]["min_df"].as_u64().unwrap());
        queries.push(p);
    }
    seen.sort();
    assert_eq!(seen, [1, 5]);
    let mut data = c.stored("filtered_documents")?;
    data[1]["filtered_tokens"] = json!(["different"]);
    let mut stream = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    serde_json::to_writer(&mut stream, &data)?;
    let db = rusqlite::Connection::open(c.ws.active_summary().unwrap().path.join("project.db"))?;
    db.execute(
        "UPDATE artifacts SET payload_json_gz=?1 WHERE artifact_id=?2",
        rusqlite::params![stream.finish()?, field(&queries[0], "artifact_id")],
    )?;
    drop(db);
    let err = c
        .session
        .execute(TraceEvidence, &queries[0], |_| {})
        .err()
        .unwrap();
    assert!(err.to_string().contains("归档表内容校验失败"), "{err:#}");
    // Emulate a pre-digest archive in this test's isolated project. Old
    // requests must still detect a changed stream by replaying the tokens.
    let manifest = c.ws.active_summary().unwrap().path.join("project.json");
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&manifest)?)?;
    let run = legacy["run_history"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    let entry = run["artifacts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["artifact_id"] == queries[0]["artifact_id"])
        .unwrap();
    assert!(
        entry
            .as_object_mut()
            .unwrap()
            .remove("table_binding_sha256")
            .is_some()
    );
    std::fs::write(&manifest, serde_json::to_vec(&legacy)?)?;
    let err = c
        .session
        .execute(TraceEvidence, &queries[0], |_| {})
        .err()
        .unwrap();
    assert!(err.to_string().contains("复算词序与归档不同"), "{err:#}");
    exec_other(&mut c, &queries[1])?;
    Ok(())
}
fn exec_other(c: &mut Case, p: &Value) -> Result<()> {
    let good = c.session.execute(TraceEvidence, p, |_| {})?;
    assert!(good.value["review"]["pairs"].is_array());
    Ok(())
}

#[test]
fn repeated_and_batch_lookup_validate_the_published_snapshot_after_incremental_reuse() -> Result<()>
{
    use sha2::{Digest, Sha256};
    use std::{fmt::Write, fs, time::Instant};
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let start = Instant::now();
    c.run()?;
    let first = start.elapsed();
    let first_run = c.last()["run_id"].clone();
    let start = Instant::now();
    c.run()?;
    let second = start.elapsed();
    let run = c.last();
    assert_ne!(run["run_id"], first_run);
    assert!(
        run["execution_plan"]["result_reuse_source"] == first_run
            || run["execution_plan"]["analysis_reuse_source"] == first_run
            || rows(&run["node_runs"])
                .iter()
                .any(|n| n["reuse_source"] == first_run)
    );
    let stream = rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "filtered_documents")
        .unwrap();
    let artifact = field(stream, "artifact_id").to_owned();
    let path =
        c.ws.active_summary()
            .unwrap()
            .path
            .join("runs")
            .join(field(run, "run_id"))
            .join("corpus_snapshot.json");
    let original = fs::read(&path)?;
    let mut digest = String::new();
    for byte in Sha256::digest(&original) {
        write!(&mut digest, "{byte:02x}")?;
    }
    assert_eq!(run["execution_plan"]["corpus_sha256"], digest);
    let term = c.stored("frequency_table")?[0]["term"].clone();
    let query = json!({"project_id":c.pid, "run_id":run["run_id"], "result_key":"frequency_table",
      "index":0,"target":{"term":term}});
    let batch = json!({"project_id":c.pid,"run_id":run["run_id"],"result_key":"frequency_table",
      "indices":[0,1,2,3,4,5,6,7]});
    let direct = json!({"project_id":c.pid,"run_id":run["run_id"],"result_key":"filtered_documents","index":0});
    let mut timings = [0; 8];
    for elapsed in &mut timings {
        let start = Instant::now();
        let data = c
            .session
            .execute(Concordance, &query, |_| {})?
            .concordance
            .unwrap();
        *elapsed = start.elapsed().as_micros();
        assert_eq!(data.occurrences, 112);
        assert_eq!(data.documents.len(), 110);
    }
    timings[1..].sort_unstable();
    let start = Instant::now();
    let hits = c.session.execute(TraceEvidence, &batch, |_| {})?.value;
    let batch_elapsed = start.elapsed();
    assert!(hits["occurrences"].as_u64().unwrap() > 112);
    let downstream = json!({"project_id":c.pid,"run_id":query["run_id"],"mode":"downstream",
        "doc_id":hits["rows"][0]["doc_id"]});
    eprintln!(
        "NTRS snapshot bytes={}, run={first:?}, incremental={second:?}, lookup_us={}, warm_median_us={}, batch_8={batch_elapsed:?}",
        original.len(),
        timings[0],
        timings[4]
    );

    // A warm projection must not hide an externally changed token BLOB,
    // even if its manifest, producer, row count and byte length still match.
    {
        let db =
            rusqlite::Connection::open(c.ws.active_summary().unwrap().path.join("project.db"))?;
        let data: Vec<u8> = db.query_row(
            "SELECT payload_json_gz FROM artifacts WHERE artifact_id=?1",
            [&artifact],
            |row| row.get(0),
        )?;
        db.execute("UPDATE artifacts SET payload_json_gz=zeroblob(length(payload_json_gz)) WHERE artifact_id=?1", [&artifact])?;
        let err = c
            .session
            .execute(Concordance, &query, |_| {})
            .err()
            .context("accepted changed tokens")?;
        assert!(format!("{err:#}").contains("归档表内容校验失败"), "{err:#}");
        db.execute(
            "UPDATE artifacts SET payload_json_gz=?2 WHERE artifact_id=?1",
            rusqlite::params![artifact, data],
        )?;
    }
    c.session.execute(Concordance, &query, |_| {})?;

    // Simulate a restored file with the same length and time but a different
    // valid document. A live cache must also observe this replacement.
    let before = path.metadata()?.modified()?;
    let backup = path.with_extension("backup");
    let replacement = path.with_extension("replacement");
    fs::copy(&path, &backup)?;
    let prefix = br#""raw_text":""#;
    let mut edited = original.clone();
    let start = edited
        .windows(prefix.len())
        .position(|w| w == prefix)
        .unwrap()
        + prefix.len();
    let byte = edited[start..]
        .iter_mut()
        .find(|b| b.is_ascii_alphabetic())
        .unwrap();
    *byte = if *byte == b'Z' { b'Y' } else { b'Z' };
    assert!(serde_json::from_slice::<Value>(&edited).is_ok());
    fs::write(&replacement, &edited)?;
    fs::File::options()
        .write(true)
        .open(&replacement)?
        .set_modified(before)?;
    fs::rename(&replacement, &path)?;
    assert_eq!(path.metadata()?.modified()?, before);
    assert_eq!(path.metadata()?.len(), original.len() as u64);
    for (action, p) in [
        (Concordance, &query),
        (TraceEvidence, &batch),
        (TraceEvidence, &direct),
        (TraceEvidence, &downstream),
    ] {
        let err = c
            .session
            .execute(action, p, |_| {})
            .err()
            .context("accepted a changed snapshot")?;
        assert!(
            format!("{err:#}").contains("原文快照内容校验失败"),
            "{err:#}"
        );
    }
    fs::rename(backup, &path)?;
    c.session.execute(Concordance, &query, |_| {})?;
    c.open()?;
    // Project switches release ownership of the previous snapshot.
    fs::File::options().write(true).open(&path)?;
    Ok(())
}
