use super::*;

fn plugin(env: &Sandbox<'_>) -> Result<Value> {
    let module = "term-share.wasm";
    let sha = digest(&env.dir.join(module))?;
    let info = env.query(&["--plugin-info", module], &[])?;
    let manifest = &info["manifest"];
    let keys = manifest["params"]
        .as_array()
        .context("WASM plugin parameters missing")?
        .iter()
        .map(|p| p["key"].as_str().unwrap_or_default())
        .collect::<BTreeSet<_>>();
    ensure!(
        info["sha256"] == sha
            && manifest["id"] == "studio.term-share"
            && manifest["name"] == "词频占比"
            && keys == BTreeSet::from(["min_tf", "show_count"]),
        "Unexpected plugin manifest: {info}"
    );
    let query = json!({
        "stage":"filtered",
        "documents":[{"doc_id":"a","filtered_tokens":["河","桥","河","河"]}],
        "options":{"table_steps":[{
            "inputs":{"table_in":"frequency_table"},
            "action":{"step":"wasm_table","config":{
                "sha256":sha,"ordinal":1,"label":"词频占比","params":{"min_tf":2,"show_count":true}
            }}
        }]}
    });
    let input = serde_json::to_vec(&query)?;
    let denied = env.execute(env.compute(&[])?, &input)?;
    let error = String::from_utf8_lossy(&denied.stderr);
    ensure!(
        !denied.status.success() && error.contains(&sha) && error.contains("--plugin"),
        "Expected explicit plugin authorization: {error}"
    );
    let expected = json!([{"term":"河","tf":3,"share_percent":75.0}]);
    let result = env.query(&["--plugin", module], &input)?;
    ensure!(
        result["tables"]["wasm_table"] == expected,
        "Unexpected plugin table"
    );
    let frame = format!("{}\n", json!({"id":42,"query":query}));
    let [rejected] = env.frames(&frame)?;
    ensure!(
        rejected["id"] == 42 && rejected.get("error").is_some() && rejected.get("result").is_none(),
        "Plugin enabled implicitly in worker"
    );
    let accepted = env.query(&["--plugin", module, "--stdio"], frame.as_bytes())?;
    ensure!(
        accepted["id"] == 42 && accepted["result"]["tables"]["wasm_table"] == expected,
        "Worker plugin result mismatch"
    );
    Ok(json!({"id":manifest["id"],"sha256":sha,"explicit_only":true,"worker":true}))
}

fn examples(env: &Sandbox<'_>) -> Result<Value> {
    let keywords = env.query(
        &[],
        manuals::example(env.dir, "YAKE.md", "", "json")?.as_bytes(),
    )?;
    let details = &keywords["operations"]["keyword_extraction"]["details"];
    let top = &keywords["tables"]["keyword_result"][0];
    ensure!(
        details["keyword_method"] == "yake"
            && details["fallback_documents"] == 0
            && top["scope"] == "doc"
            && top["keyword"] == "blue sky"
            && top["score"] == 0.952922,
        "YAKE example mismatch: {details} {top}"
    );
    let mut rules: Value =
        serde_json::from_str(&manuals::example(env.dir, "REGEX.md", "", "json")?)?;
    for (first, marker) in [(true, "id"), (false, "code")] {
        rules["options"]["first_match"] = first.into();
        let out = env.query(&[], &serde_json::to_vec(&rules)?)?;
        let audit = out["tables"]["audit_table"]
            .as_array()
            .context("Missing regex audit")?;
        let mut hits = BTreeMap::new();
        for record in audit {
            let rule = record["rule_entry_id"]
                .as_str()
                .context("Missing rule ID")?;
            let count = record["occurrences"]
                .as_u64()
                .context("Missing occurrence count")?;
            ensure!(
                hits.insert(rule, count).is_none(),
                "Duplicate regex rule in audit"
            );
        }
        let mut expected = BTreeMap::from([("number", 2)]);
        if !first {
            expected.insert("label", 2);
        }
        let text = &out["stage_previews"][0]["normalized_text"];
        ensure!(
            hits == expected
                && text == &format!("编号 {marker}_123 号 编号 {marker}_7 号 其他32号"),
            "Regex example mismatch for first_match={first}: {text} {hits:?}"
        );
    }
    Ok(json!({"yake_top":top,"regex_first_match":true,"regex_chained":true}))
}

fn model_catalog(env: &Sandbox<'_>) -> Result<usize> {
    let catalog = env.query(&["--models"], &[])?;
    let models = catalog["models"]
        .as_array()
        .context("Missing model catalog")?;
    ensure!(
        models.len() == 9 && models.iter().all(|m| m["state"] == "missing"),
        "Expected eight models and acceleration, all uninstalled"
    );
    ensure!(
        Path::new(
            catalog["directory"]
                .as_str()
                .context("Missing model directory")?
        ) == env.models(),
        "Unexpected model directory"
    );
    let trial = env.execute(
        env.compute(&["--input", "example.csv", "--embed", "bge-small-zh-v1.5"])?,
        &[],
    )?;
    let error = String::from_utf8_lossy(&trial.stderr);
    ensure!(
        !trial.status.success() && error.contains("尚未安装"),
        "Missing-model error mismatch: {error}"
    );
    manuals::no_models(&env.models())?;
    Ok(models.len())
}

fn reports(dir: &Path) -> Result<()> {
    let mut book = zip::ZipArchive::new(fs::File::open(dir.join("tables.xlsx"))?)?;
    let mut has_sheet = false;
    for index in 0..book.len() {
        let mut item = book.by_index(index)?;
        has_sheet |= item.name()? == "xl/worksheets/sheet12.xml";
        // Reading to EOF checks each ZIP entry's CRC.
        io::copy(&mut item, &mut io::sink())?;
    }
    ensure!(has_sheet, "Missing worksheet 12");
    for chart in [
        "frequency",
        "cooccurrence",
        "clusters",
        "topics",
        "keyword_clusters",
        "project_keywords",
        "keyword_wordcloud",
        "institution_topic_heatmap",
    ] {
        let mut signature = [0; 8];
        fs::File::open(dir.join(format!("{chart}.png")))?.read_exact(&mut signature)?;
        ensure!(&signature == b"\x89PNG\r\n\x1a\n", "Invalid PNG: {chart}");
    }
    let html = fs::read_to_string(dir.join("report.html"))?;
    ensure!(
        html.contains("<svg")
            && html.contains("语料分析报告")
            && !html.to_ascii_lowercase().contains("<script"),
        "Unexpected HTML report"
    );
    Ok(())
}

fn worker(env: &Sandbox<'_>) -> Result<()> {
    let frame = json!({"id":8,"query":{"stage":"filtered","documents":[{"doc_id":"a","filtered_tokens":["city","river","city"]}]}});
    let [failure, ok] = env.frames(&format!("oops\n{frame}\n"))?;
    ensure!(
        failure.get("error").is_some()
            && ok["id"] == 8
            && ok["result"]["tables"]["frequency_table"][0]["tf"] == 2,
        "Worker recovery failed"
    );
    let example = manuals::example(env.dir, "COMPUTE.md", "## 多次查询共用词表", "jsonl")?;
    let frames = example
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    ensure!(
        frames.len() == 4 && frames[1]["rules_sha256"].is_string(),
        "Invalid dictionary session example"
    );
    let [loaded, before, cleared, after] = env.frames(&format!("{example}\n"))?;
    ensure!(
        loaded["rules_sha256"] == frames[1]["rules_sha256"]
            && loaded["rule_count"] == 1
            && before["result"]["token_count"] == 3
            && cleared["cleared"] == true
            && after["result"]["token_count"] == 5,
        "Dictionary session example failed"
    );
    Ok(())
}

fn exported_tables(env: &Sandbox<'_>) -> Result<Value> {
    env.success(
        env.compute(&["--input", "example.json", "--export", "study"])?,
        &[],
    )?;
    let dir = env.dir.join("study");
    let result = read_json(&dir.join("report.json"))?;
    let tables = &result["tables"];
    ensure!(
        result["document_count"] == 2 && positive(&result["token_count"]),
        "Unexpected JSON example counts"
    );
    ensure!(
        tables["audit_table"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["rule_entry_id"] == "synonym-01")),
        "Missing synonym audit"
    );
    ensure!(
        tables["frequency_table"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["term"] == "轨道交通" && r["tf"] == 3)),
        "Unexpected JSON example terms"
    );
    let mut sizes = json!({});
    for (name, table) in tables.as_object().context("Missing example tables")? {
        sizes[name] = table
            .as_array()
            .with_context(|| format!("Expected table {name}"))?
            .len()
            .into();
    }
    for name in ANALYSIS_TABLES {
        ensure!(
            positive(&sizes[name]) && dir.join(format!("{name}.csv")).metadata()?.len() > 0,
            "Missing or empty {name}"
        );
    }
    ensure!(
        tables["similarity_table"][0]["institution_b"] == "环境研究室",
        "Unexpected similarity result"
    );
    Ok(sizes)
}

pub(super) fn check(env: &Sandbox<'_>) -> Result<Value> {
    manuals::check(env, false, false)?;
    let count = model_catalog(env)?;
    let plugin = plugin(env)?;
    let native_examples = examples(env)?;
    let sizes = exported_tables(env)?;
    let raw = env.query(&["--input", "example.csv"], &[])?;
    ensure!(
        raw["document_count"] == 18
            && positive(&raw["token_count"])
            && raw["engine"] == "textflow-compute"
            && raw["tables"]["similarity_table"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "Unexpected default CSV analysis"
    );
    env.success(
        env.compute(&[
            "--input",
            "example.csv",
            "--all",
            "--reports",
            "--export",
            "complete",
        ])?,
        &[],
    )?;
    reports(&env.dir.join("complete"))?;
    worker(env)?;
    Ok(json!({
        "documents":raw["document_count"],"tokens":raw["token_count"],"engine":raw["engine"],
        "example_json":sizes,"worker_recovery":true,"worker_dictionary":true,
        "plugin":plugin,"native_examples":native_examples,"optional_assets":count,"no_bundled_models":true
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn exported_reports_require_workbook_charts_and_static_html() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut book = zip::ZipWriter::new(fs::File::create_new(dir.join("tables.xlsx"))?);
        book.start_file(
            "xl/worksheets/sheet12.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        book.write_all(b"<worksheet/>")?;
        book.finish()?;
        for chart in [
            "frequency",
            "cooccurrence",
            "clusters",
            "topics",
            "keyword_clusters",
            "project_keywords",
            "keyword_wordcloud",
            "institution_topic_heatmap",
        ] {
            fs::write(dir.join(format!("{chart}.png")), b"\x89PNG\r\n\x1a\n")?;
        }
        let path = dir.join("report.html");
        fs::write(&path, "语料分析报告<svg/><SCRIPT>alert(1)</SCRIPT>")?;
        assert!(reports(dir).is_err());
        fs::write(path, "语料分析报告<svg/>")?;
        reports(dir)?;
        fs::write(dir.join("topics.png"), b"not a png")?;
        assert!(reports(dir).is_err());
        Ok(())
    }
}
