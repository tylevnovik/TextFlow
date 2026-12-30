use super::*;
use std::path::{Path, PathBuf};

fn directory(receipt: &Value) -> PathBuf {
    PathBuf::from(field(receipt, "export_dir"))
}

#[test]
fn quick_export_scopes_are_applied_before_every_writer() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().join("projects/测试项目.tfproj");
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("project.json"),
        br#"{"id":"p","name":"workspace"}"#,
    )?;
    drop(Connection::open(root.join("project.db"))?);
    let src = ProjectSource::resolve(
        workspace.path(),
        &json!({"current_project_id":"p","recent_projects":[{"id":"p","path":root}]}),
    )?
    .unwrap();
    let docs = (0..60)
        .map(|n| {
            json!({"doc_id":format!("PRIVATE-ID-{n}"),"title":format!("PRIVATE-TITLE-{n}"),
        "institution":if n%2==0 {"PRIVATE-GROUP-A"} else {"PRIVATE-GROUP-B"},
        "raw_text":"remove red river water","year":2020})
        })
        .collect::<Vec<_>>();
    let data = json!({"documents":docs,"rules":[{"kind":"stopwords","source":"remove"}],
        "options":{"include_tokens":true,"keywords":true,"keyword_method":"tfidf","min_cooccurrence":1,
            "document_clusters":true,"keyword_clusters":true,"cluster_k":2,"institution_keywords":true,
            "tuning":{"institution_keyword_aliases":"PRIVATE-OLD=PRIVATE-NEW","institution_topic_aliases":"PRIVATE-A=PRIVATE-B"},
            "group_compare":{"baseline_group":"PRIVATE-GROUP-A","comparison_groups":["PRIVATE-GROUP-B"]},
            "preview_stages":true,"lemma_exceptions_text":"PRIVATE-EXCEPTION"}});
    let mut result = QuickResult {
        project_id: "p".into(),
        report: textflow_compute::analyze(serde_json::from_value(data)?)?,
        originals: [0; 32],
    };
    result.report.tables.keyword_result.reverse();
    let meta = result.preview()?;
    assert_eq!(meta["result_counts"]["audit_table"], 60);
    assert!(meta["project_keyword_count"].as_u64().unwrap() > 0);
    let save = |scope: &str, current: &str, formats: Vec<&str>| -> Result<Value> {
        let p = json!({"project_id":"p","input_sha256":meta["input_sha256"],"scope":scope,"current_table":current,"formats":formats});
        result.export(&src, &p, &Default::default(), &mut |_| {})
    };
    let one = save("current", "frequency_table", vec!["csv"])?;
    assert_eq!(rows(&one["files"]).len(), 1);
    assert_eq!(one["files"][0]["format"], "csv");
    assert!(rows(&one["missing_formats"]).is_empty());
    assert_eq!(fs::read_dir(directory(&one))?.count(), 1);
    let csv = fs::read_to_string(directory(&one).join("frequency_table.csv"))?;
    assert!(!csv.contains("PRIVATE-") && !csv.contains("doc_id") && !csv.contains("remove"));
    assert_eq!(
        csv.lines().count(),
        result.report.tables.frequency_table.len() + 1
    );

    let current = json!({"project_id":"p","input_sha256":meta["input_sha256"],"scope":"current","current_table":"filtered_documents","formats":["xlsx","csv"],
        "row_selection":{"kind":"marked","key":"filtered_documents","total":60,"rows":[37,2]}});
    let selected = result.export(&src, &current, &Default::default(), &mut |_| {})?;
    assert_eq!(selected["tables"][0]["rows"], 2);
    assert_eq!(selected["row_selection"]["total"], 60);
    for out in rows(&selected["files"]) {
        let table = textflow_files::read(Path::new(field(out, "path")), 4)?;
        assert_eq!(table.count, 2);
        let k = table.fields.iter().position(|s| s == "doc_id").unwrap();
        let original = &result.report.tables.filtered_documents;
        assert_eq!(
            table.rows[0][k].as_str(),
            Some(original[37].doc_id.as_ref())
        );
        assert_eq!(table.rows[1][k].as_str(), Some(original[2].doc_id.as_ref()));
    }
    let mut wrong = current.clone();
    wrong["formats"] = json!(["json"]);
    assert!(
        result
            .export(&src, &wrong, &Default::default(), &mut |_| {})
            .is_err()
    );
    let large = save("current", "term_document_table", vec!["csv", "json"])?;
    let report = |dir: &Path| -> Result<Value> {
        Ok(serde_json::from_slice(&fs::read(dir.join("report.json"))?)?)
    };
    assert!(result.report.clusters.documents.is_some() && result.report.clusters.terms.is_some());
    let scoped_notes = |table: &str| -> Result<(String, String)> {
        let receipt = save("current", table, vec!["html", "json"])?;
        let dir = directory(&receipt);
        Ok((
            fs::read_to_string(dir.join("report.html"))?,
            report(&dir)?["metadata"]["notes"].to_string(),
        ))
    };
    let (html, notes) = scoped_notes("frequency_table")?;
    for output in [html, notes] {
        for hidden in ["TF-IDF", "球面 K 均值", "散点图", "机构关键词", "PRIVATE-"] {
            assert!(!output.contains(hidden), "frequency notes leaked {hidden}");
        }
    }
    let (html, notes) = scoped_notes("clustering_result")?;
    for output in [html, notes] {
        assert!(output.contains("文档使用球面 K 均值") && output.contains("文档散点图"));
        assert!(!output.contains("关键词使用球面 K 均值"));
    }
    let current = report(&directory(&large))?;
    assert_eq!(current["tables"].as_object().unwrap().len(), 1);
    let count = result.report.tables.term_document_table.len();
    assert!(count > 50);
    assert_eq!(rows(&current["tables"]["term_document_table"]).len(), count);
    assert_eq!(
        fs::read_to_string(directory(&large).join("term_document_table.csv"))?
            .lines()
            .count(),
        count + 1
    );

    let summary = save(
        "summary",
        "filtered_documents",
        vec!["csv", "xlsx", "html", "json"],
    )?;
    let dir = directory(&summary);
    let value = report(&dir)?;
    let html = fs::read_to_string(dir.join("report.html"))?;
    assert!(html.contains("workspace · 快速统计") && !html.contains("测试项目"));
    assert!(html.contains("TF-IDF"));
    for output in [&html, &value["metadata"]["notes"].to_string()] {
        assert!(output.contains("关键词使用球面 K 均值"));
        for hidden in ["文档使用球面 K 均值", "散点图", "机构关键词"] {
            assert!(!output.contains(hidden), "summary notes leaked {hidden}");
        }
    }
    let tables = value["tables"].as_object().unwrap();
    assert_eq!(tables.len(), rows(&summary["tables"]).len());
    assert!(
        tables
            .keys()
            .all(|k| exchange::QuickScope::Summary.includes(k))
    );
    assert!(tables.contains_key("frequency_table") && tables.contains_key("keyword_result"));
    let keywords = rows(&value["tables"]["keyword_result"]);
    assert_eq!(
        keywords.len() as u64,
        meta["project_keyword_count"].as_u64().unwrap()
    );
    assert!(
        keywords
            .iter()
            .all(|r| r["scope"] == "project" && r.get("doc_id").is_none())
    );
    for (i, item) in keywords.iter().enumerate() {
        assert_eq!(item["rank"], i + 1);
        assert_eq!(item["source_fields"], "filtered_tokens");
        assert_eq!(item["document_count"], 60);
    }
    let check = |text: &str| {
        for secret in [
            "PRIVATE-",
            "doc_id",
            "filtered_documents",
            "audit_table",
            "term_document_table",
        ] {
            assert!(!text.contains(secret), "summary leaked {secret}");
        }
    };
    for output in rows(&summary["files"]) {
        let path = field(output, "path");
        if path.ends_with(".xlsx") {
            let mut zip = zip::ZipArchive::new(fs::File::open(path)?)?;
            for i in 0..zip.len() {
                let entry = zip.by_index(i)?;
                if entry.name()?.ends_with(".xml") {
                    check(&std::io::read_to_string(entry)?);
                }
            }
        } else {
            check(&fs::read_to_string(path)?);
        }
    }
    assert_eq!(fs::read_dir(&dir)?.count(), tables.len() + 3);
    let charts = save("summary", "filtered_documents", vec!["png"])?;
    let images = rows(&charts["files"]);
    let plotted = rows(&charts["tables"]);
    assert!(plotted.iter().any(|t| t["key"] == "frequency_table"));
    assert!(
        plotted
            .iter()
            .all(|t| images.iter().any(|f| f["chart_table"] == t["key"]))
    );
    assert!(!plotted.iter().any(|t| t["key"] == "term_year_table"));
    for image in images {
        assert!(plotted.iter().any(|t| image["chart_table"] == t["key"]));
        assert!(fs::read(field(image, "path"))?.starts_with(b"\x89PNG"));
    }
    let full = save("full", "", vec!["json"])?;
    assert_eq!(fs::read_dir(directory(&full))?.count(), 1);
    let complete = report(&directory(&full))?;
    assert_eq!(complete["input_sha256"], meta["input_sha256"]);
    assert_eq!(complete["options"], meta["options"]);
    assert!(complete["options"].to_string().contains("PRIVATE-OLD"));
    assert!(
        meta["result_counts"]["group_compare_table"]
            .as_u64()
            .unwrap_or_default()
            > 0
    );
    assert!(
        rows(&full["tables"])
            .iter()
            .any(|t| t["key"] == "group_compare_table"
                && t["rows"] == meta["result_counts"]["group_compare_table"])
    );
    assert_eq!(rows(&complete["tables"]["audit_table"]).len(), 60);
    assert_eq!(
        complete["tables"]["filtered_documents"][0]["doc_id"],
        "PRIVATE-ID-0"
    );

    let grouped = save("current", "group_compare_table", vec!["csv", "json"])?;
    let selected = report(&directory(&grouped))?;
    assert!(rows(&selected["tables"]["group_compare_table"]).len() > 1);
    assert_eq!(selected["tables"].as_object().unwrap().len(), 1);
    let csv = fs::read_to_string(directory(&grouped).join("group_compare_table.csv"))?;
    assert!(csv.contains("PRIVATE-GROUP-A"));
    let count = meta["result_counts"]["frequency_table"].clone();
    let p = json!({"project_id":"p","input_sha256":meta["input_sha256"],
        "current_chart":{"key":"frequency_table","title":"词频","query":"river","sort":null,
            "sort_label":"原顺序","visible":1,"loaded":count,"total":count,"selected":0,
            "selection":"river","plot":{"kind":"bars","vertical":false,"metric":"词频",
            "bars":[{"name":"river","quantity":"60","value":60,"index":0}]}}});
    let figure = result.export(&src, &p, &Default::default(), &mut |_| {})?;
    let saved = fs::read_to_string(directory(&figure).join("当前图.json"))?;
    assert!(!saved.contains("PRIVATE-") && !saved.contains("institution_keyword_aliases"));
    let saved: Value = serde_json::from_str(&saved)?;
    assert_eq!(saved["view"]["query"], "river");
    assert_eq!(saved["source"]["options"]["tuning"]["frequency_min_tf"], 1);
    assert!(
        saved["source"]["options"]
            .get("cooccurrence_window")
            .is_none()
    );

    let before = fs::read_dir(root.join("exports"))?.count();
    let incomplete = json!({"project_id":"p","input_sha256":meta["input_sha256"],"current_table":"frequency_table"});
    assert!(
        result
            .export(&src, &incomplete, &Default::default(), &mut |_| {})
            .is_err()
    );
    for (scope, key, formats) in [
        ("current", "missing", vec!["csv"]),
        ("current", "similarity_table", vec!["csv"]),
        ("current", "term_document_table", vec!["png"]),
        ("full", "", vec![]),
        ("unknown", "", vec!["xlsx"]),
        ("summary", "", vec!["csv", "other"]),
    ] {
        assert!(save(scope, key, formats).is_err());
    }
    assert_eq!(fs::read_dir(root.join("exports"))?.count(), before);
    Ok(())
}
