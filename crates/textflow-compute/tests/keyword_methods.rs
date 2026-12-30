//! End-to-end contracts for the model-free keyword methods. These deliberately
//! carry labels that must not affect the selected token stream.
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;
use textflow_compute::{
    KeywordMethod, Query, RunControl, Stopped, analyze, analyze_cancellable, exchange,
};

const METHODS: [(&str, &str); 7] = [
    ("textrank", "TextRank"),
    ("positionrank", "PositionRank"),
    ("topicrank", "TopicRank"),
    ("multipartiterank", "MultipartiteRank"),
    ("rake", "RAKE"),
    ("c_value", "C-Value"),
    ("nc_value", "NC-Value"),
];

fn fixture(method: &str) -> Value {
    let en = [
        "solar", "cell", "and", "battery", "storage", "for", "solar", "cell",
    ];
    let zh = ["稀土", "磁体", "与", "材料", "回收", "和", "稀土", "磁体"];
    let docs = (0..24).map(|i| {
        json!({"doc_id":format!("d{i}"),"title":"answerleak","metadata":{"keyword_field":"secretword"},
            "institution":"大学","year":2024, "filtered_tokens":if i % 2 == 0 {en} else {zh}})
    }).chain([json!({"doc_id":"empty","filtered_tokens":["the", "的","0","。"]})]).collect::<Vec<_>>();
    json!({"stage":"filtered","documents":docs,"options":{
        "frequency":false,"cooccurrence":false,"term_year":false,"term_document":false,
        "keywords":true,"institution_keywords":true,"keyword_method":method,
        "top_k_per_doc":3,"top_k_project":2
    }})
}

#[test]
fn rankers_keep_language_order_audit_and_institutions_without_matrix() -> Result<()> {
    for (method, name) in METHODS {
        let query: Query = serde_json::from_value(fixture(method))?;
        assert!(!query.options.uses_models());
        let r = analyze(query)?;
        assert_eq!(r.batches, [format!("{method}_keywords")]);
        let op = &r.operations["keyword_extraction"];
        assert_eq!(op.method, name);
        assert_eq!(op.details["keyword_method"], method);
        assert_eq!(op.details["source_fields"], json!(["filtered_tokens"]));
        assert_eq!(op.details["empty_documents"], 1, "{method}");
        assert!(op.details["parameters"].is_object());
        assert_eq!(op.output_count, r.tables.keyword_result.len());
        let notes = exchange::analysis_report(&r, "rank")?.notes;
        assert!(notes.iter().any(|s| s.contains(name)));
        assert!(!notes.iter().any(|s| s.contains("TF-IDF")));
        let mut entries = r.tables.keyword_result.iter().peekable();
        for i in 0..24 {
            let id = format!("d{i}");
            let mut seen = HashSet::new();
            let mut previous = f64::INFINITY;
            while entries
                .peek()
                .is_some_and(|row| row.doc_id.as_deref() == Some(id.as_str()))
            {
                let row = entries.next().unwrap();
                assert_eq!(row.scope, "doc");
                assert!(row.score.is_finite() && row.score <= previous);
                previous = row.score;
                assert!(seen.insert(&row.keyword));
                assert_eq!(row.rank, seen.len());
                assert!(!row.keyword.contains("answerleak") && !row.keyword.contains("secretword"));
                assert_eq!(row.keyword.is_ascii(), i % 2 == 0, "{method}");
            }
            assert!((1..=3).contains(&seen.len()), "{method} {id}");
        }
        let project = entries.collect::<Vec<_>>();
        assert_eq!(project.len(), 2, "{method}");
        for (i, row) in project.iter().enumerate() {
            assert_eq!(row.scope, "project");
            assert_eq!(row.rank, i + 1);
            assert!(row.doc_id.is_none() && row.score.is_finite());
        }
        let mut single = fixture(method);
        single["options"]["keywords"] = false.into();
        let only = analyze(serde_json::from_value(single)?)?;
        assert!(only.tables.keyword_result.is_empty());
        let rel = &r.tables.institution_keyword_cooccurrence;
        assert!(!rel.is_empty());
        assert!(rel.iter().all(|row| row.cooccurrence_count == 12));
        assert_eq!(
            serde_json::to_value(rel)?,
            serde_json::to_value(only.tables.institution_keyword_cooccurrence)?
        );
    }
    Ok(())
}

#[test]
fn rankers_use_source_boundaries_without_importing_removed_words() -> Result<()> {
    let en = "solar power and battery storage. solar power and battery storage.";
    let zh = "城市交通与轨道交通的换乘网络。城市交通与轨道交通的换乘网络。";
    for (method, _) in METHODS {
        let mut f = fixture(method);
        f["documents"] = json!([
            {"doc_id":"en","raw_text":en,"filtered_tokens":["solar","power","battery","storage","solar","power","battery","storage"]},
            {"doc_id":"zh","raw_text":zh,"filtered_tokens":["城市","交通","轨道交通","换乘","网络","城市","交通","轨道交通","换乘","网络"]}
        ]);
        f["options"]["top_k_per_doc"] = 50.into();
        f["options"]["top_k_project"] = 50.into();
        let result = analyze(serde_json::from_value(f.clone())?)?;
        let detail = &result.operations["keyword_extraction"].details;
        assert_eq!(
            detail["source_fields"],
            json!(["filtered_tokens", "raw_text"])
        );
        assert_eq!(detail["boundaries"]["source_checked_documents"], 2);
        assert_eq!(detail["boundaries"]["gap_count"], 8);
        let rows = &result.tables.keyword_result;
        for id in ["en", "zh"] {
            assert!(
                rows.iter().any(|row| row.doc_id.as_deref() == Some(id)),
                "{method} {id}"
            );
        }
        for row in rows {
            let phrase = row.keyword.as_ref();
            let source = if phrase.is_ascii() { en } else { zh };
            assert!(source.contains(phrase), "{method} {phrase}");
            assert!(!phrase.contains("and") && !phrase.contains(['与', '的']));
        }
        f["options"]["keep_original_order"] = false.into();
        let sorted = analyze(serde_json::from_value(f)?)?;
        let detail = &sorted.operations["keyword_extraction"].details;
        assert_eq!(detail["source_fields"], json!(["filtered_tokens"]));
        assert_eq!(detail["boundaries"]["token_only_documents"], 2);
    }
    Ok(())
}

#[test]
fn ordered_raw_ngrams_never_leak_into_phrase_rankings_or_institutions() -> Result<()> {
    // Protected terms override language filtering. Exercise Han terms here
    // without building a Jieba dictionary for every method comparison.
    let mut data = json!({
        "documents":[
            {"doc_id":"en","raw_text":"solar。power","institution":"A"},
            {"doc_id":"zh","raw_text":"稀土。磁体","institution":"B"},
            {"doc_id":"protected","raw_text":"battery storage。field_sensor","institution":"A"},
            {"doc_id":"adjacent","raw_text":"wind energy","institution":"B"}
        ],
        "rules":[
            {"kind":"phrase_lexicon","source":"稀土"},
            {"kind":"phrase_lexicon","source":"磁体"},
            {"kind":"phrase_lexicon","source":"battery storage"}
        ],
        "options":{"keywords":true,"institution_keywords":true,"include_tokens":true,"language_mode":"en",
            "top_k_per_doc":20,"top_k_project":20}
    });
    for (method, _) in METHODS {
        data["options"]["keyword_method"] = method.into();
        data["options"]["enable_ngrams"] = false.into();
        let plain = analyze(serde_json::from_value(data.clone())?)?;
        data["options"]["enable_ngrams"] = true.into();
        let enriched = analyze(serde_json::from_value(data.clone())?)?;
        assert!(plain.keyword_prefixes.is_empty());
        assert_eq!(
            enriched.keyword_prefixes["filtered_documents"],
            [2, 2, 2, 2]
        );
        let bounds = &enriched.operations["keyword_extraction"].details["boundaries"];
        assert_eq!(bounds["excluded_appended_ngrams"], 4, "{method}");
        assert_eq!(bounds["gap_count"], 3, "{method}");
        let t = &enriched.tables;
        assert_eq!(
            t.filtered_documents[0].filtered_tokens,
            ["solar", "power", "solar_power"]
        );
        assert_eq!(
            serde_json::to_value(&t.filtered_documents[0])?,
            json!({"doc_id":"en","year":null,"filtered_tokens":["solar","power","solar_power"],"phrase_hits":[]})
        );
        assert_eq!(
            t.filtered_documents[1].filtered_tokens,
            ["稀土", "磁体", "稀土_磁体"]
        );
        assert!(
            t.frequency_table
                .iter()
                .any(|r| r.term == "solar_power" && r.tf == 1)
        );
        for protected in ["battery_storage", "field_sensor"] {
            assert!(
                t.keyword_result
                    .iter()
                    .any(|r| r.doc_id.as_deref() == Some("protected")
                        && r.keyword.as_ref() == protected),
                "{method} {protected}"
            );
        }
        assert_eq!(
            serde_json::to_value(&t.keyword_result)?,
            serde_json::to_value(plain.tables.keyword_result)?,
            "{method}"
        );
        assert_eq!(
            serde_json::to_value(&t.institution_keyword_cooccurrence)?,
            serde_json::to_value(plain.tables.institution_keyword_cooccurrence)?,
            "{method}"
        );
    }
    Ok(())
}

#[test]
fn mapped_generated_tokens_are_identified_by_position_even_on_name_collision() -> Result<()> {
    let data = json!({
        "documents":[{"doc_id":"d","raw_text":"x ignore solar and power"},{"doc_id":"short","raw_text":"x y"}],
        "rules":[
            {"kind":"exclusion_terms","source":"ignore"},
            {"kind":"stopwords","source":"and"},
            {"kind":"standard_terms","source":"solar","target":"solar_cell"},
            {"kind":"standard_terms","source":"x_ignore","target":"solar_cell"},
            {"kind":"exclusion_terms","source":"ignore_solar"},
            {"kind":"standard_terms","source":"solar_and","target":"extra"}
        ],
        "options":{"keywords":true,"keyword_method":"c_value","enable_ngrams":true,
            "include_tokens":true,"min_token_length":2}
    });
    let report = analyze(serde_json::from_value(data)?)?;
    assert_eq!(report.keyword_prefixes["filtered_documents"], [2, 0]);
    let t = report.tables;
    assert_eq!(
        t.filtered_documents[0].filtered_tokens,
        ["solar_cell", "power", "solar_cell", "extra", "and_power"]
    );
    assert_eq!(t.filtered_documents[1].filtered_tokens, ["x_y"]);
    assert!(
        t.frequency_table
            .iter()
            .any(|r| r.term == "solar_cell" && r.tf == 2)
    );
    assert_eq!(
        report.operations["keyword_extraction"].details["boundaries"]["excluded_appended_ngrams"],
        4
    );
    assert_eq!(t.keyword_result.len(), 2);
    assert_eq!(t.keyword_result[0].doc_id.as_deref(), Some("d"));
    assert_eq!(t.keyword_result[1].scope, "project");
    assert!(
        t.keyword_result
            .iter()
            .all(|r| r.keyword.as_ref() == "solar_cell" && r.score == 1.)
    );
    Ok(())
}

#[test]
fn explicit_or_reordered_streams_do_not_guess_ngram_provenance() -> Result<()> {
    for stage in ["tokens", "filtered", "raw"] {
        let mut data = json!({
            "stage":stage, "documents":[{"doc_id":"a","raw_text":"solar。power"}],
            "options":{"enable_ngrams":true,"keywords":true,"keyword_method":"c_value","keep_original_order":stage != "raw"}
        });
        if stage != "raw" {
            let field = if stage == "tokens" {
                "tokens"
            } else {
                "filtered_tokens"
            };
            data["documents"][0][field] = json!(["solar", "power", "solar_power"]);
        }
        let report = analyze(serde_json::from_value(data)?)?;
        assert!(report.keyword_prefixes.is_empty());
        assert_eq!(
            report.operations["keyword_extraction"].details["boundaries"]["excluded_appended_ngrams"],
            0,
            "{stage}"
        );
        assert!(
            report
                .tables
                .keyword_result
                .iter()
                .any(|r| r.keyword.contains("solar_power")),
            "{stage}"
        );
    }
    Ok(())
}

#[test]
fn ordered_ngram_stream_is_shared_without_changing_sibling_keyword_passes() -> Result<()> {
    let mut data = json!({
        "documents":[{"doc_id":"a","raw_text":"solar。power"},{"doc_id":"b","raw_text":"wind energy"}],
        "options":{"keywords":true,"enable_ngrams":true,"include_tokens":true}
    });
    for legacy in ["tfidf", "yake"] {
        data["options"]["keyword_method"] = legacy.into();
        data["options"]["analysis_passes"] = json!([]);
        let baseline = analyze(serde_json::from_value(data.clone())?)?;
        let mut sibling = data["options"].clone();
        sibling["keyword_method"] = "nc_value".into();
        data["options"]["analysis_passes"] = json!([{
            "options":sibling,"bindings":[{"node_id":"terms","operator":"keyword_extraction","ordinal":2,"label":"术语"}]
        }]);
        let result = analyze(serde_json::from_value(data.clone())?)?;
        if legacy == "yake" {
            assert_eq!(baseline.keyword_prefixes["filtered_documents"], [2, 2]);
            assert!(
                !baseline
                    .tables
                    .keyword_result
                    .iter()
                    .any(|r| r.keyword.as_ref() == "solar power")
            );
        } else {
            assert!(baseline.keyword_prefixes.is_empty());
        }
        assert_eq!(result.keyword_prefixes["filtered_documents"], [2, 2]);
        assert_eq!(
            result.operations["@terms"].details["boundaries"]["excluded_appended_ngrams"],
            2
        );
        let first = serde_json::to_value(baseline.tables)?;
        let both = serde_json::to_value(result.tables)?;
        for key in ["frequency_table", "filtered_documents", "keyword_result"] {
            assert_eq!(first[key], both[key], "{legacy} {key}");
        }
        let terms = both["keyword_result__2"].as_array().unwrap();
        assert_eq!(terms.len(), 2);
        assert!(terms.iter().all(|r| r["keyword"] == "wind energy"));
    }
    Ok(())
}

#[test]
fn prefix_metadata_follows_the_text_stream_not_the_keyword_output_number() -> Result<()> {
    let mut data = json!({
        "documents":[{"doc_id":"en","raw_text":"solar power"}],
        "options":{"keywords":true,"keyword_method":"tfidf","include_tokens":true,"enable_ngrams":true,
            "text_routes":[{
                "name":"phrases","steps":{"tokenize":"split"},
                "options":{"include_tokens":true,"enable_ngrams":true,"keywords":true,"keyword_method":"rake"},
                "outputs":[{"local":1,"binding":{"node_id":"phrases","operator":"keyword_extraction","ordinal":3,"label":"RAKE"}}]
            }]}
    });
    let report = analyze(serde_json::from_value(data.clone())?)?;
    assert_eq!(report.keyword_prefixes.len(), 1);
    assert_eq!(report.keyword_prefixes["filtered_documents__2"], [2]);
    assert_eq!(
        report.tables.view("filtered_documents__2", 1)?.1[0]["filtered_tokens"],
        json!(["solar", "power", "solar_power"])
    );
    assert!(
        report
            .tables
            .view("keyword_result__3", 10)?
            .1
            .iter()
            .any(|r| r["keyword"] == "solar power")
    );
    data["options"] = data["options"]["text_routes"][0]["options"].take();
    data["options"]["include_tokens"] = false.into();
    let standalone = analyze(serde_json::from_value(data)?)?;
    assert!(standalone.keyword_prefixes.is_empty());
    assert!(
        serde_json::to_value(&standalone)?
            .get("keyword_prefixes")
            .is_none()
    );
    let institution = analyze(serde_json::from_value(json!({
        "documents":[{"doc_id":"a","raw_text":"solar power","institution":"Lab"}],
        "options":{"keywords":false,"institution_keywords":true,"enable_ngrams":true,
            "include_tokens":true,"keyword_method":"rake"}
    }))?)?;
    assert!(
        !institution
            .tables
            .institution_keyword_cooccurrence
            .is_empty()
    );
    assert!(institution.keyword_prefixes.is_empty());
    Ok(())
}

#[test]
fn chinese_reporting_verbs_do_not_suppress_the_same_noun_elsewhere() -> Result<()> {
    for (method, _) in METHODS {
        let mut f = fixture(method);
        f["documents"] = json!([
            {"doc_id":"noun","filtered_tokens":["研究","方法","研究","方法"]},
            {"doc_id":"verb","filtered_tokens":["本文","研究","城市","交通","本文","研究","城市","交通"]},
            {"doc_id":"compound","filtered_tokens":["研究方法","与","研究机构"]}
        ]);
        f["options"]["top_k_per_doc"] = 20.into();
        let report = analyze(serde_json::from_value(f)?)?;
        let rows = &report.tables.keyword_result;
        for id in ["noun", "compound"] {
            assert!(
                rows.iter()
                    .any(|r| r.doc_id.as_deref() == Some(id) && r.keyword.contains("研究")),
                "{method} {id}"
            );
        }
        let verbs = rows
            .iter()
            .filter(|r| r.doc_id.as_deref() == Some("verb"))
            .collect::<Vec<_>>();
        assert!(
            !verbs.is_empty()
                && verbs
                    .iter()
                    .all(|r| !r.keyword.contains("本文") && !r.keyword.contains("研究")),
            "{method}"
        );
    }
    Ok(())
}

#[test]
fn two_sibling_keyword_tables_do_not_consume_the_similarity_matrix() -> Result<()> {
    let mut request = fixture("positionrank");
    let mut other = fixture("nc_value")["options"].take();
    other["institution_keywords"] = false.into();
    request["options"]["similarity"] = true.into();
    request["options"]["similarity_method"] = "jaccard".into();
    request["options"]["analysis_passes"] = json!([{
        "options":other,"bindings":[{"node_id":"alt","operator":"keyword_extraction","ordinal":2,"label":"术语"}]
    }]);
    let report = analyze(serde_json::from_value(request)?)?;
    assert!(
        report.batches.contains(&"positionrank_keywords")
            && report.batches.contains(&"nc_value_keywords")
    );
    assert!(!report.batches.contains(&"shared_tfidf"));
    assert_eq!(report.operations["@alt"].details["output_ordinal"], 2);
    let tables = serde_json::to_value(&report.tables)?;
    let standalone = analyze(serde_json::from_value(fixture("nc_value"))?)?;
    assert_eq!(
        tables["keyword_result__2"],
        serde_json::to_value(standalone.tables.keyword_result)?
    );
    let notes = exchange::analysis_report(&report, "多分支")?
        .notes
        .join("\n");
    assert!(
        notes.contains("NC-Value") && notes.contains("PositionRank") && notes.contains("Jaccard")
    );
    assert!(!notes.contains("余弦"));
    Ok(())
}

#[test]
fn corpus_scores_are_independent_of_local_cutoffs() -> Result<()> {
    for method in ["c_value", "nc_value"] {
        let mut f = fixture(method);
        f["options"]["top_k_project"] = 50.into();
        let mut project = |limit: usize| -> Result<Value> {
            f["options"]["top_k_per_doc"] = limit.into();
            let r = analyze(serde_json::from_value(f.clone())?)?;
            assert_eq!(
                r.operations["keyword_extraction"].details["project_scoring"],
                "corpus"
            );
            let rows = r
                .tables
                .keyword_result
                .iter()
                .filter(|r| r.scope == "project")
                .collect::<Vec<_>>();
            assert!(rows.len() > 2);
            assert!(
                rows.iter()
                    .all(|r| r.keyword.is_ascii() || !r.keyword.contains("solar"))
            );
            Ok(serde_json::to_value(rows)?)
        };
        assert_eq!(project(1)?, project(10)?);
    }
    Ok(())
}

#[test]
fn methods_keep_stable_wire_values_and_honor_cancellation() -> Result<()> {
    for (method, _) in METHODS {
        let kw: KeywordMethod = serde_json::from_value(json!(method))?;
        assert_eq!(serde_json::to_value(kw)?, method);
        let control = RunControl::watched();
        control.start();
        let err = analyze_cancellable(
            serde_json::from_value(fixture(method))?,
            &control,
            |progress, _| {
                if progress >= 0.56 {
                    control.request_stop();
                }
            },
        )
        .unwrap_err();
        assert!(err.is::<Stopped>());
    }
    Ok(())
}
