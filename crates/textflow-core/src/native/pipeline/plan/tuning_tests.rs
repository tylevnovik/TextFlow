//! Exercise the editor's typed values, real ports and pass allocation. The
//! compute crate already checks the declaration list against catalog defaults.
use super::*;
use crate::workflow::{CatalogEntry, Compatibility};
use textflow_compute::{AnalysisTuning, Query, RowCache, analyze, analyze_with_cache};

#[derive(serde::Deserialize)]
struct Catalog {
    node_definitions: Vec<CatalogEntry>,
    port_compatibility: Compatibility,
}

impl Catalog {
    fn read() -> Result<Self> {
        Ok(serde_json::from_str(include_str!(
            "../../../../../../resources/native-catalog.json"
        ))?)
    }
    fn definition(&self, kind: &str) -> &CatalogEntry {
        self.node_definitions
            .iter()
            .find(|d| d.kind == kind)
            .unwrap()
    }
    fn text(&self) -> Result<(Workflow, String)> {
        let mut graph = Workflow::default();
        let source = graph.add(self.definition("corpus_input"), Default::default());
        let token = graph.add(self.definition("tokenize"), Default::default());
        graph.node_mut(&token).unwrap().config["tokenizer_backend"] = json!("character");
        let filter = graph.add(self.definition("filter_terms"), Default::default());
        graph.connect(
            &source,
            "corpus",
            &token,
            "corpus_in",
            &self.port_compatibility,
        )?;
        graph.connect(
            &token,
            "token_corpus",
            &filter,
            "token_corpus_in",
            &self.port_compatibility,
        )?;
        Ok((graph, filter))
    }

    fn all(&self) -> Result<Workflow> {
        let (mut graph, _) = self.text()?;
        let mut sinks = Vec::new();
        for def in &self.node_definitions {
            if !AnalysisTuning::parameters(&def.kind).is_empty() {
                let id = graph.add(def, Default::default());
                if def.kind == "institution_topic_analysis" {
                    graph.node_mut(&id).unwrap().config["institution_topic_basis"] = json!("refit");
                }
                if def.kind == "technology_indicators" {
                    // Prevent the local calendar from changing the test request.
                    graph.node_mut(&id).unwrap().config["indicator_current_year"] = json!(2025);
                }
                sinks.push((id, def));
            }
        }
        for (target, def) in sinks {
            for port in &def.inputs {
                let input = port.port_id.as_str();
                // This fixture exercises the selectable topic models. The
                // alternative document-cluster input is covered by quick.rs.
                if def.kind == "institution_topic_analysis" && input == "document_cluster_table_in"
                {
                    continue;
                }
                let output = if input == "token_corpus_in" {
                    "filtered_token_corpus"
                } else {
                    input.strip_suffix("_in").unwrap()
                };
                let source = graph
                    .nodes
                    .iter()
                    .find(|n| n.outputs.iter().any(|p| p.port_id == output))
                    .with_context(|| format!("missing source for {}.{input}", def.kind))?
                    .node_id
                    .clone();
                graph.connect(&source, output, &target, input, &self.port_compatibility)?;
            }
        }
        Ok(graph)
    }
}

fn edit(graph: &Workflow, kind: &str, key: &str, value: Value) -> Result<Options> {
    let mut graph = graph.clone();
    let node = graph
        .nodes
        .iter_mut()
        .find(|n| n.node_type == kind)
        .unwrap();
    let method = match key {
        "yake_include_title" | "yake_include_keywords" | "yake_max_words" => Some("yake"),
        "rank_window" | "rank_damping" | "rank_iterations" => Some("textrank"),
        "nc_context_weight" => Some("nc_value"),
        "term_support" => Some("rake"),
        _ => None,
    };
    if let Some(method) = method {
        node.config["keyword_method"] = json!(method);
    }
    if key.starts_with("leiden_") {
        node.config["community_method"] = json!("leiden");
    }
    if key == "lda_iterations" {
        node.config["topic_algorithm"] = json!("lda");
    } else if key == "institution_lda_iterations" {
        node.config["institution_topic_algorithm"] = json!("lda");
    }
    if key.ends_with("_aliases") || key.ends_with("_delimiters") {
        let owner = if kind == "institution_keyword_analysis" {
            "institution_keyword_counting"
        } else {
            "institution_topic_counting"
        };
        node.config[owner] = json!("fractional");
    }
    node.config[key] = value;
    Ok(Plan::compile(graph)?.options)
}

#[test]
fn every_tuning_parameter_survives_real_ports_boundaries_and_serialization() -> Result<()> {
    let catalog = Catalog::read()?;
    let graph = catalog.all()?;
    let base = Plan::compile(graph.clone())?.options;
    assert_eq!(base.tuning, AnalysisTuning::default());
    assert!(serde_json::to_value(&base)?.get("tuning").is_none());
    let defaults = serde_json::to_value(&base.tuning)?;
    let mut covered = HashSet::new();
    for def in &catalog.node_definitions {
        let kind = def.kind.as_str();
        for &key in AnalysisTuning::parameters(kind) {
            let param = def.parameter(key).unwrap();
            let mut valid = Vec::new();
            let mut invalid = Vec::new();
            match param.kind.as_str() {
                "enum" => {
                    valid.extend(param.options.iter().map(|o| o["value"].clone()));
                    invalid.push(json!("invalid_choice"));
                }
                "boolean" => {
                    valid.extend([json!(true), json!(false)]);
                    invalid.push(json!("invalid_bool"));
                }
                "string" => {
                    valid.push(if key == "evaluation_k_values" {
                        json!("2-4,6")
                    } else if key == "topic_label_rules" {
                        json!("城市出行=轨道交通|公交\n#1=新能源")
                    } else if key.ends_with("_aliases") {
                        json!("甲大=甲大学\n乙大=乙大学")
                    } else {
                        json!("；|,")
                    });
                }
                "number" => {
                    let ui = def.ui["layout"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|field| field["config_key"] == key)
                        .unwrap();
                    valid.push(ui["min"].clone());
                    if ui["step"] == 1 {
                        let min = ui["min"].as_i64().unwrap();
                        invalid.push(json!(min - 1));
                        let max = ui["max"].as_i64();
                        valid.push(json!(max.unwrap_or(min + 3)));
                        invalid.push(json!(1.5));
                        if let Some(max) = max {
                            invalid.push(json!(max + 1));
                        }
                        // A numeric editor may accept alternate integer
                        // spellings. A stored number must still compile.
                        let integer = if key == "rank_window" { 2 } else { min };
                        for text in [format!("{integer}.0"), format!("{integer}e0")] {
                            if let Ok(value) = def.value(key, &text, &param.default_value) {
                                let output = edit(&graph, kind, key, value).with_context(|| {
                                    format!("{kind}.{key} accepted {text} but cannot compile it")
                                })?;
                                assert_eq!(serde_json::to_value(output.tuning)?[key], integer);
                            }
                        }
                    } else {
                        invalid.push(json!(ui["min"].as_f64().unwrap() - 0.01));
                        valid.extend([json!(0.37), ui["max"].clone()]);
                        invalid.push(json!(ui["max"].as_f64().unwrap() + 0.01));
                    }
                    if key == "rank_window" {
                        valid.push(json!(2));
                        invalid.push(json!(1));
                    }
                }
                other => panic!("{kind}.{key}: untested editor type {other}"),
            }
            let as_text = |v: &Value| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            };
            for v in valid {
                let value = def
                    .value(key, &as_text(&v), &param.default_value)
                    .with_context(|| format!("{kind}.{key}={v}"))?;
                let options =
                    edit(&graph, kind, key, value).with_context(|| format!("{kind}.{key}={v}"))?;
                let mut expected = defaults.clone();
                if key == "institution_lda_iterations" {
                    expected["institution_topic_algorithm"] = json!("lda");
                }
                if key.ends_with("_aliases") || key.ends_with("_delimiters") {
                    let owner = if kind == "institution_keyword_analysis" {
                        "institution_keyword_counting"
                    } else {
                        "institution_topic_counting"
                    };
                    expected[owner] = json!("fractional");
                }
                expected[key] = if defaults[key].is_f64() {
                    json!(v.as_f64().unwrap())
                } else {
                    v.clone()
                };
                assert_eq!(
                    serde_json::to_value(&options.tuning)?,
                    expected,
                    "{kind}.{key}={v}"
                );
                let wire = serde_json::to_value(&options)?;
                assert_eq!(wire.get("tuning").is_none(), expected == defaults);
                let roundtrip: Options = serde_json::from_value(wire)?;
                assert_eq!(roundtrip.tuning, options.tuning);
                if expected != defaults {
                    covered.insert(key);
                }
            }
            for v in invalid {
                assert!(
                    def.value(key, &as_text(&v), &param.default_value).is_err(),
                    "{kind}.{key} editor accepted {v}"
                );
                assert!(
                    edit(&graph, kind, key, v.clone()).is_err(),
                    "{kind}.{key} compiler accepted {v}"
                );
            }
        }
    }
    assert_eq!(covered.len(), defaults.as_object().unwrap().len());
    Ok(())
}

#[derive(Default)]
struct Cache(HashMap<String, ([u8; 32], Vec<u8>)>);
impl RowCache for Cache {
    fn load(&mut self, id: &str, key: &[u8; 32]) -> Option<Vec<u8>> {
        self.0
            .get(id)
            .filter(|(old, _)| old == key)
            .map(|(_, row)| row.clone())
    }
    fn put(&mut self, id: &str, key: &[u8; 32], row: &[u8]) {
        self.0.insert(id.into(), (*key, row.to_vec()));
    }
}

#[test]
fn duplicate_branch_edits_reuse_preparation_and_never_reuse_changed_results() -> Result<()> {
    let catalog = Catalog::read()?;
    let (mut graph, filter) = catalog.text()?;
    let mut branches = vec![];
    for _ in 0..2 {
        let words = graph.add(catalog.definition("keyword_extraction"), Default::default());
        let institution = graph.add(
            catalog.definition("institution_keyword_analysis"),
            Default::default(),
        );
        graph.connect(
            &filter,
            "filtered_token_corpus",
            &words,
            "token_corpus_in",
            &catalog.port_compatibility,
        )?;
        graph.connect(
            &words,
            "keyword_table",
            &institution,
            "keyword_table_in",
            &catalog.port_compatibility,
        )?;
        branches.push((words, institution));
    }
    let mut old = graph.clone();
    for node in &mut old.nodes {
        for &key in AnalysisTuning::parameters(&node.node_type) {
            node.config.as_object_mut().unwrap().remove(key);
        }
    }
    let mut cache = Cache::default();
    let mut run = |flow: Workflow, hits: usize| -> Result<(String, Value, Value)> {
        let plan = Plan::compile(flow)?;
        assert_eq!(plan.options.analysis_passes.len(), 1);
        let wire = serde_json::to_value(&plan.options)?;
        let request = || -> Result<Query> {
            Ok(Query {
                options: serde_json::from_value(wire.clone())?,
                documents: serde_json::from_value(json!([
                    {"doc_id":"A","year":2024,"institution":"工大","raw_text":"alpha alpha battery"},
                    {"doc_id":"B","year":2025,"institution":"工大","raw_text":"beta battery catalyst"}
                ]))?,
                ..Default::default()
            })
        };
        let result = analyze_with_cache(request()?, Some(&mut cache), |_, _| {})?;
        assert_eq!(result.reuse.as_ref().unwrap().hits, hits);
        let cold = analyze(request()?)?;
        assert_eq!(result.input_sha256, cold.input_sha256);
        let tables = serde_json::to_value(result.tables)?;
        assert_eq!(tables, serde_json::to_value(cold.tables)?);
        Ok((result.input_sha256, wire, tables))
    };
    let baseline = run(old, 0)?;
    assert_eq!(run(graph.clone(), 2)?, baseline);
    assert!(baseline.1.get("tuning").is_none());
    assert!(
        baseline.1["analysis_passes"][0]["options"]
            .get("tuning")
            .is_none()
    );
    assert_eq!(
        baseline.2["keyword_result"],
        baseline.2["keyword_result__2"]
    );
    let (words, institution) = &branches[1];
    // The catalog's engine default resolves to the same algorithm. Putting
    // another operator's field on the wrong node must also be a no-op.
    graph.node_mut(words).unwrap().config["keyword_method"] = json!("tfidf");
    graph.node_mut(institution).unwrap().config["keyword_min_chars"] = json!(99);
    assert_eq!(run(graph.clone(), 2)?, baseline);
    let saved = graph.clone();
    graph.node_mut(words).unwrap().config["keyword_min_chars"] = json!(7);
    graph.node_mut(words).unwrap().config["project_scoring"] = json!("documents");
    graph.node_mut(words).unwrap().config["project_min_docs"] = json!(2);
    graph.node_mut(institution).unwrap().config["institution_keyword_by_year"] = json!(false);
    graph.node_mut(institution).unwrap().config["institution_keyword_min_count"] = json!(2);
    graph.nodes.reverse();
    let (digest, options, tables) = run(graph, 2)?;
    assert_ne!(digest, baseline.0);
    assert!(options.get("tuning").is_none());
    let second = &options["analysis_passes"][0]["options"]["tuning"];
    assert_eq!(second["keyword_min_chars"], 7);
    assert_eq!(second["institution_keyword_min_count"], 2);
    for name in ["keyword_result", "institution_keyword_cooccurrence"] {
        assert_eq!(tables[name], baseline.2[name]);
        assert_ne!(tables[format!("{name}__2")], baseline.2[name]);
    }
    let words = tables["keyword_result__2"].as_array().unwrap();
    let projects = words
        .iter()
        .filter(|row| row["scope"] == "project")
        .collect::<Vec<_>>();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["keyword"], "battery");
    assert_eq!(projects[0]["score"], 2.);
    let relations = tables["institution_keyword_cooccurrence__2"]
        .as_array()
        .unwrap();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0]["keyword"], "battery");
    assert!(relations[0]["year"].is_null());
    assert_eq!(run(saved, 2)?, baseline);
    Ok(())
}

#[test]
fn fixed_year_and_undirected_cooccurrences_are_compilation_contracts() -> Result<()> {
    let c = Catalog::read()?;
    let g = c.all()?;
    let year = |v: Value| edit(&g, "technology_indicators", "indicator_current_year", v);
    let mut missing = g.clone();
    let n = missing
        .nodes
        .iter_mut()
        .find(|n| n.node_type == "technology_indicators")
        .unwrap();
    n.config["indicator_current_year"] = Value::Null;
    let id = n.node_id.clone();
    let issue = crate::inspect_workflow(&missing).unwrap_err();
    assert_eq!(issue.node_id, Some(id));
    assert!(issue.message.contains("基准年份"), "{issue:?}");
    for year_number in [1998, 2004, 2031] {
        let first = year(json!(year_number))?;
        let second = year(json!(year_number))?;
        assert_eq!(
            first.technology.as_ref().unwrap().indicator_current_year,
            year_number
        );
        assert_eq!(serde_json::to_vec(&first)?, serde_json::to_vec(&second)?);
    }
    let mut created = Workflow::default();
    let id = created.add(c.definition("technology_indicators"), Default::default());
    assert!(created.node(&id).unwrap().config["indicator_current_year"].is_i64());
    let error = edit(
        &g,
        "main_path_analysis",
        "main_path_mode",
        json!("directed_citation_or_weighted_backbone"),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("共现词对没有引用方向"));
    Ok(())
}
