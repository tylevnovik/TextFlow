//! Persist a filtered, ordered quick run as an independent Studio workflow.
use super::*;
use textflow_core::model::{field, rows};

#[test]
#[ignore = "requires the sealed Studio resources"]
fn quick_draft_reopens_with_the_same_order_rules_and_actual_results() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let config = Config::for_workspace(temp.path().join("projects-root"))?;
    let mut session = Session::new(config.clone());
    execute(&mut session, LoadWorkspace, json!({}))?;
    let mut ws = execute(
        &mut session,
        CreateProject,
        json!({"name":"三篇城东","empty":true}),
    )?
    .workspace
    .unwrap();
    let original = ws.workflow().unwrap().clone();
    let id = ws.current_project.as_ref().unwrap().id.clone();
    for (i, text) in [
        "充电 公园",
        "充电 城西",
        "公园 路灯",
        "充电 城西",
        "充电 城西",
        "停车",
        "充电 路灯",
    ]
    .into_iter()
    .enumerate()
    {
        let title = format!(
            "{}-{:03}",
            if matches!(i, 0 | 2 | 6) {
                "城东"
            } else {
                "其他"
            },
            i + 1
        );
        ws = execute(
            &mut session,
            UpdateCorpusDocument,
            json!({"project_id":id,"document":{
                "title":title,"raw_text":text,"year":2025,"institution":"甲校|甲大学|乙集团"
            }}),
        )?
        .workspace
        .unwrap();
    }
    let selected = ws
        .corpus
        .iter()
        .rev()
        .filter(|d| field(d, "title").starts_with("城东"))
        .map(|d| field(d, "doc_id").to_owned())
        .collect::<Vec<_>>();
    assert_eq!((selected.len(), ws.corpus.len()), (3, 7));
    let quick = execute(&mut session,QuickAnalyze,json!({"project_id":id,"doc_ids":selected,"include_dictionary":true,
        "options":{"min_term_frequency":2,"min_token_length":2,"include_tokens":true,"preview_stages":true,
            "keywords":true,"feature_terms":true,"keyword_method":"positionrank","top_k_per_doc":2,
            "similarity":true,"similarity_method":"dice","document_clusters":true,"keyword_clusters":true,
            "institution_topics":true,"institution_keywords":true,"cluster_k":2,
            "min_cooccurrence":1,
            "tuning":{"cooccurrence_unit":"sentence","cooccurrence_score":"npmi",
                "institution_keyword_counting":"fractional","institution_topic_counting":"fractional",
                "institution_keyword_delimiters":"|","institution_topic_delimiters":"|",
                "institution_keyword_aliases":"甲校=甲大学","institution_topic_aliases":"甲校=甲大学",
                "rank_window":5,"rank_damping":0.72,"rank_iterations":80,"term_support":1}}
    }))?.value;
    let mut tables = Vec::new();
    for key in [
        "frequency_table",
        "term_document_table",
        "term_year_table",
        "cooccurrence_table",
        "keyword_result",
        "similarity_table",
        "institution_keyword_cooccurrence",
        "institution_topic_cooccurrence",
    ] {
        let data = session.call(
            LoadQuickTable,
            &json!({"project_id":id,"key":key,"input_sha256":quick["input_sha256"]}),
            |_| {},
        )?;
        assert!(!rows(&data["rows"]).is_empty(), "{key}");
        if key.starts_with("institution_") {
            for row in rows(&data["rows"]) {
                assert!(
                    matches!(field(row, "institution"), "甲大学" | "乙集团"),
                    "{row}"
                );
                assert_eq!(row["counting"], "fractional");
                assert_eq!(
                    row["contribution"].as_f64(),
                    row["cooccurrence_count"].as_f64().map(|n| n / 2.)
                );
            }
        }
        tables.push((key, data["rows"].clone()));
    }
    let charge = rows(&tables[0].1)
        .iter()
        .find(|row| row["term"] == "充电")
        .unwrap();
    assert_eq!(charge["tf"], 2);
    assert_eq!(charge["df"], 2);
    let draft = ws.quick_workflow(selected.clone(), true, &quick["options"])?;
    let patch = ws.current_project.as_ref().unwrap().workflow_patch(&draft);
    execute(&mut session, SaveProject, patch)?;
    drop(session);
    let mut session = Session::new(config);
    let reopened = execute(&mut session, LoadWorkspace, json!({}))?
        .workspace
        .unwrap();
    let project = reopened.current_project.as_ref().unwrap();
    assert!(project.run_history.is_empty());
    assert_eq!(project.workflow_definitions, [original, draft.clone()]);
    assert_eq!(project.workflow(), Some(&draft));
    let saved = execute(
        &mut session,
        RunWorkflow,
        json!({"project_id":id,"run_mode":"full"}),
    )?
    .workspace
    .unwrap();
    let plan = &saved.current_project.as_ref().unwrap().latest().unwrap()["execution_plan"];
    let request = textflow_compute::exchange::load(
        &saved
            .active_summary()
            .unwrap()
            .path
            .join(field(plan, "request_path")),
    )?;
    assert_eq!(
        request
            .documents
            .iter()
            .map(|d| d.doc_id.as_str())
            .collect::<Vec<_>>(),
        selected
    );
    assert_eq!(request.options.min_term_frequency, 2);
    assert_eq!(request.options.institution_topic_k, None);
    assert_eq!(
        serde_json::to_value(&request.options.tuning)?,
        quick["options"]["tuning"]
    );
    for (key, expected) in tables {
        let data = session.call(LoadResult, &json!({"project_id":id,"key":key}), |_| {})?;
        assert_eq!(data["rows"], expected, "{key}");
    }
    Ok(())
}
