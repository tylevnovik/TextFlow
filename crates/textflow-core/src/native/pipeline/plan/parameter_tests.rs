//! Compile the same typed catalog values accepted by the workflow editor and
//! verify execution through the standalone engine without a project database.
use super::*;
use crate::workflow::{CatalogEntry, Compatibility};
use textflow_compute::{Query, analyze};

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
