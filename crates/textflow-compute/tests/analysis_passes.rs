use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Options, Query, analyze, exchange, result_base, validate_options};

fn fixture() -> Value {
    let docs=(0..40).map(|i|json!({"doc_id":format!("d{i:03}"),"year":2010+i%5,"filtered_tokens":["城市","交通","共享","数据","数据","发展","共享","出行",format!("词{}",i%7)]})).collect::<Vec<_>>();
    json!({"stage":"filtered","documents":docs,"options":{
        "cooccurrence_window":2,"min_cooccurrence":1,"keywords":true,"top_k_project":2,
        "include_tokens":true,
        "analysis_passes":[{"options":{
            "frequency":false,"term_document":false,"term_year":false,
            "cooccurrence_window":8,"min_cooccurrence":3,"keywords":true,"top_k_project":6,
            "network":{"graph_metrics":true}
        },"bindings":[
            {"node_id":"pairs8","operator":"cooccurrence_analysis","ordinal":2,"label":"宽窗口"},
            {"node_id":"kw2","operator":"keyword_extraction","ordinal":2,"label":"六个项目词"},
            {"node_id":"net","operator":"build_network","ordinal":1,"label":"宽窗口网络"},
            {"node_id":"metrics","operator":"graph_metrics","ordinal":1,"label":"网络指标"}
        ]}]
    }})
}

#[test]
fn two_projections_equal_their_own_independent_runs() -> Result<()> {
    let mut input = fixture();
    let together = analyze(serde_json::from_value(input.clone())?)?;
    let passes = input["options"]
        .as_object_mut()
        .unwrap()
        .remove("analysis_passes")
        .unwrap();
    let primary = analyze(serde_json::from_value(input.clone())?)?;
    input["options"] = passes[0]["options"].clone();
    let secondary = analyze(serde_json::from_value(input)?)?;
    let a = serde_json::to_value(primary.tables)?;
    let b = serde_json::to_value(secondary.tables)?;
    let t = serde_json::to_value(&together.tables)?;
    assert_ne!(a["cooccurrence_table"], b["cooccurrence_table"]);
    assert_ne!(a["keyword_result"], b["keyword_result"]);
    for key in ["cooccurrence_table", "keyword_result"] {
        assert_eq!(t[key], a[key]);
        let alias = format!("{key}__2");
        assert_eq!(t[&alias], b[key]);
        assert_eq!(together.tables.view(&alias, 1)?.1[0], b[key][0]);
    }
    for key in ["graph_node_table", "graph_edge_table", "graph_metric_table"] {
        assert!(!b[key].as_array().unwrap().is_empty());
        assert_eq!(t[key], b[key]);
    }
    assert_eq!(t["filtered_documents"], a["filtered_documents"]);
    assert_eq!(together.operations["@net"].details["analysis_pass"], 2);
    assert!(together.batches.contains(&"shared_token_stream"));
    assert_eq!(result_base("cooccurrence_table__2"), "cooccurrence_table");
    for exact in [
        "custom__2",
        "cooccurrence_table__02",
        "cooccurrence_table__+2",
        "filtered_rows__1",
        "joined_table__2__3",
    ] {
        assert_eq!(result_base(exact), exact);
    }
    assert_eq!(result_base("joined_table__27"), "joined_table");
    let sheets = exchange::sheets(&together.tables)?;
    let wide = sheets
        .iter()
        .find(|s| s.key == "cooccurrence_table__2")
        .unwrap();
    assert!(wide.label.contains("宽窗口"));
    assert_eq!(
        wide.count,
        b["cooccurrence_table"].as_array().unwrap().len()
    );
    Ok(())
}
#[test]
fn invalid_passes_cannot_redefine_preparation_or_overwrite_tables() -> Result<()> {
    let o = serde_json::from_value::<Query>(fixture())?.options;
    for key in [
        "min_token_length",
        "min_term_frequency",
        "strip_urls",
        "filter_numeric_tokens",
        "ngram_max",
    ] {
        let mut changed = serde_json::to_value(&o)?;
        let v = &mut changed["analysis_passes"][0]["options"][key];
        *v = if let Some(flag) = v.as_bool() {
            json!(!flag)
        } else {
            json!(5)
        };
        assert!(
            validate_options(&serde_json::from_value::<Options>(changed)?).is_err(),
            "{key}"
        );
    }
    let mut invalid = o.clone();
    invalid.analysis_passes[0].bindings[0].ordinal = 1;
    assert!(validate_options(&invalid).is_err());
    let mut invalid = o.clone();
    invalid.analysis_passes[0].options.analysis_passes = o.analysis_passes.clone();
    assert!(validate_options(&invalid).is_err());
    let mut invalid = o.clone();
    invalid.analysis_passes[0].bindings[0].operator = "audit_table".into();
    assert!(validate_options(&invalid).is_err());
    let mut invalid = o.clone();
    invalid.analysis_passes[0].bindings[0].node_id = "kw2".into();
    assert!(validate_options(&invalid).is_err());
    Ok(())
}
#[test]
fn shared_vectors_keep_feature_caps_clusters_and_similarity_separate() -> Result<()> {
    let mut value = fixture();
    value["documents"] = Value::Array(
        (0..520)
            .map(|id| {
                let words = (0..36)
                    .map(|j| format!("词{}", (j * 7 + id * (j * 3 + 13)) % 189))
                    .collect::<Vec<_>>();
                json!({"doc_id":format!("d{id:04}"),"filtered_tokens":words})
            })
            .collect(),
    );
    let mut fork = value["options"]["analysis_passes"][0].take();
    value["options"]
        .as_object_mut()
        .unwrap()
        .remove("analysis_passes");
    let opts = |k: usize, cap: usize| {
        json!({"branches":{"keyword_cluster_k":k,"similarity_feature_count":cap},
        "document_clusters":true,"cluster_k":k,"feature_terms":true,"feature_term_count":cap,
        "keyword_clusters":true,"similarity":true,"similarity_top_k":k*10,"min_similarity":0.0,
        "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false})
    };
    value["options"] = opts(2, 19);
    fork["options"] = opts(4, 53);
    let types = [
        ("document_clustering", "clustering_result"),
        ("feature_term_selection", "selected_feature_terms"),
        ("keyword_clustering", "keyword_cluster_result"),
        ("similarity_analysis", "similarity_table"),
    ];
    fork["bindings"]=Value::Array(types.iter().map(|(op,k)|json!({"node_id":format!("second-{k}"),"label":k,"operator":op,"ordinal":2})).collect());
    let a = analyze(serde_json::from_value(value.clone())?)?;
    let mut second = value.clone();
    second["options"] = fork["options"].clone();
    let b = analyze(serde_json::from_value(second)?)?;
    value["options"]["analysis_passes"] = json!([fork]);
    let merged = analyze(serde_json::from_value(value)?)?;
    assert!(merged.batches.contains(&"shared_tfidf"));
    assert_eq!(merged.operations["shared_tfidf"].details["readers"], 2);
    if textflow_kernels::runtime::threads() > 1 {
        assert!(merged.batches.contains(&"parallel_analysis"));
    }
    for (_, key) in types {
        assert_eq!(
            merged.tables.view(key, usize::MAX)?,
            a.tables.view(key, usize::MAX)?
        );
        assert_eq!(
            merged.tables.view(&format!("{key}__2"), usize::MAX)?,
            b.tables.view(key, usize::MAX)?
        );
    }
    assert_eq!(a.tables.similarity_table.len(), 20);
    assert_eq!(b.tables.similarity_table.len(), 40);
    assert_eq!(
        a.tables
            .selected_feature_terms
            .iter()
            .filter(|r| r.selected)
            .count(),
        19
    );
    assert_eq!(
        b.tables
            .selected_feature_terms
            .iter()
            .filter(|r| r.selected)
            .count(),
        53
    );
    Ok(())
}

#[test]
fn shared_raw_text_and_three_identical_consumers_keep_distinct_publications() -> Result<()> {
    let doc = textflow_compute::Document {
        raw_text: Some("原文".into()),
        ..Default::default()
    };
    let copy = doc.clone();
    assert!(std::sync::Arc::ptr_eq(
        doc.raw_text.as_ref().unwrap(),
        copy.raw_text.as_ref().unwrap()
    ));
    let mut input = fixture();
    let opts = json!({"frequency":false,"cooccurrence":false,"term_document":false,"term_year":false,
        "similarity":true,"similarity_top_k":12,"min_similarity":0.0});
    input["options"] = opts.clone();
    input["options"]["analysis_passes"] = Value::Array((2..=4).map(|n| json!({
        "bindings":[{"operator":"similarity_analysis","ordinal":n,"node_id":format!("sim{n}"),"label":"独立输出"}],
        "options":opts
    })).collect());
    let out = analyze(serde_json::from_value(input)?)?;
    assert!(out.batches.contains(&"shared_operators"));
    assert!(!out.batches.contains(&"shared_tfidf"));
    assert!(out.checkpoints.is_empty());
    let rows = out.tables.view("similarity_table", usize::MAX)?;
    assert_ne!(rows.0, 0);
    for n in 2..=4 {
        assert_eq!(
            rows,
            out.tables
                .view(&format!("similarity_table__{n}"), usize::MAX)?
        );
        let op = &out.operations[&format!("@sim{n}")];
        assert_eq!(op.details["analysis_pass"], n);
        assert_eq!(op.duration_ms, 0.);
    }
    Ok(())
}
