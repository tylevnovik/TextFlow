use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Report, analyze, preview_phrase};

fn run(rows: &[&str], rules: Value, mut options: Value) -> Result<Report> {
    options["include_tokens"] = true.into();
    let documents = rows
        .iter()
        .enumerate()
        .map(|(i, s)| json!({"doc_id":i.to_string(),"raw_text":s}))
        .collect::<Vec<_>>();
    analyze(serde_json::from_value(
        json!({"documents":documents, "rules":rules, "options":options}),
    )?)
}

#[test]
fn ordinary_chinese_keeps_the_expected_frequency_and_document_coverage() -> Result<()> {
    let report = run(
        &["换乘很快，换乘很方便。", "换乘要等很久。", "车站标识清楚。"],
        json!([]),
        json!({}),
    )?;
    let term = report
        .tables
        .frequency_table
        .iter()
        .find(|t| t.term == "换乘")
        .unwrap();
    assert_eq!((term.tf, term.df), (3, 2));
    Ok(())
}

#[test]
fn an_overlapping_rejected_prefix_does_not_hide_the_next_whole_phrase() -> Result<()> {
    let rows = ["xa a a"];
    let p = preview_phrase("a a", rows)?;
    assert_eq!((p.matched, p.blocked), (1, 1));
    let result = run(
        &rows,
        json!([{"kind":"phrase_lexicon","source":"a a"}]),
        json!({}),
    )?;
    assert_eq!(
        result.tables.filtered_documents[0].filtered_tokens,
        ["xa", "a_a"]
    );
    Ok(())
}

#[test]
fn dictionary_preview_and_engine_agree_on_literal_boundaries_and_positions() -> Result<()> {
    let rows = [
        "AI in rail transport",
        "The train failed in heavy rain.",
        "维护AI系统",
    ];
    let rule = json!([{"kind":"phrase_lexicon","source":"AI","id":"AI-term"}]);
    let preview = preview_phrase("AI", rows)?;
    assert_eq!((preview.matched, preview.blocked), (2, 4));
    assert!(preview.blocked_example.unwrap().contains("r【ai】l"));
    let r = run(
        &rows,
        rule.clone(),
        json!({"tokenizer_backend":"character"}),
    )?;
    let hits = &r.tables.audit_table;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].position, Some(0));
    assert_eq!(hits[1].position, Some(2));
    assert!(
        hits.iter()
            .all(|h| h.rule_entry_id == "AI-term" && h.rule_key == "ai" && h.action == "protect")
    );
    let ai = r
        .tables
        .frequency_table
        .iter()
        .find(|row| row.term == "AI")
        .unwrap();
    assert_eq!((ai.tf, ai.df), (2, 2));
    assert_eq!(
        r.tables.filtered_documents[1].filtered_tokens,
        ["the", "train", "failed", "in", "heavy", "rain"]
    );
    for profile in ["substring", "legacy"] {
        let old = run(
            &rows,
            rule.clone(),
            json!({"phrase_matching":profile,"tokenizer_backend":"character"}),
        )?;
        assert_eq!(old.tables.audit_table.len(), 6);
    }
    let extra = run(&["AI2 AI_service caféAI AIß AIAI AI AI"], rule, json!({}))?;
    assert_eq!(extra.tables.audit_table.len(), 2);
    Ok(())
}

#[test]
fn known_phrases_share_tokens_with_their_aliases_without_changing_other_identifiers() -> Result<()>
{
    let rows = ["llm", "large language model"];
    let rules = json!([
        {"kind":"phrase_lexicon","source":"large language model","id":"P"},
        {"kind":"synonym_map","source":"llm","target":"large language model","id":"M"}
    ]);
    let settings = json!({"similarity":true,"similarity_method":"jaccard","min_similarity":0,"keywords":true,"feature_terms":true,"document_clusters":true,"cluster_k":2});
    let r = run(&rows, rules.clone(), settings.clone())?;
    assert_eq!(r.tables.frequency_table.len(), 1);
    assert_eq!(
        r.phrase_labels["large_language_model"],
        "large language model"
    );
    assert_eq!(r.tables.frequency_table[0].term, "large_language_model");
    assert_eq!(r.tables.similarity_table[0].similarity, 1.);
    assert_eq!(
        r.tables.clustering_result[0].cluster_id,
        r.tables.clustering_result[1].cluster_id
    );
    assert_eq!(
        r.tables.audit_table[0].target_term.as_deref(),
        Some("large_language_model")
    );
    let mut old = settings;
    old["phrase_matching"] = "legacy".into();
    assert_eq!(
        run(&rows, rules.clone(), old)?.tables.similarity_table[0].similarity,
        0.
    );
    let mut with_stop = rules;
    with_stop
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"stopwords","source":"large language model"}));
    let r = run(
        &["llm", "large language model", "my_project_id"],
        with_stop,
        json!({}),
    )?;
    assert_eq!(r.preparation.stopwords, 2);
    assert_eq!(r.tables.frequency_table[0].term, "my_project_id");
    Ok(())
}

#[test]
fn unicode_runs_and_adjacent_dates_survive_default_cleanup() -> Result<()> {
    let rows = [
        "café naïve Universität Málaga 北京大学",
        "машинное обучение",
        "人工知能のモデル 한국어",
        "𠀀⚡",
    ];
    let r = run(
        &rows,
        json!([]),
        json!({"min_token_length":1,"tokenizer_backend":"character","remove_emoji":true}),
    )?;
    let docs = r.tables.filtered_documents;
    assert_eq!(
        &docs[0].filtered_tokens[..4],
        ["café", "naïve", "universität", "málaga"]
    );
    assert_eq!(docs[1].filtered_tokens, ["машинное", "обучение"]);
    assert!(docs[2].filtered_tokens.contains(&"한국어".to_owned()));
    assert_eq!(docs[3].filtered_tokens, ["𠀀"]);
    assert_eq!(r.preparation.unrecognized, 1);
    let dates = [
        "项目于2024年5月1日启动。",
        "记录2024-05-01发布",
        "发布会在14:30开始。",
        "见２０２４．０５．０１的记录",
        "周二14：30：22开始",
        "日期2024/3/1生效",
    ];
    let phone = run(
        &["2024-05-01 13800138000"],
        json!([]),
        json!({"normalize_time_expr":true,"strip_phone":true}),
    )?;
    assert_eq!(
        phone.tables.filtered_documents[0].filtered_tokens,
        ["time_token"]
    );
    for remove_special_chars in [true, false] {
        let report = run(
            &dates,
            json!([]),
            json!({"tokenizer_backend":"character","normalize_time_expr":true,"normalize_numbers":true,"normalization_order":"dates_first","remove_special_chars":remove_special_chars}),
        )?;
        assert!(
            report
                .tables
                .filtered_documents
                .iter()
                .all(|d| d.filtered_tokens == ["time_token"])
        );
        assert_eq!(report.tables.audit_table.len(), dates.len());
    }
    let report = run(
        &["a2024-05-01z 12024年5月1日 114:30 14:300"],
        json!([]),
        json!({"tokenizer_backend":"character","normalize_time_expr":true}),
    )?;
    assert!(report.tables.audit_table.is_empty());
    Ok(())
}

#[test]
fn empty_documents_have_a_reason_and_short_reviews_keep_negation_spans() -> Result<()> {
    let rows = ["贵", "慢", "差", "好"];
    let r = run(
        &rows,
        json!([]),
        json!({"preview_stages":true,"tokenizer_backend":"character"}),
    )?;
    assert_eq!(r.token_count, 0);
    assert_eq!(r.preparation.empty_documents, 4);
    assert_eq!(r.preparation.min_length, 4);
    assert_eq!(r.preparation.tokenized_documents, 4);
    assert_eq!(r.preparation.tokenized_terms, 4);
    assert_eq!(r.preparation.dictionary_documents, 4);
    assert_eq!(r.preparation.dictionary_terms, 4);
    assert_eq!(
        r.stage_previews[1]["drop_examples"],
        json!([["慢", "min_length"]])
    );
    let r = run(
        &[
            "贵",
            "慢",
            "差",
            "好",
            "不满意",
            "满意",
            "没问题",
            "不太好",
            "不，满意",
        ],
        json!([]),
        json!({"min_token_length":1,"protect_negations":true,"preview_stages":true}),
    )?;
    assert_eq!(r.preparation.empty_documents, 0);
    assert_eq!(r.tables.filtered_documents[4].filtered_tokens, ["不满意"]);
    assert_eq!(r.tables.filtered_documents[7].filtered_tokens, ["不太好"]);
    assert_eq!(
        r.tables.filtered_documents[8].filtered_tokens,
        ["不", "满意"]
    );
    assert_eq!(
        r.tables
            .audit_table
            .iter()
            .filter(|a| a.rule_type == "review_negation")
            .count(),
        3
    );
    assert_eq!(r.tables.audit_table[0].rule_key, "不 + 满意");
    assert_eq!(r.tables.audit_table[2].rule_key, "不 + 太 + 好");
    Ok(())
}

#[test]
fn rules_are_optional_and_named_exceptions_override_english_lemma() -> Result<()> {
    let rows = ["children studies studied running cars Windows James walked"];
    let r = run(
        &rows,
        json!([]),
        json!({"english_lemma":true,"lemma_exceptions_text":"Windows，JAMES"}),
    )?;
    assert_eq!(
        r.tables.filtered_documents[0].filtered_tokens,
        [
            "child", "study", "study", "run", "car", "windows", "james", "walk"
        ]
    );
    assert_eq!(r.tables.audit_table.len(), 6);
    assert!(
        r.tables
            .audit_table
            .iter()
            .all(|a| a.rule_type == "english_lemma" && a.position.is_some())
    );
    let r = run(&rows, json!([]), json!({}))?;
    assert_eq!(
        r.tables.filtered_documents[0].filtered_tokens.join(" "),
        rows[0].to_lowercase()
    );
    assert!(r.tables.audit_table.is_empty());
    Ok(())
}
