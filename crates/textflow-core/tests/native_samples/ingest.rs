//! Desktop submissions use the same requests as these native worker tests.
use super::*;
use serde_json::Value;
use std::fs;
use textflow_core::ingest::{DedupMode, suggested_mapping};

fn confirmation(request: &Value, preview: &Value, mode: DedupMode) -> Value {
    let mut payload = request.clone();
    mode.apply(&mut payload["import_template"]);
    if let Some(templates) = payload
        .get_mut("import_templates")
        .and_then(Value::as_array_mut)
    {
        for template in templates {
            mode.apply(template);
        }
    }
    payload["previewed"] = true.into();
    payload["readers"] = rows(&preview["samples"])
        .iter()
        .map(|s| s["reader"].clone())
        .collect();
    payload["expected_plans"] = rows(&preview["samples"])
        .iter()
        .map(|s| s["plans"][mode.key()].clone())
        .collect();
    payload
}

#[test]
#[ignore = "Uses the bundled native catalog"]
fn duplicate_jsonl_fields_block_preview_and_roll_back_the_entire_import() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let created = call(CreateProject, &json!({"name":"JSONL 重复字段"}))?
        .workspace
        .unwrap();
    let project = created.current_project.unwrap();
    let imported = created.recent_projects[0].path.join("corpus/imported");
    let good = temp.path().join("first.json");
    let late = temp.path().join("late.jsonl");
    fs::write(&good, r#"{"doc_id":"existing","raw_text":"第一份文件"}"#)?;
    let mut lines = (0..520)
        .map(|i| format!("{{\"doc_id\":\"record-{i}\",\"raw_text\":\"正文 {i}\"}}\n"))
        .collect::<String>();
    fs::write(&late, &lines)?;
    let request = json!({
        "project_id":project.id,
        "file_paths":[good,late],
        "import_template":project.import_template,
        "interactive":true,
    });
    let preview = call(InspectSources, &request)?.value;
    assert_eq!(preview["samples"][1]["count"], 520);
    let confirmed = confirmation(&request, &preview, DedupMode::Rows);

    lines.push_str(r#"{"doc_id":"last","raw_text":"末行","year":2021,"year":2023}"#);
    fs::write(&late, lines)?;
    let preview = call(InspectSources, &request)?.value;
    assert_eq!(preview["samples"][0]["count"], 1);
    assert_eq!(preview["samples"][1]["count"], 0);
    let preview_error = preview["samples"][1]["error"].as_str().unwrap();
    assert!(preview_error.contains("JSONL 第 521 行"), "{preview_error}");
    assert!(
        preview_error.contains(r#"重复字段 "year""#),
        "{preview_error}"
    );

    let stale = call(ImportProjectFiles, &confirmed)
        .err()
        .context("confirmation accepted a source changed after preview")?;
    assert!(format!("{stale:#}").contains("预览后已改变"), "{stale:#}");

    // A direct import without a digest reaches the parser after the first
    // source has been inserted inside the transaction.
    let mut direct = request;
    direct["interactive"] = false.into();
    let failure = call(ImportProjectFiles, &direct)
        .err()
        .context("import accepted a duplicate JSONL field")?;
    let error = format!("{failure:#}");
    assert!(error.contains("JSONL 第 521 行"), "{error}");
    assert!(error.contains(r#"重复字段 "year""#), "{error}");

    let reopened = call(OpenProject, &json!({"project_id":project.id}))?
        .workspace
        .unwrap();
    assert_eq!(reopened.current_project.unwrap().source_files.len(), 0);
    assert!(reopened.corpus.is_empty());
    assert_eq!(fs::read_dir(imported)?.count(), 0);
    Ok(())
}

#[test]
#[ignore = "Uses the bundled native catalog"]
fn chosen_columns_drive_preview_import_and_next_template_even_beyond_the_sample() -> Result<()> {
    use textflow_core::ingest::{mapping_slots, revise_with_columns, select_body_column};
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let created = call(CreateProject, &json!({"name":"选择原始列"}))?
        .workspace
        .unwrap();
    let project = created.current_project.unwrap();
    let poll = temp.path().join("问卷.csv");
    fs::write(
        &poll,
        "id,title,A,B,text\n1,甲,满意,满意,谢谢\n2,乙,方便,好用,感谢\n3,丙,差,慢,抱歉\n4,丁,,,客服回复\n",
    )?;
    let mut template = project.import_template;
    select_body_column(&mut template, "A", false);
    let mut request = json!({"project_id":project.id,"file_paths":[poll],"import_template":template,"interactive":true});
    let first = call(InspectSources, &request)?.value;
    let sample = &first["samples"][0];
    assert_eq!(sample["examples"][0]["mapped"]["raw_text"], "满意");
    for mode in DedupMode::ALL {
        assert_eq!(sample["plans"][mode.key()]["empty"], 1);
        assert_eq!(sample["plans"][mode.key()]["kept"], 3);
    }
    let mut form = json!({"body":"A\nB","delimiter":" | ","skip_empty":false});
    for (i, slot) in mapping_slots(&template).iter().enumerate() {
        form[format!("source-{i}")] = if slot["target_field"] == "title" {
            "".into()
        } else {
            slot["source_field"].clone()
        };
    }
    template = revise_with_columns(&template, &form, rows(&sample["fields"]))?;
    request["import_template"] = template.clone();
    let preview = call(InspectSources, &request)?.value;
    let planned = &preview["samples"][0];
    let example = &planned["examples"][0]["mapped"];
    assert_eq!(example["title"], "问卷");
    assert_eq!(example["raw_text"], "满意 | 满意");
    assert_eq!(
        planned["plans"]["none"]["validation_issues"][0]["reason"],
        "empty_raw_text"
    );
    let saved = call(
        ImportProjectFiles,
        &confirmation(&request, &preview, DedupMode::Rows),
    )?
    .workspace
    .unwrap();
    assert_eq!(saved.corpus.len(), 3);
    let row = &saved.corpus[0];
    assert_eq!(row["raw_text"], example["raw_text"]);
    assert_eq!(row["title"], example["title"]);
    assert_eq!(row["extra_metadata"]["_body_fields"], json!(["A", "B"]));
    assert_eq!(row["extra_metadata"]["_title_origin"], "filename");
    let project = saved.current_project.unwrap();
    assert_eq!(
        project.import_template["text_build"],
        template["text_build"]
    );
    assert_eq!(
        project.source_files[0]["import_template"]["text_build"],
        template["text_build"]
    );
    Ok(())
}

#[test]
#[ignore = "Uses the bundled native catalog"]
fn survey_modes_match_preview_and_keep_original_row_evidence() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let poll = temp.path().join("问卷.csv");
    fs::write(
        &poll,
        "doc_id,评价内容,year,institution\nA1,满意,2023,一店\nA2,满意,2024,二店\nA3,满意,2025,三店\nA4,满意,2025,二店\nA5,不满意,2025,三店\nA6,不满意,2025,三店\n",
    )?;
    for mode in DedupMode::ALL {
        let created = call(CreateProject, &json!({"name":mode.label()}))?
            .workspace
            .unwrap();
        let root = &created.recent_projects[0].path;
        let project = created.current_project.unwrap();
        let mut request = json!({"project_id":project.id,"file_paths":[poll],"import_template":project.import_template,"interactive":true});
        let first = call(InspectSources, &request)?.value;
        assert_eq!(first["samples"][0]["plans"]["none"]["kept"], 0);
        assert_eq!(
            first["samples"][0]["suggested_template"]["text_build"]["fields"],
            json!(["评价内容"])
        );
        let empty = confirmation(&request, &first, mode);
        assert!(call(ImportProjectFiles, &empty).is_err());
        request["import_template"] =
            suggested_mapping(&project.import_template, &first["samples"][0]).unwrap();
        let preview = call(InspectSources, &request)?.value;
        let plans = &preview["samples"][0]["plans"];
        assert_eq!(plans["raw_hash"]["kept"], 2);
        assert_eq!(plans["doc_id"]["kept"], 6);
        assert_eq!(plans["none"]["kept"], 6);
        assert_eq!(
            plans["raw_hash"]["validation_issues"][0]["retained_doc_id"],
            "A1"
        );
        let payload = confirmation(&request, &preview, mode);
        let reply = call(ImportProjectFiles, &payload)?;
        let ws = reply.workspace.unwrap();
        let source = &reply.value["source_files"][0];
        assert_eq!(DedupMode::of(&source["import_template"]), mode);
        assert_eq!(ws.corpus[0]["raw_text"], "满意");
        if mode == DedupMode::Text {
            assert_eq!(ws.corpus.len(), 2);
            let audit = fs::read_to_string(root.join(field(source, "decision_log")))?;
            let items = audit
                .lines()
                .map(serde_json::from_str::<Value>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(items.len(), 4);
            assert_eq!(items[0]["doc_id"], "A2");
            assert_eq!(items[0]["retained_row"], 1);
            assert_eq!(items[3]["retained_row"], 5);
            assert_eq!(items[3]["retained_doc_id"], "A5");
            assert!(!audit.contains("满意"));
        } else {
            assert_eq!(ws.corpus.len(), 6);
            assert_eq!(ws.corpus[1]["institution"], "二店");
            assert_eq!(ws.corpus[1]["year"], 2024);
            assert_eq!(ws.corpus[1]["doc_id"], "A2");
        }
        let append = call(InspectSources, &request)?.value;
        let again = &append["samples"][0]["plans"];
        assert_eq!(again["raw_hash"]["kept"], 0);
        assert_eq!(again["doc_id"]["kept"], 6 - ws.corpus.len());
        assert_eq!(again["none"]["kept"], 6);
        assert_eq!(again["none"]["renamed"], ws.corpus.len());
        assert_eq!(again["raw_hash"]["validation_issues"][0]["retained_row"], 1);
    }
    Ok(())
}

#[test]
#[ignore = "Uses the bundled native catalog"]
fn independent_mappings_block_unresolved_files_and_count_rows_after_the_sample() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let created = call(CreateProject, &json!({"name":"混合来源"}))?
        .workspace
        .unwrap();
    let root = &created.recent_projects[0].path;
    let project = created.current_project.unwrap();
    let a = temp.path().join("a.csv");
    let b = temp.path().join("b.csv");
    let c = temp.path().join("c.csv");
    fs::write(
        &a,
        "id,title,text\na1,站点,轨道交通\na2,终点,换乘\na3,夜间,等候\na4,通勤,步行\n",
    )?;
    fs::write(
        &b,
        "编号,标题,年份,机构,摘要\nb1,路线,2024,实验组,公交车\nb2,线路,2025,实验组,地铁\nb3,换车,2026,实验组,小路\nb4,出发,2027,实验组,单车\n",
    )?;
    fs::write(&c, "id,text\nc1,\nc2,\nc3,\nc4,只有第四条有正文\n")?;
    let mut request = json!({"project_id":project.id,"file_paths":[a,b,c],"import_template":project.import_template,"interactive":true});
    let first = call(InspectSources, &request)?.value;
    let samples = rows(&first["samples"]);
    assert_eq!(samples[0]["plans"]["raw_hash"]["kept"], 4);
    assert_eq!(samples[1]["plans"]["raw_hash"]["kept"], 0);
    assert_eq!(samples[2]["plans"]["raw_hash"]["kept"], 1);
    let late = &samples[2]["plans"]["raw_hash"]["first_kept"];
    assert_eq!(late["row"], 4);
    assert_eq!(late["excerpt"], "只有第四条有正文");
    assert!(
        call(
            ImportProjectFiles,
            &confirmation(&request, &first, DedupMode::Text)
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(root.join("corpus/imported"))?.count(), 0);
    let revised = suggested_mapping(&project.import_template, &samples[1]).unwrap();
    request["import_templates"] =
        json!([project.import_template, revised, project.import_template]);
    let preview = call(InspectSources, &request)?.value;
    assert_eq!(preview["samples"][0]["examples"], samples[0]["examples"]);
    assert_eq!(preview["samples"][1]["plans"]["raw_hash"]["kept"], 4);
    let payload = confirmation(&request, &preview, DedupMode::Text);
    let mut stale = payload.clone();
    stale["expected_plans"][2]["kept"] = 2.into();
    assert!(call(ImportProjectFiles, &stale).is_err());
    assert_eq!(fs::read_dir(root.join("corpus/imported"))?.count(), 0);
    assert!(!fs::read_dir(root.join("metadata"))?.any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|e| e == "jsonl")
    }));
    let reply = call(ImportProjectFiles, &payload)?;
    let ws = reply.workspace.unwrap();
    assert_eq!(ws.corpus.len(), 9);
    assert_eq!(ws.corpus[4]["doc_id"], "b1");
    assert_eq!(ws.corpus[4]["institution"], "实验组");
    assert_eq!(ws.corpus[4]["raw_text"], "路线\n\n公交车");
    assert_eq!(ws.corpus[8]["raw_text"], "只有第四条有正文");
    let saved = &ws.current_project.unwrap().source_files;
    assert_eq!(
        saved[1]["import_template"]["text_build"]["fields"],
        json!(["标题", "摘要"])
    );
    assert_eq!(saved[2]["import_summary"]["empty"], 3);
    Ok(())
}

#[test]
#[ignore = "Uses the bundled native catalog"]
fn feedback_ids_generate_copies_without_changing_meaning_or_hiding_late_conflicts() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let created = call(CreateProject, &json!({"name":"反馈"}))?
        .workspace
        .unwrap();
    let project = created.current_project.unwrap();
    let root = &created.recent_projects[0].path;
    let survey = temp.path().join("feedback.csv");
    let mut data = String::from(
        "编号,门店,提交时间,打分,评价内容,客服回复\n001,城东,2024-12-01,5,速度快,谢谢\n002,城南,2024-12-02,1,速度慢,已转交\n003,城东,2025-01-02,2,闪退,重装\n004,城南,2025-01-03,3,,请补充\n005,城西,2025-02-03,4,续航好,感谢\n005,城西,2025-02-03,4,续航好,感谢\n006,城西,未知,4,快充,谢谢\n007,城东,2025-03-04,1,贵,已转交\n008,城南,2025-04-02,3,退款,抱歉\n",
    );
    fs::write(&survey, &data)?;
    let mut request = json!({"project_id":project.id,"file_paths":[survey],"import_template":project.import_template,"interactive":true});
    let first = call(InspectSources, &request)?.value;
    request["import_template"] =
        suggested_mapping(&project.import_template, &first["samples"][0]).unwrap();
    let preview = call(InspectSources, &request)?.value;
    let report = &preview["samples"][0]["plans"]["raw_hash"];
    assert_eq!(report["kept"], 7);
    assert_eq!(report["empty"], 1);
    assert_eq!(report["duplicate_text"], 1);
    data.push_str("005~2,城西,2024,4,已占用编号,谢谢\n");
    for i in 0..12 {
        data.push_str(&format!("005,城西,2024,4,另一次评价{i},谢谢\n"));
    }
    data.push_str(",城西,2024,4,一样的回复,谢谢\n,城西,2024,4,一样的回复,谢谢\n");
    fs::write(&survey, &data)?;
    let preview = call(InspectSources, &request)?.value;
    let plans = &preview["samples"][0]["plans"];
    assert_eq!(plans["doc_id"]["generated"], 2);
    assert_eq!(plans["doc_id"]["duplicate_id"], 13);
    let reply = call(
        ImportProjectFiles,
        &confirmation(&request, &preview, DedupMode::Rows),
    )?;
    let ws = reply.workspace.unwrap();
    assert_eq!(ws.corpus.len(), 23);
    assert_eq!(ws.corpus[0]["doc_id"], "001");
    assert_eq!(ws.corpus[0]["year"], 2024);
    assert_eq!(ws.corpus[0]["institution"], "城东");
    assert_eq!(ws.corpus[0]["extra_metadata"]["打分"], "5");
    assert_eq!(ws.corpus[4]["doc_id"], "005~2");
    assert_eq!(
        ws.corpus[4]["extra_metadata"]["_source_original_doc_id"],
        "005"
    );
    assert_eq!(ws.corpus[4]["raw_text"], "续航好");
    assert_eq!(ws.corpus[8]["doc_id"], "005~2~2");
    assert_ne!(ws.corpus[21]["doc_id"], ws.corpus[22]["doc_id"]);
    assert_eq!(ws.corpus[21]["raw_text"], ws.corpus[22]["raw_text"]);
    let log =
        fs::read_to_string(root.join(field(&reply.value["source_files"][0], "decision_log")))?;
    assert_eq!(log.lines().count(), 16);
    assert_eq!(rows(&reply.value["renamed_ids"]).len(), 10);
    Ok(())
}
