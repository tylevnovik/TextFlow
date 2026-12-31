use super::*;
use crate::{
    model::Workspace,
    workflow::{ConnectionRoute, Edge, Position},
};

fn workspace() -> Result<Workspace> {
    let catalog = Catalog::load()?;
    Ok(Workspace {
        node_definitions: catalog.node_definitions.into(),
        port_compatibility: catalog.port_compatibility,
        corpus: (1..=7)
            .map(|i| json!({"doc_id":format!("{i:03}")}))
            .collect::<Vec<_>>()
            .into(),
        ..Default::default()
    })
}

fn query(options: Options) -> Result<Query> {
    Ok(Query {
        documents: serde_json::from_value(json!([
            {"doc_id":"007","raw_text":"充电 公园 公园","institution":"甲","year":2025},
            {"doc_id":"003","raw_text":"公园 路灯 路灯","institution":"乙","year":2024},
            {"doc_id":"001","raw_text":"充电 路灯 车站","institution":"乙","year":2024}
        ]))?,
        options,
        ..Default::default()
    })
}

#[test]
fn quick_conversion_runs_the_same_statistics_and_respects_scope() -> Result<()> {
    let ws = workspace()?;
    let raw = json!({
        "min_token_length":1,"min_term_frequency":2,"filter_numeric_tokens":true,
        "cooccurrence_window":2,"min_cooccurrence":1,
        "feature_terms":true,"keywords":true,"keyword_method":"yake","top_k_per_doc":3,"top_k_project":7,
        "institution_keywords":true,"document_clusters":true,"keyword_clusters":true,
        "institution_topics":true,"cluster_k":2,"similarity":true,"similarity_method":"dice","min_similarity":0.1,
        "tuning":{"keyword_min_chars":2,"yake_include_title":false,"cooccurrence_score":"count"},
        "include_tokens":true,"audit":true,"preview_stages":true
    });
    let graph = ws.quick_workflow(vec!["007".into(), "003".into(), "001".into()], true, &raw)?;
    assert!(graph.native_profile());
    let preview = crate::inspect_workflow(&graph)
        .unwrap()
        .preview_input(&ws.corpus);
    assert_eq!((preview.matched, preview.total), (3, 7));
    assert_eq!(
        preview
            .examples
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["007", "003", "001"]
    );
    let plan = Plan::compile(serde_json::from_value(serde_json::to_value(&graph)?)?)?;
    assert!(plan.has("dictionary_input") && plan.has("apply_dictionary_rules"));
    assert_eq!(plan.config("filter_terms")["min_term_frequency"], 2);
    assert_eq!(
        plan.config("similarity_analysis")["feature_term_count"],
        "all"
    );
    assert_eq!(
        plan.config("feature_term_selection")["feature_term_count"],
        "all"
    );
    assert_eq!(plan.options.institution_topic_k, None);
    let quick_options: Options = serde_json::from_value(raw)?;
    assert_eq!(plan.options.tuning, quick_options.tuning);
    let expected = analyze(query(quick_options)?)?;
    let actual = analyze(query(plan.options)?)?;
    assert_eq!(
        serde_json::to_value(&actual.tables)?,
        serde_json::to_value(&expected.tables)?
    );
    let charge = actual
        .tables
        .frequency_table
        .iter()
        .find(|f| f.term == "充电")
        .unwrap();
    assert_eq!((charge.tf, charge.df), (2, 2));
    Ok(())
}

#[test]
fn quick_draft_matches_tuned_tables_after_report_serialization() -> Result<()> {
    let ws = workspace()?;
    for (method, unit, counting, trial) in [
        ("yake", "sentence", "fractional", true),
        ("auto", "window", "first", false),
        ("positionrank", "document", "full", false),
        ("nc_value", "window", "whole", false),
    ] {
        let mut raw = json!({
            "min_token_length":1,"max_token_length":24,"min_document_frequency":1,
            "language_mode":"mixed","tokenizer_backend":"jieba_exact","phrase_matching":"substring",
            "normalize_time_expr":true,"english_lemma":true,"lemma_exceptions_text":"Windows",
            "protect_negations":true,"apply_regex_rules":false,
            "cooccurrence_window":3,"min_cooccurrence":1,
            "keywords":true,"keyword_method":method,"top_k_per_doc":5,"top_k_project":11,
            "feature_terms":true,"similarity":true,"similarity_method":"jaccard",
            "institution_keywords":true,"document_clusters":true,"keyword_clusters":true,
            "institution_topics":true,"cluster_k":2,
            "include_tokens":true,"preview_stages":trial
        });
        raw["tuning"] = json!({
                "cooccurrence_unit":unit,"cross_sentence":false,"cooccurrence_score":"npmi",
                "pair_min_docs":1,"institution_keyword_counting":counting,"institution_topic_counting":counting,
                "institution_keyword_delimiters":"|","institution_topic_delimiters":"|",
                "institution_keyword_aliases":"甲校=甲大学","institution_topic_aliases":"甲校=甲大学",
                "keyword_min_chars":2,"project_min_docs":1,"project_scoring":"maximum",
                "yake_include_title":false,"yake_include_keywords":false,"yake_max_words":2,
                "rank_window":7,"rank_damping":0.71,"rank_iterations":43,
                "term_support":1,"nc_context_weight":0.33
        });
        let input = |options| -> Result<Query> {
            let mut data = query(options)?;
            for doc in &mut data.documents {
                doc.title = Some("仅供展示".into());
                doc.institution = Some("甲校|甲大学|乙集团".into());
                doc.metadata = json!({"keyword_field":"参考关键词"});
                doc.raw_text
                    .as_mut()
                    .unwrap()
                    .push_str("。不满意 Windows buses 2025年12月。");
            }
            Ok(data)
        };
        let quick = analyze(input(serde_json::from_value(raw)?)?)?;
        let graph = ws.quick_workflow(
            vec!["007".into(), "003".into(), "001".into()],
            true,
            &serde_json::to_value(&quick.options)?,
        )?;
        let plan = Plan::compile(serde_json::from_value(serde_json::to_value(graph)?)?)?;
        // Preserve dormant values when switching the method back, but do
        // not ship them as active settings or let them invalidate a fit.
        let authored = textflow_compute::AnalysisTuning::from_nodes(|k| plan.config(k))?;
        assert_eq!(authored, quick.options.tuning);
        let mut effective = serde_json::to_value(&authored)?;
        let defaults = serde_json::to_value(textflow_compute::AnalysisTuning::default())?;
        let mut dormant = Vec::new();
        if unit != "window" {
            dormant.push("cross_sentence");
        }
        if counting == "whole" {
            dormant.extend([
                "institution_keyword_aliases",
                "institution_keyword_delimiters",
                "institution_topic_aliases",
                "institution_topic_delimiters",
            ]);
        }
        if method != "positionrank" {
            dormant.extend(["rank_iterations", "rank_window", "rank_damping"]);
        }
        if !matches!(method, "yake" | "auto") {
            dormant.extend([
                "yake_max_words",
                "yake_include_title",
                "yake_include_keywords",
            ]);
        }
        if !matches!(method, "positionrank" | "nc_value") {
            dormant.push("term_support");
        }
        if method != "nc_value" {
            dormant.push("nc_context_weight");
        } else {
            dormant.push("project_scoring");
        }
        for k in dormant {
            effective[k] = defaults[k].clone();
        }
        assert_eq!(
            serde_json::to_value(&plan.options.tuning)?,
            effective,
            "{method}"
        );
        assert_eq!(plan.options.keyword_method, quick.options.keyword_method);
        assert_eq!(plan.options.institution_topic_k, None);
        let actual = analyze(input(plan.options)?)?;
        assert!(!actual.tables.cooccurrence_table.is_empty(), "{method}");
        let topics = &actual.tables.institution_topic_cooccurrence;
        assert!(!topics.is_empty(), "{method}");
        if counting == "fractional" {
            assert!(
                topics
                    .iter()
                    .all(|row| row.contribution == row.cooccurrence_count as f64 / 2.)
            );
            assert!(topics.iter().any(|row| &*row.institution == "甲大学"));
        }
        let expected = serde_json::to_value(quick.tables)?;
        for (key, value) in serde_json::to_value(actual.tables)?.as_object().unwrap() {
            assert_eq!(value, &expected[key], "{method} · {key}");
        }
    }
    Ok(())
}

#[test]
fn quick_conversion_without_dictionary_or_keywords_does_not_enable_them() -> Result<()> {
    let ws = workspace()?;
    let options = json!({"apply_regex_rules":false,"keyword_clusters":true,"document_clusters":true,
        "institution_topics":true,"cluster_k":3,"include_tokens":true});
    let graph = ws.quick_workflow(vec!["001".into()], false, &options)?;
    let plan = Plan::compile(graph)?;
    assert!(!plan.has("dictionary_input") && !plan.has("apply_dictionary_rules"));
    assert!(!plan.options.keywords && !plan.options.apply_regex_rules);
    assert_eq!(plan.options.cluster_k, 3);
    assert!(plan.options.feature_terms && plan.options.keyword_clusters);
    let expected = analyze(query(serde_json::from_value(options.clone())?)?)?;
    let mut actual = analyze(query(plan.options)?)?;
    // The workflow materializes the otherwise implicit feature selection.
    assert!(!actual.tables.selected_feature_terms.is_empty());
    actual.tables.selected_feature_terms.clear();
    assert_eq!(
        serde_json::to_value(actual.tables)?,
        serde_json::to_value(expected.tables)?
    );
    assert!(ws.quick_workflow(Vec::new(), false, &options).is_err());
    assert!(
        ws.quick_workflow(vec!["x".into(), "x".into()], false, &options)
            .is_err()
    );
    Ok(())
}

#[test]
fn institution_topics_preserve_the_original_model_route_and_reject_mixed_sources() -> Result<()> {
    let ws = workspace()?;
    let mut graph = ws.quick_workflow(vec!["001".into()],false,&json!({
        "keyword_clusters":true,"document_clusters":true,"institution_topics":true,"institution_topic_k":3
    }))?;
    assert_eq!(
        Plan::compile(graph.clone())?.options.institution_topic_k,
        Some(3)
    );
    let id = |kind: &str| {
        graph
            .nodes
            .iter()
            .find(|n| n.node_type == kind)
            .unwrap()
            .node_id
            .clone()
    };
    let doc = id("document_clustering");
    let target = id("institution_topic_analysis");
    let mut fixed = graph.clone();
    fixed.node_mut(&target).unwrap().config["institution_topic_basis"] = json!("keyword_members");
    let plan = Plan::compile(fixed.clone())?;
    assert!(plan.options.institution_keyword_members && plan.options.institution_topic_k.is_none());
    let b = &crate::inspect_workflow(&fixed).unwrap().bindings.nodes[&target];
    assert!(b.settings["分组依据"].contains("关键词聚类"));
    assert!(b.notices.iter().any(|s| s.contains("跨簇合计")));
    fixed.node_mut(&target).unwrap().config["institution_topic_basis"] = json!("ask");
    assert_eq!(
        crate::inspect_workflow(&fixed).unwrap_err().node_id,
        Some(target.clone())
    );
    let both = Edge {
        from_node: doc.clone(),
        to_node: target.clone(),
        from_port: "document_cluster_table".into(),
        to_port: "document_cluster_table_in".into(),
        ..Default::default()
    };
    assert!(
        graph
            .connected(&ws, &both, &ConnectionRoute::Direct, Position::default())
            .is_err()
    );
    graph.connect(
        &doc,
        &both.from_port,
        &target,
        &both.to_port,
        &ws.port_compatibility,
    )?;
    assert!(Plan::compile(graph).is_err());
    Ok(())
}

#[test]
fn raw_frequency_shortcut_has_an_executable_atomic_repair() -> Result<()> {
    let ws = workspace()?;
    for existing in [false, true] {
        let mut g = Workflow::default();
        let source = g.add(ws.definition("corpus_input").unwrap(), Position::default());
        let freq = g.add(
            ws.definition("frequency_statistics").unwrap(),
            Position::default(),
        );
        let route = if existing {
            ConnectionRoute::ViaTokenizer(
                g.add(ws.definition("tokenize").unwrap(), Position::default()),
            )
        } else {
            ConnectionRoute::InsertTokenizer
        };
        let edge = Edge {
            from_node: source.clone(),
            from_port: "corpus".into(),
            to_node: freq.clone(),
            to_port: "token_corpus_in".into(),
            ..Default::default()
        };
        let fixed = g.connected(&ws, &edge, &route, Position::default())?;
        assert_eq!((fixed.nodes.len(), fixed.edges.len()), (3, 2));
        let (completed, _, _) = g.tokenizer_repair(&ws, Position::default()).unwrap();
        assert_eq!(completed, fixed);
        if let ConnectionRoute::ViaTokenizer(id) = &route {
            let mut partial = g.clone();
            partial.connect(&source, "corpus", id, "corpus_in", &ws.port_compatibility)?;
            assert_eq!(
                partial
                    .tokenizer_repair(&ws, Position::default())
                    .unwrap()
                    .0,
                fixed
            );
        }
        assert!(g.edges.is_empty());
        let report = analyze(query(Plan::compile(fixed.clone())?.options)?)?;
        let charge = report
            .tables
            .frequency_table
            .iter()
            .find(|row| row.term == "充电")
            .unwrap();
        assert_eq!((charge.tf, charge.df), (2, 2));
        assert!(
            fixed
                .connected(&ws, &edge, &route, Position::default())
                .is_err()
        );
        g.connect(
            &source,
            "corpus",
            &freq,
            "token_corpus_in",
            &ws.port_compatibility,
        )?;
        g.edges[0]
            .extra
            .insert("annotation".into(), json!("retain"));
        assert!(Plan::compile(g.clone()).is_err());
        let (repaired, chosen, consumer) = g.tokenizer_repair(&ws, Position::default()).unwrap();
        assert_eq!(chosen, route);
        assert_eq!(consumer, freq);
        assert_eq!(repaired.edges[0].extra, g.edges[0].extra);
        assert_eq!(repaired.edges[0].edge_id, g.edges[0].edge_id);
        Plan::compile(repaired)?;
    }
    Ok(())
}

#[test]
fn audited_graphs_keep_their_bindings_and_move_missing_tables_to_preflight() -> Result<()> {
    let mut ws = workspace()?;
    for d in crate::semantic_nodes::definitions() {
        ws.node_definitions
            .to_mut()
            .push(serde_json::from_value(d)?);
    }
    let fixture = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/node-audit/graph-cases.csv"
    ));
    let rows = csv::Reader::from_reader(&fixture[..])
        .records()
        .collect::<Result<Vec<_>, _>>()?;
    let mut outcomes = (0, 0);
    for group in rows.chunk_by(|a, b| a[0] == b[0]) {
        let name = &group[0][0];
        let mut g = Workflow::default();
        for row in group {
            let id = g.add(
                ws.definition(&row[3]).context("缺节点")?,
                Default::default(),
            );
            let n = g.node_mut(&id).unwrap();
            n.node_id = row[2].to_owned();
            n.config = serde_json::from_str(&row[4])?;
            let pos: Value = serde_json::from_str(&row[5])?;
            n.position = serde_json::from_value(pos[0].clone())?;
            n.ui_state = pos[1].clone();
            for edge in row[6].split(" / ").filter(|x| !x.is_empty()) {
                let (source, input) = edge.split_once('→').context("缺输入")?;
                let (parent, output) = source.split_once('.').context("缺输出")?;
                g.edges.push(Edge {
                    edge_id: format!("e{}", g.edges.len()),
                    from_node: parent.into(),
                    from_port: output.into(),
                    to_node: row[2].into(),
                    to_port: input.into(),
                    extra: Default::default(),
                });
            }
        }

        if matches!(
            name,
            "term-inst-4" | "term-inst-7" | "inst-after" | "inst-base"
        ) {
            let err = crate::inspect_workflow(&g)
                .expect_err("keyword groups require an explicit decision");
            assert!(err.message.contains("怎样使用词簇"), "{name} {err:?}");
            let n = g
                .nodes
                .iter_mut()
                .find(|n| n.node_type == "institution_topic_analysis")
                .unwrap();
            n.config["institution_topic_basis"] = json!("refit");
        }
        if name == "hidden-join" {
            let issue = crate::inspect_workflow(&g).expect_err("a named table must be a real edge");
            assert!(issue.message.contains("right_table_in"));
            let wiring = g.wiring(&ws);
            assert_eq!(wiring.automatic.len(), 1);
            assert!(
                wiring.automatic[0]
                    .reason()
                    .unwrap()
                    .contains("term_document_table")
            );
            g = g.with_wires(&ws, &wiring.automatic)?;
        }
        let original = g.clone();
        let result = crate::inspect_workflow(&g);
        assert_eq!(g, original);
        if matches!(
            name,
            "implicit"
                | "focus-frequency"
                | "mode-contradiction"
                | "two-source"
                | "kw-as-feature"
                | "topic-as-cluster"
                | "semantic-evaluate"
                | "cross-graph"
                | "one-join"
        ) {
            let err = result.expect_err(name);
            if name == "one-join" {
                assert_eq!(err.node_id.as_deref(), Some("join_results4"));
                assert!(err.message.contains("right_table_in"), "{}", err.message);
            }
            outcomes.1 += 1;
            continue;
        }
        let report = result.unwrap_or_else(|e| panic!("{name} {e:?}")).bindings;
        outcomes.0 += 1;
        let find =
            |k: &str| &report.nodes[&g.nodes.iter().find(|n| n.node_type == k).unwrap().node_id];
        for node in report.nodes.values() {
            for input in &node.inputs {
                if let Some(source) = &input.source {
                    assert!(report.nodes.contains_key(source), "{name} {source}");
                }
            }
        }
        match name {
            "explicit-join" | "hidden-join" => {
                let join = find("join_results");
                let right = join
                    .inputs
                    .iter()
                    .find(|i| i.port == "right_table_in")
                    .unwrap();
                assert_eq!(right.key, "term_document_table");
                assert_eq!(right.via.is_empty(), name == "explicit-join");
                assert!(right.source.is_some());
                assert_eq!(find("term_document_analysis").outputs[0].consumers.len(), 1);
            }
            "inst-base" | "inst-after" => assert!(
                find("institution_topic_analysis")
                    .notices
                    .iter()
                    .any(|t| t.contains("重新拟合"))
            ),
            "cluster-alone" | "cluster-with-tm" => assert!(
                !report
                    .nodes
                    .values()
                    .any(|b| b.delivery.iter().any(|k| k == "topic_summary_table"))
            ),
            "repeat-join" => {
                let keys = g
                    .nodes
                    .iter()
                    .filter(|n| n.node_type == "join_results")
                    .map(|n| report.nodes[&n.node_id].outputs[0].key.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(keys, ["joined_table", "joined_table__2"]);
            }
            _ => {}
        }
    }
    assert_eq!(outcomes, (34, 9));
    Ok(())
}

#[test]
fn filtered_documents_are_accounted_for_even_when_their_vector_is_empty() -> Result<()> {
    let ws = workspace()?;
    let graph = ws.quick_workflow(
        vec!["001".into(), "003".into(), "007".into()],
        false,
        &json!({"document_clusters":true,"cluster_k":2,"include_tokens":true,"min_token_length":1}),
    )?;
    let plan = Plan::compile(graph)?;
    let mut q = query(serde_json::from_value(serde_json::to_value(
        &plan.options,
    )?)?)?;
    q.documents[2].raw_text = Some(" ".into());
    let r = analyze(q)?;
    let summary = super::super::super::history::comparison(&r, &plan);
    let value = &summary["coverage"][&plan.node("document_clustering").unwrap().node_id];
    assert_eq!(value["input"], 3);
    assert_eq!(value["assigned"], 2);
    assert_eq!(value["empty"], 1);
    assert_eq!(value["examples"][0]["doc_id"], "001");
    Ok(())
}

#[test]
fn wiring_respects_roles_stale_picks_optional_observations_and_absent_tokenizers() -> Result<()> {
    let mut ws = workspace()?;
    for def in crate::views::definitions() {
        ws.node_definitions
            .to_mut()
            .push(serde_json::from_value(def)?);
    }
    let make = |kinds: &[&str]| {
        let mut graph = Workflow::default();
        for k in kinds {
            graph.add(ws.definition(k).unwrap(), Default::default());
        }
        graph
    };
    let g = make(&["corpus_input", "tokenize", "frequency_statistics"]);
    let auto = g.wiring(&ws);
    assert_eq!(auto.automatic.len(), 2);
    let wired = g.with_wires(&ws, &auto.automatic)?;
    assert!(g.edges.is_empty());
    assert!(wired.with_wires(&ws, &auto.automatic).is_err());
    assert!(wired.wiring(&ws).automatic.is_empty());
    let b = crate::inspect_workflow(&wired).unwrap().bindings;
    assert!(
        b.nodes[&g.nodes[2].node_id].inputs[0]
            .via
            .contains("自动接线")
    );
    let raw = make(&["corpus_input", "frequency_statistics"]);
    assert!(raw.wiring(&ws).automatic.is_empty());
    let mut g = make(&["table_input", "table_input", "join_results"]);
    let wiring = g.wiring(&ws);
    assert!(wiring.automatic.is_empty());
    assert_eq!(
        wiring.choices.iter().map(Vec::len).collect::<Vec<_>>(),
        [2, 2]
    );
    let chose = g.with_wires(&ws, &[wiring.choices[0][1].clone()])?;
    let next = chose.wiring(&ws);
    assert_eq!(next.automatic.len(), 1);
    assert_eq!(next.automatic[0].from_node, g.nodes[0].node_id);
    g.nodes[2].config["left_artifact"] = "source_rows".into();
    assert!(g.wiring(&ws).automatic.is_empty());
    let graph = make(&[
        "keyword_clustering",
        "document_clustering",
        "institution_topic_analysis",
    ]);
    assert!(
        graph
            .wiring(&ws)
            .choices
            .iter()
            .any(|group| group.len() == 2 && group[0].to_node == graph.nodes[2].node_id)
    );
    let optional = make(&[
        "term_year_analysis",
        "graph_metrics",
        "technology_indicators",
    ]);
    let plan = optional.wiring(&ws);
    assert!(
        plan.automatic
            .iter()
            .all(|e| e.to_port != "graph_metric_table_in")
    );
    assert!(
        plan.automatic
            .iter()
            .any(|e| e.to_port == "term_year_table_in")
    );
    let reversible = make(&["sort_rows", "filter_rows"]);
    assert!(
        reversible.wiring(&ws).automatic.is_empty(),
        "must not choose cycle orientation"
    );
    Ok(())
}
