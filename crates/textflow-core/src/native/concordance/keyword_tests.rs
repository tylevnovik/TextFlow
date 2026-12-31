use super::*;
use flate2::{Compression, write::GzEncoder};
use serde_json::json;

fn query(key: &str, row: Value, samples: &[(&str, &str, &[&str])]) -> Result<Concordance> {
    let mut basis = Basis::default();
    basis.key.push_str(key);
    let documents = samples
        .iter()
        .map(|&(id, text, _)| Document {
            doc_id: id.into(),
            raw_text: Some(text.into()),
            ..Default::default()
        })
        .collect();
    let data = samples.iter().map(|&(id, _, tokens)| {
        (
            id,
            tokens.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
    });
    collect(
        Target::for_row(key, &row).unwrap(),
        None,
        documents,
        &basis,
        data,
    )
}

fn marked(doc: &Passage, i: usize) -> String {
    let excerpt = doc.snippet(i, None, 100);
    excerpt.text[excerpt.highlights[0].0.clone()].into()
}

#[test]
fn keyword_phrase_uses_the_document_and_each_hits_actual_width() -> Result<()> {
    let result = query(
        "keyword_result__2",
        json!({"keyword":"sOLar    EnERgy","scope":"doc","doc_id":"a"}),
        &[
            (
                "a",
                "Solar  \tENERGY and solar energy. Solar,\nenergy",
                &["Solar", "ENERGY", "solar energy", "Solar", "energy"],
            ),
            ("b", "Solar energy", &["solar", "energy"]),
        ],
    )?;
    assert_eq!(result.occurrences, 2);
    assert_eq!(result.documents.len(), 1);
    let doc = &result.documents[0];
    assert_eq!(doc.id, "a");
    assert_eq!(doc.positions, [0, 2]);
    assert_eq!((doc.hit_end(0), doc.hit_end(2)), (2, 3));
    assert_eq!(marked(doc, 0), "Solar   ENERGY");
    assert_eq!(marked(doc, 1), "solar energy");
    Ok(())
}

#[test]
fn project_phrases_respect_filtered_gaps_and_frequency_is_still_exact() -> Result<()> {
    let samples: &[(&str, &str, &[&str])] = &[
        (
            "a",
            "稀土永磁。稀土 的 永磁。稀土永磁。稀土永磁",
            &["稀土", "永磁", "稀土", "永磁", "稀土永磁", "稀土", "永磁"],
        ),
        ("b", "稀土永磁", &["稀土", "永磁"]),
        ("c", "稀土。永磁", &["稀土", "永磁"]),
    ];
    let result = query(
        "keyword_result",
        json!({"keyword":"稀土永磁","scope":"project"}),
        samples,
    )?;
    assert_eq!(result.occurrences, 4);
    assert_eq!(result.documents.len(), 2);
    let doc = &result.documents[0];
    assert_eq!(doc.positions, [0, 4, 5]);
    assert_eq!([doc.hit_end(0), doc.hit_end(4), doc.hit_end(5)], [2, 5, 7]);
    assert_eq!(result.documents[1].id, "b");
    let exact = query("frequency_table__2", json!({"term":"稀土永磁"}), samples)?;
    assert_eq!(exact.occurrences, 1);
    assert_eq!(exact.documents[0].positions, [4]);
    Ok(())
}

#[test]
fn semantic_keywords_resolve_parent_documents_and_keep_script_spacing() -> Result<()> {
    let key = "semantic_keywords__3";
    assert!(Target::for_row(key, &json!({"term":"AI 芯片性能"})).is_none());
    let result = query(
        key,
        json!({"term":"AI 芯片性能","doc_id":"b","unit_id":"b_1"}),
        &[
            ("a", "AI 芯片性能", &["AI", "芯片性能"]),
            (
                "b",
                "AI 芯片性能。AI芯片性能",
                &["AI", "芯片", "性能", "AI", "芯片", "性能"],
            ),
        ],
    )?;
    assert_eq!(result.occurrences, 2);
    let doc = &result.documents[0];
    assert_eq!(doc.id, "b");
    assert_eq!(doc.hit_end(0), 3);
    assert_eq!(marked(doc, 0), "AI 芯片性能");
    assert_eq!(marked(doc, 1), "AI芯片性能");
    let four = query(
        key,
        json!({"term":"deep neural ranking model","doc_id":"d"}),
        &[(
            "d",
            "Deep neural ranking model",
            &["Deep", "neural", "ranking", "model"],
        )],
    )?;
    assert_eq!(four.documents[0].hit_end(0), 4);
    Ok(())
}

#[test]
fn raw_text_cannot_create_hits_or_join_filtered_words() -> Result<()> {
    for text in [
        "cart energy",
        "art. energy",
        "art and energy",
        "art\nenergy",
        "art，energy",
    ] {
        let result = query(
            "keyword_result",
            json!({"keyword":"art energy"}),
            &[("a", text, &["art", "energy"])],
        )?;
        assert_eq!(result.occurrences, 0, "{text}");
    }
    let result = query(
        "keyword_result",
        json!({"keyword":"art"}),
        &[
            ("a", "cart Art", &["cart", "Art"]),
            ("b", "cart art", &["cart"]),
        ],
    )?;
    assert_eq!(result.occurrences, 1);
    assert_eq!(marked(&result.documents[0], 0), "Art");
    Ok(())
}

#[test]
fn a_protected_phrase_stays_intact_and_has_a_legacy_alias() -> Result<()> {
    let samples: &[(&str, &str, &[&str])] = &[(
        "a",
        "Solar Energy. Solar Energy",
        &["Solar_Energy", "Solar", "Energy"],
    )];
    let protected = query("keyword_result", json!({"keyword":"solar_energy"}), samples)?;
    assert_eq!(protected.documents[0].positions, [0]);
    assert_eq!(protected.documents[0].hit_end(0), 1);
    assert_eq!(marked(&protected.documents[0], 0), "Solar Energy");
    let legacy = query("keyword_result", json!({"keyword":"solar energy"}), samples)?;
    assert_eq!(legacy.documents[0].positions, [0, 1]);
    let guarded = query(
        "keyword_result",
        json!({"keyword":"solar_energy"}),
        &[(
            "a",
            "pre_solar_energy solar_energy_post Solar Energy",
            &["pre_solar_energy", "solar_energy_post", "solar_energy"],
        )],
    )?;
    assert_eq!(guarded.documents[0].positions, [2]);
    assert_eq!(marked(&guarded.documents[0], 0), "Solar Energy");
    Ok(())
}

#[test]
fn archive_resolves_the_selected_operations_boundary_policy() {
    let plan = json!({
        "analysis_outputs":{"keyword_result__2":{"node_id":"left"},"semantic_keywords__3":{"node_id":"sem"}},
        "operations":{
            "keyword_extraction":{"details":{"boundaries":{"source_checked_documents":1}}},
            "@left":{"details":{"boundaries":{"source_checked_documents":0}}},
            "@sem":{"details":{"shared_with":"@embedding"}},
            "@embedding":{"details":{"analysis":{"keywords":{"content_embedding":{"boundaries":{"method":"token_sequence"}}}}}}
        }
    });
    assert!(!phrases::tokens_only(&plan, "keyword_result"));
    assert!(phrases::tokens_only(&plan, "keyword_result__2"));
    assert!(phrases::tokens_only(&plan, "semantic_keywords__3"));
    assert!(!phrases::tokens_only(&Value::Null, "keyword_result"));
}

fn ngram_run() -> Result<textflow_compute::Report> {
    textflow_compute::analyze(serde_json::from_value(json!({
        "documents":[
            {"doc_id":"a","raw_text":"solar power"},
            {"doc_id":"b","raw_text":"solar_power storage"},
            {"doc_id":"c","raw_text":"solar。power"},
            {"doc_id":"d","raw_text":"x y"}
        ],
        "options":{"language_mode":"en","include_tokens":true,"enable_ngrams":true,
            "min_token_length":2,"keywords":true,"keyword_method":"rake"}
    }))?)
}

#[test]
fn quick_uses_the_ranked_prefix_but_preserves_protected_aliases_and_exact_counts() -> Result<()> {
    let report = ngram_run()?;
    let run = |key: &str, row: Value| {
        let originals = serde_json::from_value(json!([
            {"doc_id":"a","raw_text":"solar power"},
            {"doc_id":"b","raw_text":"solar_power storage"},
            {"doc_id":"c","raw_text":"solar。power"},
            {"doc_id":"d","raw_text":"x y"}
        ]))?;
        collect(
            Target::for_row(key, &row).unwrap(),
            None,
            originals,
            &Basis::quick(&report, &json!({"result_key":key})),
            prefixes::quick(&report, key)?,
        )
    };
    let phrase = run("keyword_result", json!({"keyword":"solar power"}))?;
    assert_eq!(phrase.occurrences, 2);
    assert_eq!(phrase.documents[0].tokens, ["solar", "power"]);
    assert_eq!(phrase.documents[0].hit_end(0), 2);
    assert_eq!(phrase.documents[1].id, "b");
    assert_eq!(phrase.documents[1].hit_end(0), 1);
    let protected = run("keyword_result", json!({"keyword":"solar_power"}))?;
    assert_eq!(protected.occurrences, 1);
    assert_eq!(protected.documents[0].id, "b");
    let all = run("frequency_table", json!({"term":"solar_power"}))?;
    assert_eq!(all.occurrences, 3);
    assert_eq!(
        run("keyword_result", json!({"keyword":"x_y"}))?.occurrences,
        0
    );
    assert_eq!(
        run("frequency_table", json!({"term":"x_y"}))?.occurrences,
        1
    );
    Ok(())
}

#[test]
fn archived_prefixes_are_selected_by_operation_and_loaded_by_route() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut report = ngram_run()?;
    let stream = "filtered_documents__2";
    let lengths = report
        .keyword_prefixes
        .remove("filtered_documents")
        .unwrap();
    report.keyword_prefixes.insert(stream.to_owned(), lengths);
    let mut plan = json!({
        "analysis_outputs":{
            "keyword_result__3":{"node_id":"terms","route":2},
            "keyword_result__4":{"node_id":"tfidf","route":2},
            "semantic_keywords__5":{"node_id":"shared","route":2},
            "semantic_keywords__6":{"node_id":"keybert","route":2}
        },
        "operations":{
            "keyword_extraction":report.operations["keyword_extraction"],
            "@terms":report.operations["keyword_extraction"],
            "@tfidf":{"details":{"keyword_method":"tfidf"}},
            "@shared":{"details":{"shared_with":"@emb"}},
            "@emb":{"details":{"analysis":{"keywords":{"content_embedding":{"boundaries":{"excluded_appended_ngrams":4}}}}}},
            "@keybert":{"details":{"analysis":{"keywords":{"method":"keybert"}}}}
        }
    });
    let read = |plan: &Value, key: &str| -> Result<Vec<Words>> {
        let mut words: Vec<Words> =
            serde_json::from_value(serde_json::to_value(&report.tables.filtered_documents)?)?;
        prefixes::apply(dir.path(), plan, key, stream, &mut words)?;
        Ok(words)
    };
    assert_eq!(
        read(&plan, "keyword_result__3")?[0].filtered_tokens.len(),
        3
    );
    prefixes::save(dir.path(), &report, &mut plan)?;
    for key in ["keyword_result__3", "semantic_keywords__5"] {
        let words = read(&plan, key)?;
        assert_eq!(words[0].filtered_tokens, ["solar", "power"], "{key}");
        assert_eq!(
            words[1].filtered_tokens,
            ["solar_power", "storage"],
            "{key}"
        );
        assert!(words[3].filtered_tokens.is_empty(), "{key}");
    }
    for key in [
        "keyword_result__4",
        "semantic_keywords__6",
        "keyword_result__7",
        "frequency_table__2",
    ] {
        let words = read(&plan, key)?;
        assert_eq!(
            words[0].filtered_tokens,
            ["solar", "power", "solar_power"],
            "{key}"
        );
        assert_eq!(words[3].filtered_tokens, ["x_y"], "{key}");
    }
    Ok(())
}

#[test]
fn invalid_keyword_prefix_snapshots_fail_closed_for_the_affected_branch_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let missing = tempfile::tempdir()?;
    let report = ngram_run()?;
    let stream = "filtered_documents";
    let mut plan = json!({"operations":report.operations});
    prefixes::save(dir.path(), &report, &mut plan)?;
    let path = dir.path().join("filtered_documents.keyword-prefixes.gz");
    let data = fs::read(&path)?;
    let read = |dir: &std::path::Path, plan: &Value, key: &str| -> Result<()> {
        let mut words: Vec<Words> =
            serde_json::from_value(serde_json::to_value(&report.tables.filtered_documents)?)?;
        prefixes::apply(dir, plan, key, stream, &mut words)
    };
    assert!(read(missing.path(), &plan, "keyword_result").is_err());
    read(missing.path(), &plan, "frequency_table")?;
    for (field, value) in [
        ("rows", json!(999)),
        ("version", json!(2)),
        ("sha256", json!([])),
    ] {
        let mut invalid = plan.clone();
        invalid["keyword_prefixes"][stream][field] = value;
        assert!(
            read(dir.path(), &invalid, "keyword_result").is_err(),
            "{field}"
        );
    }
    let gzip = |lengths: &[u64]| -> Result<Vec<u8>> {
        use std::io::Write;
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        for n in lengths {
            out.write_all(&n.to_le_bytes())?;
        }
        Ok(out.finish()?)
    };
    for invalid in [
        data[..data.len() - 1].to_vec(),
        [data.as_slice(), b"extra"].concat(),
        vec![0; 1024],
        gzip(&[u64::MAX, 2, 2, 0])?,
        gzip(&[2, 2])?,
        gzip(&[2, 2, 2, 0, 1])?,
        gzip(&[1, 2, 2, 0])?,
    ] {
        fs::write(&path, &invalid)?;
        plan["keyword_prefixes"][stream]["bytes"] = json!(invalid.len());
        assert!(read(dir.path(), &plan, "keyword_result").is_err());
        read(dir.path(), &plan, "frequency_table")?;
    }
    Ok(())
}

#[test]
fn saved_semantic_branch_exports_the_actual_phrase_bounds() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().join("projects/sample.tfproj");
    fs::create_dir_all(root.join("runs/r"))?;
    let db = rusqlite::Connection::open(root.join("project.db"))?;
    db.execute_batch("CREATE TABLE artifacts(artifact_id TEXT,run_id TEXT,kind TEXT,row_count INTEGER,payload_json_gz BLOB)")?;
    let mut payload = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(
        &mut payload,
        &json!([{"doc_id":"d","filtered_tokens":["前文","稀土","永磁","后文"]}]),
    )?;
    db.execute(
        "INSERT INTO artifacts VALUES ('a','r','table',1,?1)",
        [payload.finish()?],
    )?;
    drop(db);
    fs::write(
        root.join("runs/r/corpus_snapshot.json"),
        serde_json::to_vec(&json!([{"doc_id":"d","raw_text":"前文，稀土永磁。后文"}]))?,
    )?;
    fs::write(
        root.join("project.json"),
        serde_json::to_vec(&json!({"id":"pkg","run_history":[{
            "run_id":"r","status":"completed",
            "execution_plan":{"analysis_outputs":{"semantic_keywords__3":{"route":2}}},
            "artifacts":[{"artifact_id":"a","kind":"table","result_key":"filtered_documents__2"}]
        }]}))?,
    )?;
    let project = ProjectSource::resolve(
        workspace.path(),
        &json!({"current_project_id":"pkg","recent_projects":[{"id":"pkg","path":root}]}),
    )?
    .unwrap();
    let params = json!({"project_id":"pkg","run_id":"r","result_key":"semantic_keywords__3"});
    let target = Target::for_row(
        "semantic_keywords__3",
        &json!({"term":"稀土永磁","doc_id":"d"}),
    )
    .unwrap();
    let result = saved(&project, &params, target)?;
    assert_eq!(result.occurrences, 1);
    let export = result.export(&project)?;
    let mut reader = csv::Reader::from_path(export["files"][0]["path"].as_str().unwrap())?;
    let headers = reader.headers()?.clone();
    let record = reader.records().next().unwrap()?;
    for (name, expected) in [
        ("词序", "2"),
        ("结束词序", "3"),
        ("命中", "稀土永磁"),
        ("前文", "前文"),
        ("后文", "后文"),
        ("命中词项 JSON", r#"["稀土","永磁"]"#),
        ("结果表", "semantic_keywords__3"),
    ] {
        assert_eq!(
            &record[headers.iter().position(|h| h == name).unwrap()],
            expected,
            "{name}"
        );
    }
    Ok(())
}
