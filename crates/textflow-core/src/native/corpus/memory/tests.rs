use super::super::{import_with_budget, store};
use super::*;
use rusqlite::Connection;
use textflow_compute::RunControl;

fn budget(bytes: u64) -> Budget {
    Budget {
        usable_bytes: Some(bytes),
        ..Budget::default()
    }
}

#[test]
fn streaming_previews_use_a_window_but_reloading_the_corpus_counts_all_rows() {
    for ext in ["csv", "tsv", "jsonl"] {
        let large = Source::new(ext, 100 * MIB, 0);
        assert_eq!(large.preview, Source::new(ext, MIB, 0).preview);
        assert!(large.preview < 8 * MIB);
        let mut import = Import::default();
        import.source(large, 100_000);
        assert!(import.check(budget(200 * MIB)).is_err());
    }
    for ext in ["txt", "json", "xls"] {
        assert!(Source::new(ext, 100 * MIB, 0).preview > 100 * MIB);
    }
    assert!(Source::new("xlsx", 500, 100 * MIB).preview > 100 * MIB);
    assert_eq!(Source::new("xlsx", 500, u64::MAX).preview, u64::MAX);
}

#[test]
fn picks_the_widest_affordable_prefix_and_counts_retained_samples() -> Result<()> {
    let file = Source::new("txt", 1024, 0);
    let mut preview = Preview::default();
    let batch = || [file; 5].into_iter();
    assert_eq!(preview.batch(Budget::default(), batch())?, 5);
    let mut preview = Preview::default();
    let available = budget(3 * file.preview);
    assert_eq!(preview.batch(available, batch())?, 3);
    let sample = json!({"reader":{"count":1},"examples":["retained"]});
    preview.keep(available, file, &sample)?;
    assert_eq!(preview.batch(available, batch())?, 2);
    assert!(preview.batch(budget(file.preview), batch()).is_err());
    let report = preview.report(available);
    assert_eq!(report["max_parallel"], 3);
    assert_eq!(report["reduced"], true);
    assert_eq!(report["preview_bytes"], 3 * file.preview);
    assert!(preview.keep(budget(1), file, &sample).is_err());
    Ok(())
}

#[test]
fn an_underestimated_import_rolls_back_and_existing_documents_count_before_copy() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project.tfproj");
    let copies = root.join("corpus/imported");
    fs::create_dir_all(&copies)?;
    fs::write(copies.join("old.txt"), "old")?;
    let db = Connection::open(root.join("project.db"))?;
    db.execute_batch(
        "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
         INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
         CREATE TABLE corpus_documents(doc_id TEXT PRIMARY KEY,id,source_profile,language,title,
             raw_text,year,source,author,institution,country_or_region,category_or_tag,
             keyword_field,extra_metadata_json,status,raw_hash,row_order);
         INSERT INTO corpus_documents(doc_id,raw_text,row_order) VALUES('old','old',0);",
    )?;
    let manifest = root.join("project.json");
    store::atomic(
        &manifest,
        &json!({"id":"project","schema_version":"2.0.0","updated_at":"old",
        "workflow_definitions":[],"run_history":[],"corpus_views":[],"source_files":[{"name":"old.txt"}],
        "dictionary_set":{"storage":"project.db"},"results":{"storage":"project.db"}}),
    )?;
    let original = fs::read(&manifest)?;
    let source = temp.path().join("new.csv");
    let mut csv = String::from("text\n");
    for i in 0..240 {
        csv.push_str(&format!("row-{i}\n"));
    }
    fs::write(&source, csv)?;
    let request = json!({"project_id":"project","file_paths":[source],"readers":[{"path":source,"count":1}],
        "import_template":{"field_mappings":[{"source_field":"text","target_field":"raw_text"}]}});
    for started in [true, false] {
        if !started {
            db.execute(
                "UPDATE corpus_documents SET raw_text=?1",
                ["x".repeat(512 * 1024)],
            )?;
        }
        let mut reading = false;
        let error = import_with_budget(
            &root,
            &request,
            &mut |e| reading |= e.message.contains("正在导入"),
            &RunControl::default(),
            budget(MIB / 2),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("内存预算不足"), "{error:#}");
        assert_eq!(reading, started);
        assert_eq!(fs::read(&manifest)?, original);
        assert_eq!(fs::read_dir(&copies)?.count(), 1);
        assert_eq!(fs::read_to_string(copies.join("old.txt"))?, "old");
        let ids = db.query_row(
            "SELECT group_concat(doc_id) FROM corpus_documents",
            [],
            |r| r.get::<_, String>(0),
        )?;
        assert_eq!(ids, "old");
    }
    Ok(())
}
