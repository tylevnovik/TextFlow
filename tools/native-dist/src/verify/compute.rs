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
    let graph = env.query(
        &[],
        manuals::example(env.dir, "KEYWORDS-GRAPH.md", "", "json")?.as_bytes(),
    )?;
    let ranked = &graph["tables"]["keyword_result"];
    ensure!(
        graph["operations"]["keyword_extraction"]["details"]["keyword_method"] == "topicrank"
            && ranked[0]["keyword"] == "machine learning"
            && ranked[0]["score"] == 0.5
            && ranked[1]["keyword"] == "battery storage"
            && ranked[2]["scope"] == "project",
        "TopicRank example mismatch: {ranked}"
    );
    let terms = env.query(
        &[],
        manuals::example(env.dir, "KEYWORDS-TERMS.md", "", "json")?.as_bytes(),
    )?;
    let project = &terms["tables"]["keyword_result"][3];
    ensure!(
        terms["operations"]["keyword_extraction"]["details"]["keyword_method"] == "nc_value"
            && project["scope"] == "project"
            && project["keyword"] == "solar energy storage"
            && project["score"] == 1.267970,
        "NC-Value example mismatch: {project}"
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
    Ok(
        json!({"yake_top":top,"topicrank_top":ranked[0],"nc_value_top":project,"regex_first_match":true,"regex_chained":true}),
    )
}

const REPORT_CHARTS: [&str; 9] = [
    "frequency",
    "cooccurrence",
    "clusters",
    "document_groups",
    "institution_groups",
    "keyword_clusters",
    "project_keywords",
    "keyword_wordcloud",
    "institution_topic_heatmap",
];

fn check_png(dir: &Path, chart: &str) -> Result<()> {
    let mut signature = [0; 8];
    fs::File::open(dir.join(format!("{chart}.png")))
        .with_context(|| format!("Missing PNG: {chart}"))?
        .read_exact(&mut signature)?;
    ensure!(&signature == b"\x89PNG\r\n\x1a\n", "Invalid PNG: {chart}");
    Ok(())
}

// Run the shipped request again with a separate three-topic model.
// The two original groups and their exports must survive this addition.
fn independent_topics(env: &Sandbox<'_>) -> Result<Value> {
    let mut query = read_json(&env.dir.join("example.json"))?;
    query["options"]["topic_model"] = json!({
        "topic_algorithm":"nmf", "topic_model_k":3, "top_terms_per_topic":6
    });
    env.success(
        env.compute(&["--reports", "--export", "with-topics"])?,
        &serde_json::to_vec(&query)?,
    )?;
    let dir = env.dir.join("with-topics");
    let result = read_json(&dir.join("report.json"))?;
    let mut sizes = json!({});
    for (table, key, count) in [
        ("document_group_summary", "document_groups", 2),
        ("institution_group_summary", "institution_groups", 2),
        ("topic_summary_table", "topics", 3),
    ] {
        let rows = result["tables"][table]
            .as_array()
            .with_context(|| format!("Missing table {table}"))?;
        ensure!(rows.len() == count, "Expected {count} rows in {table}");
        ensure!(
            dir.join(format!("{table}.csv")).metadata()?.len() > 0,
            "Empty {table}"
        );
        check_png(&dir, key)?;
        sizes[table] = count.into();
    }
    Ok(sizes)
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
    for chart in REPORT_CHARTS {
        check_png(dir, chart)?;
    }
    ensure!(
        !dir.join("topics.png").try_exists()?,
        "Unexpected model chart without a topic model"
    );
    let html = fs::read_to_string(dir.join("report.html"))?;
    ensure!(
        html.contains("<svg")
            && html.contains("语料分析报告")
            && !html.to_ascii_lowercase().contains("<script"),
        "Unexpected HTML report"
    );
    Ok(())
}

fn check_pair(result: &Value, method: &str, expected: Option<f64>) -> Result<()> {
    let batch = format!("sparse_{method}_top_k");
    let rows = result["tables"]["similarity_table"]
        .as_array()
        .context("Missing similarity table")?;
    ensure!(
        result["batches"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == &batch))
            && match (expected, rows.as_slice()) {
                (Some(score), [row]) =>
                    row["doc_id_a"] == "A"
                        && row["doc_id_b"] == "B"
                        && row["similarity_method"] == method
                        && row["similarity"] == score,
                (None, []) => true,
                _ => false,
            },
        "COMPUTE.md {method} example mismatch: {rows:?}"
    );
    Ok(())
}

fn worker(env: &Sandbox<'_>) -> Result<Value> {
    let frame = json!({"id":8,"query":{"stage":"filtered","documents":[{"doc_id":"a","filtered_tokens":["city","river","city"]}]}});
    // Run the packaged manual and its two variants in the existing worker.
    let query: Value = serde_json::from_str(&manuals::example(
        env.dir,
        "COMPUTE.md",
        "### 同时提取关键词和比较文档",
        "json",
    )?)?;
    let jaccard = json!({"id":9, "query":query});
    let mut dice = json!({"id":10, "query":query});
    dice["query"]["options"]["similarity_method"] = "dice".into();
    let mut strict = json!({"id":11, "query":query});
    // The unrounded 2/3 falls below its six-decimal display value.
    strict["query"]["options"]["min_similarity"] = 0.666667.into();
    let coverage: Value = serde_json::from_str(&manuals::example(
        env.dir,
        "COMPUTE.md",
        "### 让词频表只列出多篇文档里出现的词",
        "json",
    )?)?;
    let coverage = json!({"id":12,"query":coverage});
    let [failure, ok, jaccard, dice, strict, coverage] = env.frames(&format!(
        "oops\n{frame}\n{jaccard}\n{dice}\n{strict}\n{coverage}\n"
    ))?;
    let tables = &coverage["result"]["tables"];
    ensure!(coverage["id"]==12
        && tables["frequency_table"].as_array().is_some_and(|rows| matches!(rows.as_slice(),[r] if r["term"]=="wind" && r["tf"]==2 && r["df"]==2 && r["ratio"]==0.4))
        && tables["term_document_table"].as_array().is_some_and(|rows|rows.iter().any(|r|r["doc_id"]=="A" && r["term"]=="solar" && r["term_count_in_doc"]==2)),
        "COMPUTE.md frequency filter must leave other projections unchanged: {coverage}");
    ensure!(
        failure.get("error").is_some()
            && ok["id"] == 8
            && ok["result"]["tables"]["frequency_table"][0]["tf"] == 2,
        "Worker recovery failed"
    );
    let terms = &jaccard["result"]["tables"]["keyword_result"];
    let details = &jaccard["result"]["operations"]["keyword_extraction"]["details"];
    ensure!(
        jaccard["id"] == 9
            && dice["id"] == 10
            && strict["id"] == 11
            && details["keyword_method"] == "c_value"
            && details["boundaries"]["gap_count"] == 1
            && terms[0]["doc_id"] == "A"
            && terms[0]["keyword"] == "solar energy"
            && terms[1]["doc_id"] == "B"
            && terms[1]["keyword"] == "solar energy storage"
            && terms[2]["scope"] == "project"
            && terms[2]["keyword"] == "solar energy storage"
            && terms[2]["score"] == 1.584963
            && dice["result"]["tables"]["keyword_result"] == *terms
            && strict["result"]["tables"]["keyword_result"] == *terms,
        "COMPUTE.md combined C-Value example mismatch: {terms}"
    );
    check_pair(&jaccard["result"], "jaccard", Some(0.666667))?;
    check_pair(&dice["result"], "dice", Some(0.8))?;
    check_pair(&strict["result"], "jaccard", None)?;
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
    Ok(json!({
        "c_value_top": terms[2],
        "jaccard": jaccard["result"]["tables"]["similarity_table"][0]["similarity"],
        "dice": dice["result"]["tables"]["similarity_table"][0]["similarity"],
        "threshold_before_rounding": true
    }))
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
        result["document_count"] == 18 && positive(&result["token_count"]),
        "Unexpected JSON example counts"
    );
    let changes: Vec<_> = tables["audit_table"]
        .as_array()
        .context("Missing audit table")?
        .iter()
        .filter(|row| row["rule_entry_id"] == "synonym-01")
        .collect();
    ensure!(
        changes.len() == 12
            && changes
                .iter()
                .all(|row| row["source_term"] == "城市轨道交通"
                    && row["target_term"] == "轨道交通"
                    && row["action"] == "replace")
            && changes.iter().filter(|row| row["doc_id"] == "T08").count() == 3,
        "Unexpected article synonym audit"
    );
    ensure!(
        tables["frequency_table"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["term"] == "轨道交通" && r["tf"] == 12 && r["df"] == 8)
        }),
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
        sizes["document_group_summary"] == 2
            && sizes["institution_group_summary"] == 2
            && sizes["topic_summary_table"] == 0,
        "Unexpected group counts in example.json: {sizes}"
    );
    let closest = &tables["similarity_table"][0];
    ensure!(
        closest["doc_id_a"] == "T10"
            && closest["doc_id_b"] == "T14"
            && closest["institution_a"] == "国务院"
            && closest["institution_b"] == "国务院",
        "Unexpected similarity result: {closest}"
    );
    Ok(sizes)
}

pub(super) fn check(env: &Sandbox<'_>, inference: Value) -> Result<Value> {
    models::without_bundles(env)?;
    let plugin = plugin(env)?;
    let mut native_examples = examples(env)?;
    let sizes = exported_tables(env)?;
    let raw = env.query(&["--input", "example.csv"], &[])?;
    // Unlike raw_text in the JSON query, CSV input includes the title.
    // The first nine titles each add one occurrence of the transit term.
    ensure!(
        raw["document_count"] == 18
            && positive(&raw["token_count"])
            && raw["engine"] == "textflow-compute"
            && raw["tables"]["frequency_table"]
                .as_array()
                .is_some_and(|rows| {
                    rows.iter()
                        .any(|r| r["term"] == "轨道交通" && r["tf"] == 21 && r["df"] == 10)
                })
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
    native_examples["independent_topics"] = independent_topics(env)?;
    native_examples["terms_and_pairs"] = worker(env)?;
    Ok(json!({
        "documents":raw["document_count"],"tokens":raw["token_count"],"engine":raw["engine"],
        "example_json":sizes,"worker_recovery":true,"worker_dictionary":true,
        "plugin":plugin,"native_examples":native_examples,"optional_assets":1,"offline_inference":inference
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn similarity_check_requires_correct_method_pair_and_unrounded_threshold() -> Result<()> {
        let mut result = json!({
            "batches": ["sparse_jaccard_top_k"],
            "tables": {"similarity_table": [{
                "doc_id_a":"A", "doc_id_b":"B", "similarity_method":"jaccard", "similarity":0.666667
            }]}
        });
        check_pair(&result, "jaccard", Some(0.666667))?;
        assert!(check_pair(&result, "jaccard", None).is_err());
        assert!(check_pair(&result, "jaccard", Some(0.8)).is_err());
        result["tables"]["similarity_table"][0]["doc_id_b"] = "C".into();
        assert!(check_pair(&result, "jaccard", Some(0.666667)).is_err());
        result["tables"]["similarity_table"] = json!([]);
        check_pair(&result, "jaccard", None)?;
        assert!(check_pair(&result, "dice", None).is_err());
        Ok(())
    }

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
        for chart in REPORT_CHARTS {
            fs::write(dir.join(format!("{chart}.png")), b"\x89PNG\r\n\x1a\n")?;
        }
        let path = dir.join("report.html");
        fs::write(&path, "语料分析报告<svg/><SCRIPT>alert(1)</SCRIPT>")?;
        assert!(reports(dir).is_err());
        fs::write(path, "语料分析报告<svg/>")?;
        reports(dir)?;
        fs::write(dir.join("institution_groups.png"), b"not a png")?;
        assert!(reports(dir).is_err());
        fs::write(dir.join("institution_groups.png"), b"\x89PNG\r\n\x1a\n")?;
        fs::write(dir.join("topics.png"), b"\x89PNG\r\n\x1a\n")?;
        assert!(reports(dir).is_err());
        Ok(())
    }
}
