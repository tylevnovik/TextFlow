//! Compile the same typed catalog values accepted by the workflow editor and
//! verify execution through the standalone engine without a project database.
use super::*;
use crate::workflow::{CatalogEntry, Compatibility};
use textflow_compute::{Query, analyze};
mod quick;

#[derive(serde::Deserialize)]
struct Catalog {
    node_definitions: Vec<CatalogEntry>,
    port_compatibility: Compatibility,
}

impl Catalog {
    fn load() -> Result<Self> {
        Ok(serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/native-catalog.json"
        )))?)
    }
    fn definition(&self, kind: &str) -> &CatalogEntry {
        self.node_definitions
            .iter()
            .find(|d| d.kind == kind)
            .unwrap()
    }
    fn add(&self, g: &mut Workflow, kind: &str, values: &[(&str, &str)]) -> Result<String> {
        let def = self.definition(kind);
        let id = g.add(def, Default::default());
        let cfg = &mut g.node_mut(&id).unwrap().config;
        for &(name, value) in values {
            cfg[name] = def.value(name, value, &cfg[name])?;
        }
        Ok(id)
    }
}

#[test]
fn early_v2_token_topics_run_after_a_tokenizer_bridge_without_keyword_clusters() -> Result<()> {
    use crate::workflow::{ConnectionRoute, Edge, Port, Position};
    let data = Catalog::load()?;
    let ws = crate::model::Workspace {
        node_definitions: data.node_definitions.into(),
        port_compatibility: data.port_compatibility,
        ..Default::default()
    };
    let mut original = Workflow::default();
    let corpus = original.add(ws.definition("corpus_input").unwrap(), Position::default());
    let target = original.add(
        ws.definition("institution_topic_analysis").unwrap(),
        Position::default(),
    );
    let topic = original.node_mut(&target).unwrap();
    topic.inputs = vec![Port {
        port_id: "token_corpus_in".into(),
        label: "分析词项".into(),
        port_type: "FilteredTokenCorpus".into(),
        ..Default::default()
    }];
    topic.config = json!({"topic_model_k":2});
    let edge = Edge {
        from_node: corpus,
        from_port: "corpus".into(),
        to_node: target.clone(),
        to_port: "token_corpus_in".into(),
        ..Default::default()
    };
    let mut graph = original.connected(
        &ws,
        &edge,
        &ConnectionRoute::InsertTokenizer,
        Position::default(),
    )?;
    let saved = serde_json::to_value(&graph)?;
    let plan = Plan::compile(serde_json::from_value(saved.clone())?)?;
    assert_eq!(serde_json::to_value(&plan.graph)?, saved);
    assert_eq!(plan.options.institution_topic_k, Some(2));
    assert!(!plan.options.document_clusters && !plan.options.keyword_clusters);
    let report = analyze(Query {
        options: serde_json::from_value(serde_json::to_value(plan.options)?)?,
        documents: serde_json::from_value(json!([
            {"doc_id":"a","raw_text":"rail train train","institution":"North","year":2020},
            {"doc_id":"b","raw_text":"lake water lake","institution":"South","year":2021}
        ]))?,
        ..Default::default()
    })?;
    assert!(report.tables.keyword_cluster_result.is_empty());
    assert!(report.tables.clustering_result.is_empty());
    assert_eq!(report.tables.institution_topic_cooccurrence.len(), 2);
    let info = &report.operations["institution_topic_analysis"].details;
    assert_eq!(info["algorithm"], "nmf");
    assert_eq!(info["features"], 4);
    assert_eq!(info["input_port"], "token_corpus_in");
    assert_eq!(info["full_vocabulary"], true);
    graph.node_mut(&target).unwrap().inputs[0].port_type = "TokenCorpus".into();
    assert!(Plan::compile(graph).is_err());
    original.node_mut(&target).unwrap().inputs[0].port_type = "TokenCorpus".into();
    assert!(
        original
            .connected(
                &ws,
                &edge,
                &ConnectionRoute::InsertTokenizer,
                Position::default()
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn editor_values_reach_cleaning_tokenization_and_corpus_wide_filters() -> Result<()> {
    let catalog = Catalog::load()?;
    let mut g = Workflow::default();
    let source = catalog.add(&mut g, "corpus_input", &[])?;
    let clean = catalog.add(
        &mut g,
        "clean_text",
        &[
            ("strip_control_chars", "true"),
            ("lowercase_english", "false"),
        ],
    )?;
    let normalize = catalog.add(
        &mut g,
        "normalize_text",
        &[
            ("normalize_numbers", "true"),
            ("normalize_time_expr", "true"),
            ("normalization_order", "dates_first"),
        ],
    )?;
    let tokenizer = catalog.add(
        &mut g,
        "tokenize",
        &[
            ("tokenizer_backend", "character"),
            ("preserve_english_case", "true"),
        ],
    )?;
    let filter = catalog.add(
        &mut g,
        "filter_terms",
        &[
            ("min_document_frequency", "2"),
            ("min_token_length", "1"),
            ("max_token_length", "10"),
        ],
    )?;
    for (from, out, to, input) in [
        (&source, "corpus", &clean, "corpus_in"),
        (&clean, "clean_corpus", &normalize, "corpus_in"),
        (&normalize, "normalized_corpus", &tokenizer, "corpus_in"),
        (&tokenizer, "token_corpus", &filter, "token_corpus_in"),
    ] {
        g.connect(from, out, to, input, &catalog.port_compatibility)?;
    }
    let plan = Plan::compile(g)?;
    assert_eq!(
        plan.options.phrase_matching,
        textflow_compute::PhraseMatching::Word
    );
    let report = analyze(Query {
        options: plan.options,
        documents: serde_json::from_value(json!([
            {"doc_id":"1","raw_text":"中国 Data\u{200b}Flow 2024-06-09 12 unique unique abcdefghijkl"},
            {"doc_id":"2","raw_text":"中国 DataFlow 2023-07-01 20 abcdefghijkl"}
        ]))?,
        ..Default::default()
    })?;
    assert_eq!(report.tables.filtered_documents.len(), 2);
    for doc in report.tables.filtered_documents {
        assert_eq!(
            doc.filtered_tokens,
            ["中", "国", "Data", "Flow", "TIME_TOKEN", "NUM_TOKEN"]
        );
    }
    Ok(())
}

#[test]
fn fractional_sample_ratio_survives_catalog_and_execution() -> Result<()> {
    let catalog = Catalog::load()?;
    let def = catalog.definition("sample_corpus");
    assert!(def.value("sample_ratio", "1.1", &Value::Null).is_err());
    assert!(def.value("sample_ratio", "", &json!(0.5))?.is_null());
    let mut g = Workflow::default();
    let source = catalog.add(&mut g, "corpus_input", &[])?;
    let sample = catalog.add(
        &mut g,
        "sample_corpus",
        &[("sample_mode", "last"), ("sample_ratio", "0.25")],
    )?;
    let token = catalog.add(&mut g, "tokenize", &[])?;
    g.connect(
        &source,
        "corpus",
        &sample,
        "corpus_in",
        &catalog.port_compatibility,
    )?;
    g.connect(
        &sample,
        "sampled_corpus",
        &token,
        "corpus_in",
        &catalog.port_compatibility,
    )?;
    let report = analyze(Query {
        options: Plan::compile(g)?.options,
        documents: (0..8)
            .map(|i| textflow_compute::Document {
                doc_id: i.to_string(),
                raw_text: Some("words".into()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })?;
    assert_eq!(
        report
            .tables
            .filtered_documents
            .iter()
            .map(|d| &*d.doc_id)
            .collect::<Vec<_>>(),
        ["6", "7"]
    );
    Ok(())
}

#[test]
fn secondary_text_path_can_enable_its_own_regex_rules() -> Result<()> {
    let catalog = Catalog::load()?;
    let mut g = Workflow::default();
    let source = catalog.add(&mut g, "corpus_input", &[])?;
    let dict = catalog.add(&mut g, "dictionary_input", &[])?;
    let overlay = catalog.add(
        &mut g,
        "overlay_dictionary_rules",
        &[("overlay_rows_text", "regex_rules|alpha|beta|true")],
    )?;
    g.connect(
        &dict,
        "dictionary_set",
        &overlay,
        "dictionary_set_in",
        &catalog.port_compatibility,
    )?;
    for enabled in ["false", "true"] {
        let normalize = catalog.add(&mut g, "normalize_text", &[("apply_regex_rules", enabled)])?;
        let tokenize = catalog.add(&mut g, "tokenize", &[])?;
        g.connect(
            &source,
            "corpus",
            &normalize,
            "corpus_in",
            &catalog.port_compatibility,
        )?;
        g.connect(
            &normalize,
            "normalized_corpus",
            &tokenize,
            "corpus_in",
            &catalog.port_compatibility,
        )?;
    }
    let plan = Plan::compile(g.clone())?;
    assert!(!plan.options.apply_regex_rules);
    let (_, extra) = plan.rule_selection()?;
    assert_eq!(extra.len(), 1);
    let result = analyze(Query {
        options: plan.options,
        rules: extra.into(),
        documents: serde_json::from_value(json!([{"doc_id":"x","raw_text":"alpha"}]))?,
        ..Default::default()
    })?;
    assert_eq!(
        result.tables.filtered_documents[0].filtered_tokens,
        ["alpha"]
    );
    assert_eq!(
        result.tables.view("filtered_documents__2", 1)?.1[0]["filtered_tokens"],
        json!(["beta"])
    );
    g.node_mut(&dict).unwrap().config["apply_regex_rules"] = false.into();
    assert!(Plan::compile(g)?.rule_selection()?.1.is_empty());
    Ok(())
}
#[test]
fn project_defaults_use_real_groups_and_preserve_filter_values_and_saved_graphs() -> Result<()> {
    use crate::model::Corpus;
    let catalog = Catalog::load()?;
    let corpus = Corpus::from(vec![
        json!({"source":" Journal, A ","institution":"lab 1","year":2023}),
        json!({"source":" Journal, A ","institution":"lab 2","year":2022}),
        json!({"source":"Journal B","institution":"lab 2","year":2020}),
    ]);
    let mut g = Workflow::default();
    let mut keys = Vec::new();
    for kind in ["filter_by_metadata", "conditional_router"] {
        let def = catalog.definition(kind);
        let id = g.add_for_corpus(def, Default::default(), &corpus);
        let config = &g.node(&id).unwrap().config;
        assert_eq!(config["field"], "source");
        assert_eq!(config["values"], json!([" Journal, A "]));
        assert_eq!(def.initial_config(&Corpus::default())["values_text"], "");
        keys.push(id);
    }
    let groups = catalog.definition("group_compare").initial_config(&corpus);
    assert_eq!(groups["baseline_group"], "Journal, A");
    assert_eq!(groups["comparison_groups_text"], "");
    let def = catalog.definition("keyness_analysis");
    let cfg = def.initial_config(&corpus);
    assert_eq!(cfg["baseline_group"], "Journal, A");
    assert_eq!(cfg["comparison_group"], "Journal B");
    let years = Corpus::from(vec![
        json!({"source":"one","year":2024}),
        json!({"source":"one","year":2020}),
    ]);
    let cfg = def.initial_config(&years);
    assert_eq!(cfg["group_field"], "year");
    assert_eq!(cfg["baseline_group"], "2020");
    assert_eq!(cfg["comparison_group"], "2024");
    assert_eq!(
        def.initial_config(&Corpus::default())["comparison_group"],
        ""
    );
    let single = Corpus::from(vec![json!({"institution":"lab 1"})]);
    assert_eq!(def.initial_config(&single)["comparison_group"], "");
    for (kind, field) in [
        ("select_dictionary_tables", "selected_table_ids_text"),
        ("overlay_dictionary_rules", "overlay_rows_text"),
    ] {
        assert_eq!(catalog.definition(kind).initial_config(&corpus)[field], "");
    }
    g.node_mut(&keys[0]).unwrap().config =
        json!({"field":"institution","values_text":"OpenAI","future":1});
    let snapshot = serde_json::to_value(&g)?;
    let mut loaded: Workflow = serde_json::from_value(snapshot)?;
    loaded.add_for_corpus(def, Default::default(), &years);
    assert_eq!(&loaded.nodes[..g.nodes.len()], g.nodes.as_slice());
    Ok(())
}

#[test]
fn comparison_controls_round_trip_through_catalog_graph_and_execution() -> Result<()> {
    let catalog = Catalog::load()?;
    let def = catalog.definition("keyness_analysis");
    for (name, invalid) in [
        ("min_documents", "0"),
        ("min_documents", "1.5"),
        ("min_rate_difference", "-1"),
        ("p_adjustment", "invalid"),
        ("significance_level", "1.1"),
    ] {
        assert!(def.value(name, invalid, &Value::Null).is_err(), "{name}");
    }
    let mut graph = Workflow::default();
    let origin = catalog.add(&mut graph, "corpus_input", &[])?;
    let token = catalog.add(&mut graph, "tokenize", &[])?;
    let filter = catalog.add(&mut graph, "filter_terms", &[])?;
    graph.connect(
        &origin,
        "corpus",
        &token,
        "corpus_in",
        &catalog.port_compatibility,
    )?;
    graph.connect(
        &token,
        "token_corpus",
        &filter,
        "token_corpus_in",
        &catalog.port_compatibility,
    )?;
    for kind in ["group_compare", "keyness_analysis"] {
        let mut values = vec![
            ("group_field", "institution"),
            ("baseline_group", "A"),
            ("min_documents", "1"),
            ("min_rate_difference", "5.5"),
            ("count_unit", "document"),
            ("smoothing", "jeffreys"),
        ];
        if kind == "keyness_analysis" {
            values.extend([
                ("comparison_group", "B"),
                ("p_adjustment", "bonferroni"),
                ("significance_level", "0.05"),
            ]);
        } else {
            values.push(("comparison_groups_text", "B"));
        }
        let node = catalog.add(&mut graph, kind, &values)?;
        if kind == "keyness_analysis" {
            graph.node_mut(&node).unwrap().label = "两组按篇数复核".into();
        }
        graph.connect(
            &filter,
            "filtered_token_corpus",
            &node,
            "token_corpus_in",
            &catalog.port_compatibility,
        )?;
    }
    let saved = serde_json::to_value(&graph)?;
    let plan = Plan::compile(serde_json::from_value(saved)?)?;
    let options = plan.options.clone();
    let request = serde_json::to_value(&options)?;
    assert_eq!(request["keyness"]["min_rate_difference"], 5.5);
    assert_eq!(request["keyness"]["significance_level"], 0.05);
    assert_eq!(request["keyness"]["p_adjustment"], "bonferroni");
    assert_eq!(request["group_compare"]["count_unit"], "document");
    let mut report = analyze(Query {
        options,
        documents: serde_json::from_value(json!([
            {"doc_id":"1","institution":"A","raw_text":"solar storage"},
            {"doc_id":"2","institution":"B","raw_text":"battery battery solar storage"}
        ]))?,
        ..Default::default()
    })?;
    plan.label_primary_methods(&mut report);
    let notes = textflow_compute::exchange::analysis_report(&report, "复算")?.notes;
    assert!(
        notes
            .iter()
            .any(|n| n.contains("两组按篇数复核") && n.contains("Bonferroni"))
    );
    let groups = &report.tables.extra["group_compare_table"];
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["term"], "battery");
    assert_eq!(groups[0]["smoothed_ratio"], 3.);
    assert_eq!(groups[0]["comparison_per_10000"], 10000.);
    assert!(report.tables.extra["keyness_table"].is_empty());
    assert_eq!(
        report.operations["keyness_analysis"].details["test_count"],
        1
    );
    Ok(())
}
