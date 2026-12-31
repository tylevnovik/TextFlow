use super::*;
use crate::engine::{Action::*, Config, Session};
use flate2::{Compression, write::GzEncoder};
use rusqlite::{Connection, params};

fn compressed(value: &Value) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut encoder, value)?;
    Ok(encoder.finish()?)
}

#[test]
fn reopened_originals_are_checked_before_publishing_any_copy() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    let mut session = Session::new(Config::for_workspace(&workspace)?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = session
        .execute(
            CreateProject,
            &json!({"name":"输出核验","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let root = &ws.active_summary().unwrap().path;
    let mut graph = ws.workflow().unwrap().clone();
    let input = graph.add(ws.definition("table_input").unwrap(), Default::default());
    graph.node_mut(&input).unwrap().config["table_text"] = json!("item,n\nalpha,3\nbeta,5");
    let port = graph.node(&input).unwrap().outputs[0].port_id.clone();
    for delimiter in ["comma", "tab"] {
        let sink = graph.add(ws.definition("save_csv").unwrap(), Default::default());
        let config = &mut graph.node_mut(&sink).unwrap().config;
        config["file_prefix"] = json!("同名");
        config["csv_delimiter"] = json!(delimiter);
        graph.connect(&input, &port, &sink, "table_in", &ws.port_compatibility)?;
    }
    session.execute(SaveProject, &project.workflow_patch(&graph), |_| {})?;
    let req = json!({"project_id":project.id,"execution_mode":"rust","run_mode":"full"});
    let previous = session.call(RunWorkflow, &req, |_| {})?;
    let run_id = session.call(RunWorkflow, &req, |_| {})?["run_id"].clone();
    drop(session);
    let mut session = Session::new(Config::for_workspace(&workspace)?);
    let reopened = session
        .execute(OpenProject, &req, |_| {})?
        .workspace
        .unwrap();
    let latest = reopened.current_project.as_ref().unwrap();
    let paths = rows(&latest.results["report_files"])
        .iter()
        .map(|v| root.join(v.as_str().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0].file_name(), paths[1].file_name());
    let original = paths
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    assert_ne!(original[0], original[1]);
    let request = |scope: &str| json!({"scope":scope,"formats":["csv"],"run_id":run_id,"project_id":project.id});
    let export_count = || fs::read_dir(root.join("exports")).unwrap().count();
    let copy = session.call(ExportProject, &request("original"), |_| {})?;
    assert_eq!(rows(&copy["files"]).len(), 2);
    for (file, bytes) in rows(&copy["files"]).iter().zip(&original) {
        assert_eq!(file["verified"], true);
        assert_eq!(&fs::read(field(file, "path"))?, bytes);
    }
    let before = export_count();
    let second = &paths[1];
    let mtime = second.metadata()?.modified()?;
    let mut changed = original[1].clone();
    changed[0] ^= 1;
    fs::write(second, &changed)?;
    fs::File::options()
        .write(true)
        .open(second)?
        .set_modified(mtime)?;
    assert_eq!(second.metadata()?.modified()?, mtime);
    for scope in ["original", "include"] {
        let error = session
            .call(ExportProject, &request(scope), |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("重新生成"), "{error:#}");
        assert_eq!(export_count(), before);
    }
    let rebuilt = session.call(ExportProject, &request("rebuild"), |_| {})?;
    assert_eq!(rebuilt["from_snapshot"], true);
    assert!(fs::read_to_string(field(&rebuilt["files"][0], "path"))?.contains("alpha"));
    assert_eq!(fs::read(second)?, changed);
    fs::write(second, &changed[..1])?;
    assert!(
        session
            .call(ExportProject, &request("original"), |_| {})
            .is_err()
    );
    fs::rename(second, root.join("moved.csv"))?;
    assert!(
        session
            .call(ExportProject, &request("original"), |_| {})
            .is_err()
    );
    fs::write(second, &original[1])?;
    let control = RunControl::watched();
    let stopped =
        session.execute_watched(ExportProject, &request("original"), control.clone(), |p| {
            if p.message.contains("2 / 2") {
                assert!(control.request_stop());
            }
        })?;
    assert_eq!(stopped.value["stopped"], true);
    assert_eq!(export_count(), before + 1);

    // Even a valid file from the same run cannot replace another CSV in
    // the latest index. A damaged binding must not fall back to old mode.
    let index = latest.results["report_files"].clone();
    let db = Connection::open(root.join("project.db"))?;
    let replace = |list: &Value| -> Result<()> {
        db.execute(
            "UPDATE result_tables SET payload_json_gz=?1 WHERE result_key='report_files'",
            [compressed(list)?],
        )?;
        Ok(())
    };
    let previous_path = index[1].as_str().unwrap().replacen(
        run_id.as_str().unwrap(),
        field(&previous, "run_id"),
        1,
    );
    assert_eq!(fs::read(root.join(&previous_path))?, original[1]);
    for wrong in [
        json!([index[1], index[0]]),
        json!([index[0], previous_path]),
    ] {
        replace(&wrong)?;
        assert!(
            session
                .call(ExportProject, &request("original"), |_| {})
                .is_err()
        );
        assert_eq!(export_count(), before + 1);
    }
    replace(&index)?;
    let manifest = root.join("project.json");
    let saved: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    for damage in ["run_id", "output_checksums", "output_binding_sha256"] {
        let mut changed = saved.clone();
        let run = changed["run_history"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        let artifact = run["artifacts"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|a| a["kind"] == "export")
            .unwrap();
        match damage {
            "run_id" => artifact["run_id"] = json!("other-run"),
            "output_checksums" => {
                artifact.as_object_mut().unwrap().remove(damage);
            }
            _ => {
                run.as_object_mut().unwrap().remove(damage);
            }
        }
        fs::write(&manifest, serde_json::to_vec(&changed)?)?;
        assert!(
            session
                .call(ExportProject, &request("include"), |_| {})
                .is_err(),
            "{damage}"
        );
        assert_eq!(export_count(), before + 1);
    }
    Ok(())
}

#[test]
#[ignore = "Runs the bundled NTRS reference workflow twice"]
fn cached_files_are_bound_to_the_new_run_including_its_html_header() -> Result<()> {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let id = "project-open-papers-01";
    let mut request = json!({"project_id":id,"execution_mode":"rust","run_mode":"full"});
    session.execute(OpenProject, &request, |_| {})?;
    let first = session.call(RunWorkflow, &request, |_| {})?;
    request["run_mode"] = json!("incremental");
    let ws = session
        .execute(RunWorkflow, &request, |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let run = project.latest().unwrap();
    assert_eq!(
        run["execution_plan"]["result_reuse_source"],
        first["run_id"]
    );
    let root = &ws.active_summary().unwrap().path;
    let copy = session.call(
        ExportProject,
        &json!({"project_id":id,"run_id":run["run_id"],"scope":"original",
                "formats":["csv","xlsx","html","png","svg"]}),
        |_| {},
    )?;
    let mut copied = rows(&copy["files"]).iter();
    let mut html = false;
    for sink in rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "export")
    {
        assert_eq!(
            rows(&sink["output_files"]).len(),
            rows(&sink["output_checksums"]).len()
        );
        for (name, item) in rows(&sink["output_files"])
            .iter()
            .zip(rows(&sink["output_checksums"]))
        {
            let path = name.as_str().unwrap();
            assert!(path.starts_with(&format!("runs/{}/", field(run, "run_id"))));
            let bytes = fs::read(root.join(path))?;
            assert_eq!(item["size_bytes"], bytes.len());
            assert_eq!(
                item["sha256"],
                crate::archive::hex(Sha256::digest(&bytes).into())
            );
            let file = copied.next().unwrap();
            assert_eq!(file["verified"], true);
            assert_eq!(bytes, fs::read(field(file, "path"))?);
            if path.ends_with(".html") {
                html = true;
                assert!(std::str::from_utf8(&bytes)?.contains(field(run, "run_id")));
            }
        }
    }
    assert!(html && copied.next().is_none());
    Ok(())
}

#[test]
fn cancellation_interrupts_a_single_large_copy_between_writes() -> Result<()> {
    struct StopAfterWrite<'a>(&'a RunControl);
    impl Write for StopAfterWrite<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(self.0.request_stop());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("large.csv");
    fs::write(&file, vec![1; 256 * 1024])?;
    let control = RunControl::watched();
    control.start();
    let result = transfer(&file, StopAfterWrite(&control), &control, None);
    assert!(result.is_err_and(|err| err.is::<textflow_compute::Stopped>()));
    Ok(())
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
    assert_eq!(original_copy["files"][0]["verified"], false);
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
    assert_eq!(covered["files"][0]["verified"], false);
    let unchanged: Value = serde_json::from_slice(&fs::read(root.join("project.json"))?)?;
    assert_eq!(unchanged["run_history"][0], run);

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
