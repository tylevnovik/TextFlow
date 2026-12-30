//! Regression fixtures for the Studio import → quick statistics → saved
//! workflow → concordance path. Use fresh projects so their sources cannot
//! share a filename, an old import mapping or a cached report.
use super::*;
use serde_json::Value;
use textflow_core::concordance::Target;

const FEEDBACK: &str = concat!(
    "编号,门店,提交时间,打分,评价内容,客服回复\n",
    "001,城东,2024-12-01,5,充电速度很快，续航也不错！,谢谢支持\n",
    "002,城南,2024-12-02,1,续航很差，冬天电量掉得快。,已转交\n",
    "003,城东,2025-01-02,2,充电慢，App 还闪退。,请重新安装\n",
    "004,城南,2025-01-03,3,,请补充评价\n",
    "005,城西,2025-02-03,4,续航不错，但 App 太卡了。,感谢反馈\n",
    "005,城西,2025-02-03,4,续航不错，但 App 太卡了。,感谢反馈\n",
    "006,城西,未知,4,快充好用，充电真的快。,谢谢支持\n",
    "007,城东,2025-03-04,1,贵！,已转交\n",
    "008,城南,2025-04-02,3,\"退货,退款等了七天。\n不会回购。\",很抱歉\n",
);
const PAPER: &str =
    "标题,摘要,关键词,机构,年份\nSentinel,solar battery storage,Hydrology,甲大学;乙公司,2024\n";

fn import(
    studio: &mut Session,
    dir: &Path,
    name: &str,
    csv: &str,
    mappings: &[(&str, &str)],
) -> Result<Workspace> {
    let ws = studio
        .execute(CreateProject, &json!({"name":name}), |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.unwrap();
    let path = dir.join(format!("{name}.csv"));
    fs::write(&path, csv)?;
    let fields = mappings
        .iter()
        .map(|(k, v)| json!({"source_field":k,"target_field":v}))
        .collect::<Vec<_>>();
    let mut request = json!({"project_id":project.id,"file_paths":[path],"interactive":true,
        "import_template":{"field_mappings":fields,"text_build":{"fields":["raw_text"]}}});
    let preview = studio.execute(InspectSources, &request, |_| {})?.value;
    request["readers"] = json!([preview["samples"][0]["reader"]]);
    request["previewed"] = true.into();
    Ok(*studio
        .execute(ImportProjectFiles, &request, |_| {})?
        .workspace
        .unwrap())
}

fn quick(
    studio: &mut Session,
    ws: &Workspace,
    method: &str,
    title: bool,
    keywords: bool,
) -> Result<(Value, Value)> {
    let ids = ws
        .corpus
        .iter()
        .map(|doc| field(doc, "doc_id"))
        .collect::<Vec<_>>();
    let project = &ws.current_project.as_ref().unwrap().id;
    let meta = studio.call(
        QuickAnalyze,
        &json!({"project_id":project,"doc_ids":ids,"options":{
            "include_tokens":true,"preview_stages":true,"keywords":true,"keyword_method":method,
            "tuning":{"yake_include_title":title,"yake_include_keywords":keywords}
        }}),
        |_| {},
    )?;
    let table = studio.call(
        LoadQuickTable,
        &json!({"project_id":project,
        "input_sha256":meta["input_sha256"],"key":"keyword_result"}),
        |_| {},
    )?;
    Ok((meta, table["rows"].clone()))
}

#[test]
#[ignore = "requires the sealed native workflow catalog"]
fn renaming_the_same_survey_never_changes_a_keyword_rank_score_or_coverage() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut studio = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
    studio.execute(LoadWorkspace, &json!({}), |_| {})?;
    let mut reference = None;
    for file in ["feedback", "oranges"] {
        let ws = import(
            &mut studio,
            temp.path(),
            file,
            FEEDBACK,
            &[
                ("编号", "doc_id"),
                ("评价内容", "raw_text"),
                ("提交时间", "year"),
                ("门店", "institution"),
                ("打分", "category_or_tag"),
            ],
        )?;
        assert_eq!(ws.corpus.len(), 7);
        assert!(ws.corpus.iter().all(
            |doc| doc["title"] == file && doc["extra_metadata"]["_title_origin"] == "filename"
        ));
        for method in ["yake", "auto"] {
            let (meta, table) = quick(&mut studio, &ws, method, true, true)?;
            let details = &meta["operations"]["keyword_extraction"]["details"];
            assert_eq!(details["keyword_method"], "yake");
            assert_eq!(details["synthetic_titles_excluded"], 7);
            assert_eq!(details["source_document_counts"]["title"], 0);
            assert!(meta["keyword_sources"][0]["title"].is_null());
            assert!(
                rows(&table)
                    .iter()
                    .any(|r| r["scope"] == "project" && r["document_count"].as_u64().is_some())
            );
            assert!(
                rows(&table)
                    .iter()
                    .all(|r| r["source_fields"] == "filtered_tokens"
                        && !field(r, "keyword").contains(file))
            );
            assert_eq!(reference.get_or_insert_with(|| table.clone()), &table);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the sealed native workflow catalog"]
fn paper_keywords_and_context_are_field_local_in_quick_and_saved_runs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut studio = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
    studio.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = import(
        &mut studio,
        temp.path(),
        "paper",
        PAPER,
        &[
            ("标题", "title"),
            ("摘要", "raw_text"),
            ("关键词", "keyword_field"),
            ("机构", "institution"),
            ("年份", "year"),
        ],
    )?;
    let project = ws.current_project.as_ref().unwrap();
    let id = &project.id;
    assert_eq!(ws.corpus[0]["raw_text"], "solar battery storage");
    let (meta, body) = quick(&mut studio, &ws, "yake", false, false)?;
    assert!(
        meta["keyword_sources"][0]["title"].is_null()
            && meta["keyword_sources"][0]["keyword_field"].is_null()
    );
    assert_eq!(body[0]["keyword"], "solar battery storage");
    assert!(
        rows(&body)
            .iter()
            .all(|r| r["source_fields"] == "filtered_tokens")
    );
    let (meta, table) = quick(&mut studio, &ws, "auto", true, true)?;
    assert_eq!(meta["keyword_sources"][0]["title"], "Sentinel");
    assert_eq!(meta["keyword_sources"][0]["keyword_field"], "Hydrology");
    let evidence = |s: &mut Session, table: &Value, reference: Value| -> Result<()> {
        for (at, row) in rows(table).iter().enumerate() {
            let (name, original) = match field(row, "source_fields") {
                "title" => ("标题", "Sentinel"),
                "keyword_field" => ("导入关键词 · 关键词", "Hydrology"),
                "filtered_tokens" => ("正文 · 摘要", "solar battery storage"),
                _ => anyhow::bail!("unexpected field for {row}"),
            };
            assert!(
                original.to_lowercase().contains(field(row, "keyword")),
                "{row}"
            );
            if !matches!(
                field(row, "keyword"),
                "sentinel" | "hydrology" | "solar battery storage"
            ) {
                continue;
            }
            let target = Target::for_row("keyword_result", row).unwrap();
            let mut p = reference.clone();
            p["target"] = json!(target);
            p["result_key"] = "keyword_result".into();
            p["project_id"] = id.clone().into();
            let data = s.execute(Concordance, &p, |_| {})?.concordance.unwrap();
            assert_eq!(data.documents.len(), 1, "{row}");
            let passage = &data.documents[0];
            assert_eq!(passage.keyword_source, name);
            assert_eq!(passage.original, original);
            assert_eq!(passage.positions, [0]);
            assert_eq!(
                passage.hit_end(0),
                field(row, "keyword").split_whitespace().count()
            );
            assert_eq!(passage.snippet(0, None, 120).text, original);
            if reference["run_id"].is_string() {
                let proof = s.call(
                    TraceEvidence,
                    &json!({"project_id":id,"run_id":reference["run_id"],
                    "result_key":"keyword_result","index":at}),
                    |_| {},
                )?;
                assert_eq!(proof["row_count"], 1, "{row}: {proof}");
                let r = &proof["rows"][0];
                assert_eq!(r["context"], original);
                assert_eq!(r["raw_text"], original);
                assert_eq!(r["keyword_source"], name);
                assert_eq!(r["contribution"], 1);
            }
            if row["scope"] == "project" && row["keyword"] == "hydrology" {
                let file = s.call(
                    ExportConcordance,
                    &json!({"project_id":id,"handle":data.handle}),
                    |_| {},
                )?;
                let csv = fs::read_to_string(file["files"][0]["path"].as_str().unwrap())?;
                assert!(
                    csv.contains("候选来源")
                        && csv.contains("来源原文片段")
                        && csv.contains(name)
                        && csv.contains(original)
                );
            }
        }
        for expected in ["sentinel", "hydrology", "solar battery storage"] {
            assert!(
                rows(table)
                    .iter()
                    .any(|row| row["keyword"] == expected && row["scope"] == "project")
            );
        }
        Ok(())
    };
    evidence(
        &mut studio,
        &table,
        json!({"input_sha256":meta["input_sha256"]}),
    )?;

    let mut flow = ws.workflow().unwrap().clone();
    flow.nodes.clear();
    flow.edges.clear();
    let mut add = |kind| flow.add(ws.definition(kind).unwrap(), Default::default());
    let (input, split, filter, keywords) = (
        add("corpus_input"),
        add("tokenize"),
        add("filter_terms"),
        add("keyword_extraction"),
    );
    flow.node_mut(&keywords).unwrap().config["keyword_method"] = "yake".into();
    let compat = &ws.port_compatibility;
    flow.connect(&input, "corpus", &split, "corpus_in", compat)?;
    flow.connect(&split, "token_corpus", &filter, "token_corpus_in", compat)?;
    flow.connect(
        &filter,
        "filtered_token_corpus",
        &keywords,
        "token_corpus_in",
        compat,
    )?;
    studio.execute(SaveProject, &project.workflow_patch(&flow), |_| {})?;
    let saved = studio
        .execute(
            RunWorkflow,
            &json!({"project_id":id,"execution_mode":"rust","run_mode":"full"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let stored = studio.call(
        LoadResult,
        &json!({"project_id":id,"key":"keyword_result"}),
        |_| {},
    )?;
    let history = saved.latest().context("no archived run")?;
    // A later edit must not leak into the archived source excerpt.
    studio.execute(
        UpdateCorpusDocument,
        &json!({"project_id":id,"document":{
            "doc_id":ws.corpus[0]["doc_id"],"title":"changed","keyword_field":"different"
        }}),
        |_| {},
    )?;
    evidence(
        &mut studio,
        &stored["rows"],
        json!({"run_id":history["run_id"]}),
    )?;
    Ok(())
}
