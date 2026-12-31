use super::*;
use crate::{native::reviews::resolve, repository};
use flate2::{Compression, write::GzEncoder};
use std::fs;

fn fixture() -> Result<(tempfile::TempDir, ProjectSource, Value)> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("projects/test.tfproj");
    fs::create_dir_all(dir.join("runs/a"))?;
    let db = Connection::open(dir.join("project.db"))?;
    db.execute_batch("CREATE TABLE artifacts(artifact_id TEXT,run_id TEXT,kind TEXT,row_count INTEGER,payload_json_gz BLOB);
    CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
    INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
    CREATE TABLE corpus_documents(doc_id TEXT,raw_text TEXT);
    INSERT INTO corpus_documents VALUES('E','后来已被改写，不可冒充原文');")?;
    let mut table = Vec::new();
    for i in 0..12 {
        let (doc, decision, scores) = match i {
            0 => ("E".into(), "待确认", [0.4663423, 0.06887555, 0.46478215]),
            1 => ("J".into(), "反对", [0.00142486, 0.18978488, 0.80879026]),
            2..=4 => (format!("A{i}"), "支持", [0.9, 0.09, 0.01]),
            _ => (format!("B{i}"), "待确认", [0.6, 0.3, 0.1]),
        };
        table.push(
            json!({"doc_id":doc,"stance":decision,"claim":"应当取消停车收费。","title":"案例 E",
            "entailment":scores[0],"neutral":scores[1],"contradiction":scores[2]}),
        );
    }
    let text = "我强烈反对取消停车收费。";
    table[0]["input_source"] = "body".into();
    table[0]["input_digest"] = semantic::input_digest(text).into();
    table[0]["windows"] = 1.into();
    table[0]["window_evidence"] = serde_json::to_string(&[semantic::WindowEvidence {
        start_byte: 0,
        end_byte: text.len(),
        chars: text.chars().count(),
        scores: vec![0.4663423, 0.06887555, 0.46478215],
    }])?
    .into();
    fs::write(
        dir.join("runs/a/corpus_snapshot.json"),
        json!([{"doc_id":"E","raw_text":format!("案例 E\n\n{text}")}]).to_string(),
    )?;
    let mut data = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut data, &table)?;
    let bytes = data.finish()?;
    let mut runs = Vec::new();
    for run in ["a", "b"] {
        let mut artifacts = Vec::new();
        for key in ["semantic_stance", "semantic_stance__2"] {
            let id = format!("{run}-{key}");
            db.execute(
                "INSERT INTO artifacts VALUES(?1,?2,'table',12,?3)",
                rusqlite::params![id, run, bytes],
            )?;
            artifacts.push(json!({"artifact_id":id,"kind":"table","result_key":key}));
        }
        runs.push(json!({"run_id":run,"status":"completed","artifacts":artifacts}));
    }
    let m = json!({"id":"p","schema_version":"2.0.0","dictionary_set":{"storage":"project.db"},"results":{"storage":"project.db"},
        "workflow_definitions":[],"review_tasks":[],"run_history":runs});
    fs::write(dir.join("project.json"), m.to_string())?;
    let src = ProjectSource::resolve(
        root.path(),
        &json!({"current_project_id":"p","recent_projects":[{"id":"p","path":dir}]}),
    )?
    .unwrap();
    Ok((
        root,
        src,
        json!({"review_type":"semantic_stance","selection":"pending","target_ref":{"run_id":"a","result_key":"semantic_stance","doc_id":"E"}}),
    ))
}

#[test]
fn queue_is_unique_per_run_table_and_document_direct_decisions_are_auditable() -> Result<()> {
    let (_root, src, mut p) = fixture()?;
    let add = |p: &Value| store::mutate(src.root(), "p", |db, m| enqueue(db, m, p));
    assert_eq!(add(&p)?["added"], 8);
    assert_eq!(add(&p)?["duplicates"], 8);
    let mut preview = p.clone();
    preview["classification_view"] = "preview".into();
    assert_eq!(inspect(&src, &preview)?["summary"]["queued"], 8);
    let manifest = || repository::file(&src.root().join("project.json"));
    assert_eq!(rows(&manifest()?["review_tasks"]).len(), 8);
    let id = manifest()?["review_tasks"][0]["review_id"].clone();
    let decide = |p: &Value| store::mutate(src.root(), "p", |db, m| resolve(db, m, p));
    for (label, reason) in [("赞成", "不是候选项"), ("反对", "  ")] {
        assert!(
            decide(&json!({"review_id":id,"resolution":{"human_label":label,"reason":reason}}))
                .is_err()
        );
    }
    let first = decide(
        &json!({"review_id":id,"resolution":{"decision":"resolve","human_label":"反对","reason":"出现强烈反对"}}),
    )?;
    assert_eq!(first["task"]["payload"]["model_label"], "支持");
    assert_eq!(first["task"]["payload"]["decision"], "待确认");
    assert_eq!(first["task"]["resolution"]["human_label"], "反对");
    assert_eq!(add(&p)?["added"], 0);
    let mut revision = json!({"review_id":id,"expected_resolved_at":"stale","resolution":{"decision":"resolve","human_label":"反对","reason":"=更正理由"}});
    assert!(decide(&revision).is_err());
    revision["expected_resolved_at"] = first["task"]["resolved_at"].clone();
    let second = decide(&revision)?;
    assert_eq!(
        second["task"]["prior_resolutions"][0]["reason"],
        "出现强烈反对"
    );
    p["selection"] = "single".into();
    p["target_ref"]["doc_id"] = "J".into();
    p["resolution"] = json!({"decision":"resolve","human_label":"无关","reason":"只说营业时间"});
    assert_eq!(add(&p)?["task"]["resolution"]["human_label"], "无关");
    assert!(add(&p).is_err());
    p.as_object_mut().unwrap().remove("resolution");
    p["target_ref"]["result_key"] = "semantic_stance__2".into();
    assert_eq!(add(&p)?["added"], 1);
    p["target_ref"]["run_id"] = "b".into();
    assert_eq!(add(&p)?["added"], 1);
    p["target_ref"]["run_id"] = "a".into();
    p["target_ref"]["result_key"] = "semantic_stance".into();
    let control = textflow_compute::RunControl::default();
    let mut noop = |_| {};
    let mut progress = Task::start(&control, &mut noop);
    let receipt = export(&src, &manifest()?, &p, &mut progress)?;
    assert_eq!(receipt["rows"], 12);
    let mut csv = csv::Reader::from_path(field(&receipt["files"][0], "path"))?;
    let results = csv
        .deserialize::<HashMap<String, String>>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(results[0]["model_label"], "支持");
    assert_eq!(results[0]["model_decision"], "待确认");
    assert_eq!(results[0]["human_label"], "反对");
    assert!(results[0]["review_reason"].starts_with('\''));
    assert!(results[0]["prior_resolutions"].contains("出现强烈反对"));
    assert_eq!(results[1]["human_label"], "无关");
    assert_eq!(results[2]["review_status"], "未送审");
    assert_eq!(
        src.db()?.query_row(
            "SELECT raw_text FROM corpus_documents WHERE doc_id='E'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "后来已被改写，不可冒充原文"
    );
    Ok(())
}

#[test]
fn preview_sampling_and_snapshot_are_independent_of_live_edits() -> Result<()> {
    let (_root, src, mut p) = fixture()?;
    p["classification_view"] = "preview".into();
    p["selection"] = "preview".into();
    p["min_confidence"] = json!(0.8);
    let preview = inspect(&src, &p)?;
    assert_eq!(preview["summary"]["selected"], 8);
    assert_eq!(preview["summary"]["changed"], 0);
    p["min_confidence"] = json!(1.00000000001);
    assert!(inspect(&src, &p).is_err());
    p["min_confidence"] = 0.into();
    p["min_margin"] = json!(0.002);
    let preview = inspect(&src, &p)?;
    assert_eq!(preview["summary"]["selected"], 1);
    assert_eq!(preview["summary"]["examples"], json!(["E"]));
    assert_eq!(preview["summary"]["changed"], 7);
    p["selection"] = "sample".into();
    p["min_confidence"] = json!(0.8);
    p["sample_size"] = 5.into();
    let sample = inspect(&src, &p)?;
    assert_eq!(sample["summary"]["selected"], 4);
    assert!(
        rows(&sample["summary"]["examples"])
            .iter()
            .any(|v| v == "J")
    );
    p["sample_size"] = 2.into();
    assert_eq!(inspect(&src, &p)?, inspect(&src, &p)?);
    p["classification_view"] = "detail".into();
    let result = inspect(&src, &p)?;
    assert_eq!(result["windows"][0]["text"], "我强烈反对取消停车收费。");
    assert_eq!(result["summary"]["model_label"], "支持");
    assert!(result["input_note"].as_str().unwrap().contains("已移除"));
    fs::write(
        src.root().join("runs/a/corpus_snapshot.json"),
        br#"[{"doc_id":"E","raw_text":"untrusted"}]"#,
    )?;
    assert!(inspect(&src, &p).is_err());
    p["target_ref"]["doc_id"] = "missing".into();
    assert!(inspect(&src, &p).is_err());
    Ok(())
}

#[test]
fn classification_checks_the_full_projection_even_when_the_model_input_matches() -> Result<()> {
    let (_root, src, mut p) = fixture()?;
    p["classification_view"] = "detail".into();
    let manifest = src.root().join("project.json");
    let input = src.root().join("runs/a/corpus_snapshot.json");
    let mut run = repository::file(&manifest)?;
    let mut docs = repository::file(&input)?;
    run["run_history"][0]["execution_plan"]["corpus_sha256"] =
        crate::native::table_source::sha(&fs::read(&input)?).into();
    fs::write(&manifest, serde_json::to_vec(&run)?)?;
    inspect(&src, &p)?;
    docs[0]["source"] = "changed metadata only".into();
    fs::write(input, serde_json::to_vec(&docs)?)?;
    let err = inspect(&src, &p).unwrap_err();
    assert!(
        format!("{err:#}").contains("原文快照内容校验失败"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn other_classifier_types_keep_their_own_candidates_and_legacy_scores() -> Result<()> {
    for (key, row, label) in [
        (
            "semantic_zero_shot",
            json!({"label":"待确认","label_scores":"[[\"文化\",0.6],[\"教育\",0.4]]"}),
            "文化",
        ),
        (
            "semantic_sentiment",
            json!({"sentiment":"负向","positive_score":0.1,"negative_score":0.9}),
            "负向",
        ),
    ] {
        let reference = json!({"run_id":"a","result_key":key,"doc_id":"A"});
        let t = Target::parse(&reference)?;
        let pred = Prediction::read(t, &row)?;
        assert_eq!(pred.best(), label);
        let task = json!({"review_type":key,"target_ref":reference,"payload":pred.summary(t,&row)});
        assert!(
            validate_resolution(&task, &json!({"human_label":label,"reason":"原句明确"})).is_ok()
        );
        assert!(
            validate_resolution(&task, &json!({"human_label":"支持","reason":"不适用"})).is_err()
        );
    }
    Ok(())
}
