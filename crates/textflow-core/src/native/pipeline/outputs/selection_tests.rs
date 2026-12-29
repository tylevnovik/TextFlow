use super::*;
use flate2::{Compression, write::GzEncoder};
use rusqlite::{Connection, params};

fn compressed(value: &Value) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut encoder, value)?;
    Ok(encoder.finish()?)
}

#[test]
fn a_disconnected_stance_table_is_exported_by_default_and_original_files_stay_immutable()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().join("projects/停车研究.tfproj");
    fs::create_dir_all(root.join("runs/r1/outputs"))?;
    let original = "runs/r1/outputs/frequency_table.csv";
    fs::write(root.join(original), "term,tf\nparking,12\n")?;
    let db = Connection::open(root.join("project.db"))?;
    db.execute_batch("CREATE TABLE artifacts(artifact_id TEXT,run_id TEXT,kind TEXT,row_count INTEGER,payload_json_gz BLOB);
      CREATE TABLE result_tables(result_key TEXT,row_count INTEGER,payload_json_gz BLOB);")?;
    db.execute(
        "INSERT INTO result_tables VALUES('report_files',1,?1)",
        [compressed(&json!([original]))?],
    )?;
    let stance = (0..12)
        .map(|n| json!({"doc_id":format!("d{n}"),"stance":"支持","confidence":0.9}))
        .collect::<Vec<_>>();
    let mut artifacts = vec![];
    for (key, data) in [
        ("frequency_table", json!([{"term":"parking","tf":12}])),
        ("semantic_stance", json!(stance)),
        (
            "semantic_stance__2",
            json!([{"doc_id":"other","stance":"反对"}]),
        ),
        (
            "filtered_documents",
            json!([{"doc_id":"d1","tokens":["原文片段标记"]}]),
        ),
    ] {
        let n = rows(&data).len();
        db.execute(
            "INSERT INTO artifacts VALUES(?1,'r1','table',?2,?3)",
            params![key, n as i64, compressed(&data)?],
        )?;
        artifacts.push(
            json!({"artifact_id":key,"run_id":"r1","kind":"table","row_count":n,"result_key":key}),
        );
    }
    artifacts.push(json!({"kind":"export","output_format":"csv","output_keys":["frequency_table"],"output_files":[original]}));
    let mut run = json!({"run_id":"r1","workflow_name":"停车费","processed_document_count":12,"artifacts":artifacts,
       "run_scope_summary":"命中 12 / 47 篇文档。","started_at":"2026-12-24T10:00:00Z",
       "execution_plan":{"project_name":"停车研究原名","input_sha256":"abcd",
         "report_notes":["NMF 运行 16 轮，已收敛。","球面 K 均值按指定种子执行。"],
         "analysis_outputs":{"semantic_stance__2":{"ordinal":2,"label":"第二分支"}}}});
    let manifest = |run: &Value| -> Result<()> {
        fs::write(
            root.join("project.json"),
            serde_json::to_vec(&json!({"id":"p","name":"停车研究新名","run_history":[run]}))?,
        )?;
        Ok(())
    };
    manifest(&run)?;
    let src = ProjectSource::resolve(
        workspace.path(),
        &json!({"current_project_id":"p","recent_projects":[{"id":"p","path":root}]}),
    )?
    .unwrap();
    let save = |scope: &str, key: &str, formats: Vec<&str>| {
        let p = json!({"project_id":"p","run_id":"r1","scope":scope,"current_table":key,"formats":formats});
        export(&src, &p, &Default::default(), &mut |_| {})
    };
    let directory = |v: &Value| PathBuf::from(field(v, "export_dir"));
    let workbook = |dir: &Path| -> Result<String> {
        let mut zip = zip::ZipArchive::new(fs::File::open(dir.join("tables.xlsx"))?)?;
        Ok(std::io::read_to_string(zip.by_name("xl/workbook.xml")?)?)
    };
    let key = "semantic_stance";
    let standard = save("include", key, vec!["csv", "xlsx", "html", "png"])?;
    assert_eq!(standard["from_snapshot"], true);
    assert_eq!(rows(&standard["tables"]).len(), 3);
    assert!(rows(&standard["missing_formats"]).is_empty());
    let dir = directory(&standard);
    let csv = fs::read_to_string(dir.join("semantic_stance.csv"))?;
    assert_eq!(csv.lines().count(), 13);
    assert!(csv.contains("d11") && !csv.contains("other"));
    assert!(dir.join("semantic_stance__2.csv").is_file());
    assert!(!dir.join("filtered_documents.csv").exists());
    assert_eq!(
        fs::read_to_string(dir.join("frequency_table.csv"))?
            .lines()
            .count(),
        2
    );
    let excel = workbook(&dir)?;
    assert!(excel.contains("立场识别") && excel.contains("第二分支"));
    assert_eq!(excel.matches("<sheet ").count(), 3);
    let sheet = |directory: &Path, index: usize| -> Result<String> {
        let mut zip = zip::ZipArchive::new(fs::File::open(directory.join("tables.xlsx"))?)?;
        Ok(std::io::read_to_string(
            zip.by_name(&format!("xl/worksheets/sheet{index}.xml"))?,
        )?)
    };
    let stance_sheet = sheet(&dir, 2)?;
    assert_eq!(
        stance_sheet.matches("<row ").count(),
        13,
        "header and all 12 decisions"
    );
    let html = fs::read_to_string(dir.join("report.html"))?;
    for text in [
        "停车研究原名",
        "停车费",
        "历史结果",
        "运行 r1",
        "命中 12 / 47 篇",
        "重建时间",
        "NMF 运行 16 轮，已收敛。",
        "球面 K 均值按指定种子执行。",
        "d11",
    ] {
        assert!(html.contains(text), "missing {text}");
    }
    assert!(!html.contains("原文片段标记") && !html.contains("停车研究新名"));
    assert!(
        rows(&standard["files"])
            .iter()
            .any(|f| field(f, "path").ends_with("semantic_stance.png"))
    );

    for format in ["csv", "xlsx"] {
        let single = save("include", key, vec![format])?;
        let output = directory(&single);
        if format == "xlsx" {
            assert!(workbook(&output)?.contains("立场识别"));
            assert_eq!(sheet(&output, 2)?, stance_sheet);
        } else {
            assert_eq!(fs::read_to_string(output.join("semantic_stance.csv"))?, csv);
        }
    }
    let current = save("current", key, vec!["csv", "xlsx"])?;
    assert_eq!(sheet(&directory(&current), 1)?.matches("<row ").count(), 13);
    assert_eq!(rows(&current["files"]).len(), 2);
    assert_eq!(current["tables"][0]["rows"], 12);
    assert_eq!(
        workbook(&directory(&current))?.matches("<sheet ").count(),
        1
    );
    let branch = save("current", "semantic_stance__2", vec!["csv"])?;
    assert_eq!(rows(&branch["files"]).len(), 1);
    assert!(
        fs::read_to_string(directory(&branch).join("semantic_stance__2.csv"))?.contains("other")
    );
    let detail = save("current", "filtered_documents", vec!["csv"])?;
    assert!(
        fs::read_to_string(directory(&detail).join("filtered_documents.csv"))?
            .contains("原文片段标记")
    );
    assert!(save("current", "unknown", vec!["csv"]).is_err());
    assert!(save("current", "", vec!["csv"]).is_err());
    let original_copy = save("original", key, vec!["csv", "xlsx"])?;
    assert_eq!(original_copy["from_snapshot"], false);
    assert_eq!(original_copy["missing_formats"], json!(["xlsx"]));
    assert_eq!(
        original_copy["published"]["csv"][0]["key"],
        "frequency_table"
    );
    assert_eq!(fs::read_dir(directory(&original_copy))?.count(), 1);
    assert_eq!(
        fs::read(root.join(original))?,
        fs::read(directory(&original_copy).join("frequency_table.csv"))?
    );
    assert!(save("original", key, vec!["xlsx"]).is_err());
    let covered = save("include", "frequency_table", vec!["csv"])?;
    assert_eq!(covered["from_snapshot"], false);

    // The same historical tables may predate the note and sink manifests.
    run["execution_plan"] = json!({"input_sha256":"abcd",
        "algorithms":{"cluster":{"method":"球面 K 均值 · 词向量"}},
        "operations":{"institution_topic_analysis":{"method":"机构主题","details":{"algorithm":"nmf","groups":4,"iterations":16,"converged":true}}}});
    run["node_runs"] =
        json!([{"node_id":"cluster","node_type":"keyword_clustering","label":"关键词聚类"}]);
    run["artifacts"][4]["output_keys"] = Value::Null;
    manifest(&run)?;
    let fallback = save("include", "frequency_table", vec!["csv"])?;
    assert_eq!(fallback["from_snapshot"], true);
    let past = save("rebuild", "", vec!["html"])?;
    let page = fs::read_to_string(directory(&past).join("report.html"))?;
    for phrase in [
        "旧记录缺少",
        "停车研究新名",
        "球面 K 均值",
        "NMF",
        "迭代轮数 16",
        "已收敛",
        "abcd",
    ] {
        assert!(page.contains(phrase), "missing {phrase}");
    }
    // A different table can render a valid image while the active one is
    // unsupported or has no plottable values. Never publish that partial set.
    let count_exports = || fs::read_dir(root.join("exports")).unwrap().count();
    let before = count_exports();
    for name in ["include", "current", "rebuild"] {
        let message = save(name, "filtered_documents", vec!["png"])
            .unwrap_err()
            .to_string();
        assert!(message.contains("当前表") && message.contains("CSV"));
    }
    let empty = "keyword_result__2";
    let data = json!([{"scope":"project","keyword":"empty","rank":1,"score":0.0}]);
    db.execute(
        "INSERT INTO artifacts VALUES(?1,'r1','table',1,?2)",
        params![empty, compressed(&data)?],
    )?;
    run["artifacts"].as_array_mut().unwrap().push(
        json!({"artifact_id":empty,"run_id":"r1","kind":"table","row_count":1,"result_key":empty}),
    );
    manifest(&run)?;
    let failed = save("include", empty, vec!["png"]).unwrap_err();
    assert!(failed.to_string().contains("当前表没有可绘制的数据"));
    assert_eq!(count_exports(), before);
    let images = save("rebuild", "semantic_stance__2", vec!["png"])?;
    assert_eq!(rows(&images["tables"]).len(), 3);
    assert!(rows(&images["tables"]).iter().all(|t| t["key"] != empty));
    assert!(
        rows(&images["files"])
            .iter()
            .any(|f| f["chart_table"] == "semantic_stance__2")
    );
    assert!(
        rows(&images["files"])
            .iter()
            .all(|f| f["format"] == "png" && Path::new(field(f, "path")).is_file())
    );
    let mixed = save("include", empty, vec!["png", "csv"])?;
    assert!(rows(&mixed["tables"]).iter().any(|t| t["key"] == empty));
    assert!(directory(&mixed).join("keyword_result__2.csv").is_file());
    assert!(
        rows(&mixed["files"])
            .iter()
            .all(|f| f["chart_table"] != empty)
    );
    Ok(())
}
