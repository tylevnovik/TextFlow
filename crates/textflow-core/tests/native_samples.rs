//! Run the bundled NTRS reference graphs and replay their saved requests.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{field, rows},
};

#[path = "native_samples/bundled.rs"]
mod bundled;
#[path = "native_samples/ingest.rs"]
mod ingest;

fn sandbox() -> Result<(tempfile::TempDir, Session)> {
    let temp = tempfile::tempdir()?;
    let ws = temp.path().join("workspace");
    let session = Session::new(Config::for_workspace(ws)?);
    Ok((temp, session))
}

#[test]
#[ignore = "Runs the bundled NTRS reference projects"]
fn native_teaching_workflows() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let ws = temp.path().join("workspace");
    let projects = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap()
        .recent_projects;
    assert_eq!(projects.len(), bundled::SAMPLES.len());
    let mut summary = vec![];
    let mut originals = std::collections::BTreeMap::new();
    for expected in bundled::SAMPLES {
        let project = projects
            .iter()
            .find(|p| p.id == expected.id)
            .with_context(|| format!("Missing reference project {}", expected.id))?;
        let id = &project.id;
        let inputs = expected.check_inputs(
            &session
                .execute(OpenProject, &json!({"project_id":id}), |_| {})?
                .workspace
                .unwrap(),
        )?;
        assert_eq!(project.document_count, inputs.len());
        if expected.id == bundled::MIXED {
            for (doc_id, record) in inputs {
                assert_eq!(
                    originals.get(&doc_id),
                    Some(&record),
                    "Mixed record {doc_id} changed"
                );
            }
        } else {
            for (doc_id, record) in inputs {
                ensure!(
                    originals.insert(doc_id, record).is_none(),
                    "Duplicate paper/patent ID"
                );
            }
        }
        let clock = std::time::Instant::now();
        let snapshot = session
            .execute(
                RunWorkflow,
                &json!({"project_id":id,"run_mode":"full","execution_mode":"auto"}),
                |_| {},
            )
            .with_context(|| format!("Executing {}", project.name))?
            .workspace
            .unwrap();
        let elapsed = clock.elapsed().as_millis();
        let p = snapshot.current_project.unwrap();
        let r = p.latest().context("No run")?;
        let plan = &r["execution_plan"];
        assert_eq!(r["status"], "completed");
        assert_eq!(plan["mode"], "rust");
        assert_eq!(rows(&r["node_runs"]).len(), 34);
        assert_eq!(rows(&plan["groups"]).len(), 1);
        assert_eq!(rows(&plan["groups"][0]["node_ids"]).len(), 3);
        assert_eq!(snapshot.corpus.len(), project.document_count);
        let count = expected.sampled;
        assert_eq!(r["processed_document_count"], count);
        assert_eq!(plan["operations"]["sample_corpus"]["output_count"], count);
        let algorithm = expected.algorithm;
        assert_eq!(
            plan["operations"]["topic_modeling"]["details"]["algorithm"],
            algorithm
        );
        let focus = &p.results["focus_term_summary"][0];
        println!(
            "{} · {elapsed} ms · {algorithm} · {count} docs\n{:?}",
            project.name, p.result_counts
        );
        let before = focus["tokens_before"]
            .as_u64()
            .context("Missing input token count")?;
        let after = focus["tokens_after"]
            .as_u64()
            .context("Missing focused token count")?;
        assert!(after > 0 && after < before);
        for &key in textflow_core::model::RESULT_ORDER {
            ensure!(
                p.result_counts.contains_key(key),
                "{} missing {key}",
                project.name
            );
            if !matches!(
                key,
                "metadata_audit_table" | "audit_table" | "link_prediction_table"
            ) {
                ensure!(p.result_counts[key] > 0, "{} empty {key}", project.name);
            }
        }
        assert_eq!(
            p.result_counts["technology_indicator_table"],
            p.result_counts["technology_classification_table"]
        );
        assert_eq!(
            p.result_counts["graph_node_table"],
            p.result_counts["graph_metric_table"]
        );
        assert_eq!(
            p.result_counts["graph_node_table"],
            p.result_counts["community_table"]
        );
        assert_eq!(plan["operations"]["topic_modeling"]["input_count"], count);
        assert_eq!(p.result_counts["filtered_documents"], count);
        let modeled = count - expected.empty_ids.len();
        let coverage = r["comparison_snapshot"]["coverage"]
            .as_object()
            .context("missing document coverage")?;
        assert_eq!(coverage.len(), 2);
        for detail in coverage.values() {
            assert_eq!(detail["input"], count);
            assert_eq!(detail["assigned"], modeled);
            assert_eq!(detail["missing"], expected.empty_ids.len());
            assert_eq!(detail["empty"], expected.empty_ids.len());
            for id in expected.empty_ids.iter() {
                assert!(
                    rows(&detail["examples"])
                        .iter()
                        .any(|e| e["doc_id"] == *id && e["token_count"] == 0)
                );
            }
        }
        assert_eq!(p.result_counts["document_topic_table"], modeled);
        assert_eq!(p.result_counts["clustering_result"], modeled);
        for format in ["csv", "xlsx", "png", "html"] {
            ensure!(
                rows(&p.results["report_files"]).iter().any(|f| f
                    .as_str()
                    .is_some_and(|v| v.ends_with(format) && project.path.join(v).is_file())),
                "{format} export missing"
            );
        }
        let request = project.path.join(field(plan, "request_path"));
        let query = textflow_compute::exchange::load(&request)?;
        let independent = textflow_compute::analyze(query)?;
        assert_eq!(independent.input_sha256, plan["input_sha256"]);
        expected.check_coverage(&independent, &snapshot.corpus);
        for (key, &expected) in &p.result_counts {
            if key == "report_files" {
                continue;
            }
            let data = session.call(LoadResult, &json!({"project_id":id,"key":key}), |_| {})?;
            let (total, items) = independent.tables.view(key, usize::MAX)?;
            assert_eq!(total, expected, "{key}");
            assert_eq!(rows(&data["rows"]).len(), expected);
            for (i, (x, y)) in rows(&data["rows"]).iter().zip(items).enumerate() {
                ensure!(*x == y, "{} {key} row {i} changed", project.name);
            }
        }
        summary.push(json!({"id":id,"name":project.name,"source_records":project.document_count,"documents":count,"modeled_documents":modeled,"empty_document_ids":expected.empty_ids,"algorithm":algorithm,"nodes":34,"elapsed_ms":elapsed,
            "statistics_ms":plan["statistics_ms"],"vectors_ms":plan["vectors_ms"],"compute_ms":plan["total_compute_ms"],
            "io":plan["io"],"inner_ms":plan["elapsed_ms"],
            "workers":plan["workers"],"parallel":plan["parallel_branches"],"fused":3,"results":p.result_counts,"replayed":true}));
    }
    assert!(!ws.join("cache/engine.log").exists());
    println!("SAMPLES_JSON={}", json!(summary));
    Ok(())
}
#[test]
#[ignore = "Needs prepared catalog and NTRS workspace"]
fn catalog_connected_graph() -> Result<()> {
    use std::collections::{HashMap, HashSet};
    let (_temp, mut session) = sandbox()?;
    let ws = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let sample = ws
        .recent_projects
        .iter()
        .find(|v| v.id == bundled::PAPERS)
        .unwrap();
    let id = &sample.id;
    let ws = session
        .execute(OpenProject, &json!({"project_id":id}), |_| {})?
        .workspace
        .unwrap();
    let original = ws.corpus.first().context("Missing paper")?;
    let reviewed_id = field(original, "doc_id");
    let review = session.call(
        CreateReviewTask,
        &json!({"project_id":id,"task":{"review_type":"document_patch","payload":{
            "doc_id":reviewed_id,"document_patch":{"author":"Reviewed"}
        }}}),
        |_| {},
    )?["task"]["review_id"]
        .clone();
    let project = ws.current_project.as_ref().unwrap();
    let mut graph = project.workflow().unwrap().clone();
    let kinds = graph
        .nodes
        .iter()
        .map(|n| n.node_type.clone())
        .collect::<HashSet<_>>();
    for spec in ws.node_definitions.iter() {
        // This fixture runs without a model library. The speech sink is
        // exercised with a verified worker by tests/speech.rs.
        if !kinds.contains(&spec.kind)
            && spec.kind != "save_wav"
            && !textflow_core::views::is_view(&spec.kind)
            && !textflow_core::workflow::DOCUMENT_NODES
                .iter()
                .any(|&(id, _)| id == spec.kind)
            && !textflow_core::semantic::NODES
                .iter()
                .any(|&(id, _)| id == spec.kind)
        {
            graph.add(spec, Default::default());
        }
    }
    let keys = graph
        .nodes
        .iter()
        .map(|n| (n.node_type.clone(), n.node_id.clone()))
        .collect::<HashMap<_, _>>();
    assert!(ws.definition("save_wav").is_some());
    assert_eq!(
        keys.len()
            + 1 // local speech model
            + textflow_core::workflow::DOCUMENT_NODES.len()
            + textflow_core::semantic::NODES.len()
            + textflow_core::views::NODES.len(),
        ws.node_definitions.len()
    );
    assert_eq!(keys.len(), 50);
    let mut years = ws
        .corpus
        .iter()
        .filter_map(|doc| doc["year"].as_i64())
        .collect::<Vec<_>>();
    years.sort_unstable();
    let median = years.get(years.len() / 2).context("No publication years")?;
    for (kind, changes) in [
        (
            "conditional_router",
            json!({"field":"year","operator":"gte","values_text":median.to_string()}),
        ),
        (
            "filter_by_metadata",
            json!({"field":"doc_id","operator":"contains","values_text":"NTRS-"}),
        ),
        (
            "select_dictionary_tables",
            json!({"selected_table_ids_text":"Standard_Terms,stopwords"}),
        ),
        (
            "overlay_dictionary_rules",
            json!({"overlay_rows_text":"standard_terms|optical|optics|true"}),
        ),
        (
            "group_compare",
            json!({"baseline_group":"NASA Goddard Space Flight Center","comparison_groups_text":"NASA Langley Research Center"}),
        ),
        (
            "keyness_analysis",
            json!({"baseline_group":"NASA Goddard Space Flight Center","comparison_group":"NASA Langley Research Center"}),
        ),
        ("result_gate", json!({"threshold":-1})),
        (
            "manual_review_gate",
            json!({"review_id":review,"status":"resolved"}),
        ),
    ] {
        let cfg = &mut graph.node_mut(&keys[kind]).unwrap().config;
        for (key, value) in changes.as_object().unwrap() {
            cfg[key] = value.clone();
        }
    }
    graph.edges.retain(|e| {
        !(e.to_node == keys["apply_dictionary_rules"] && e.to_port == "dictionary_set_in"
            || e.to_node == keys["clean_text"])
    });
    for (source, out, target, input) in [
        (
            "dictionary_input",
            "dictionary_set",
            "select_dictionary_tables",
            "dictionary_set_in",
        ),
        (
            "select_dictionary_tables",
            "dictionary_set",
            "overlay_dictionary_rules",
            "dictionary_set_in",
        ),
        (
            "overlay_dictionary_rules",
            "dictionary_set",
            "apply_dictionary_rules",
            "dictionary_set_in",
        ),
        ("corpus_input", "corpus", "split_corpus", "corpus_in"),
        (
            "sample_corpus",
            "sampled_corpus",
            "filter_by_metadata",
            "corpus_in",
        ),
        (
            "filter_by_metadata",
            "filtered_corpus",
            "conditional_router",
            "corpus_in",
        ),
        (
            "conditional_router",
            "matched_corpus",
            "merge_corpora",
            "corpus_in",
        ),
        (
            "conditional_router",
            "unmatched_corpus",
            "merge_corpora",
            "corpus_in",
        ),
        ("merge_corpora", "corpus", "bucket_by_time", "corpus_in"),
        ("merge_corpora", "corpus", "clean_text", "corpus_in"),
        (
            "filter_terms",
            "filtered_token_corpus",
            "keyness_analysis",
            "token_corpus_in",
        ),
        (
            "filter_terms",
            "filtered_token_corpus",
            "group_compare",
            "token_corpus_in",
        ),
        (
            "document_clustering",
            "document_cluster_table",
            "cluster_evaluation",
            "document_cluster_table_in",
        ),
        (
            "frequency_statistics",
            "frequency_table",
            "join_results",
            "left_table_in",
        ),
        (
            "keyness_analysis",
            "keyness_table",
            "join_results",
            "right_table_in",
        ),
        (
            "cluster_evaluation",
            "cluster_evaluation_table",
            "result_gate",
            "metric_table_in",
        ),
        (
            "frequency_statistics",
            "frequency_table",
            "save_svg",
            "render_in",
        ),
        ("join_results", "joined_table", "result_gate", "payload_in"),
        (
            "result_gate",
            "passed_table",
            "manual_review_gate",
            "payload_in",
        ),
        (
            "manual_review_gate",
            "approved_payload",
            "save_csv",
            "table_in",
        ),
    ] {
        graph
            .connect(
                &keys[source],
                out,
                &keys[target],
                input,
                &ws.port_compatibility,
            )
            .with_context(|| format!("{source} to {target}"))?;
    }
    graph.nodes.reverse();
    let save = session
        .execute(SaveProject, &project.workflow_patch(&graph), |_| {})?
        .workspace
        .unwrap();
    assert_eq!(save.workflow().unwrap().nodes.len(), 50);
    let run = |s: &mut Session| -> Result<_> {
        Ok(s.execute(
            RunWorkflow,
            &json!({"project_id":id,"execution_mode":"auto","run_mode":"incremental"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
    };
    let first = run(&mut session)?;
    let r = first.latest().unwrap();
    let plan = &r["execution_plan"];
    assert_eq!(rows(&r["node_runs"]).len(), 48);
    assert_eq!(plan["shared_inputs"]["group_index"], 1);
    let counts = &first.result_counts;
    assert_eq!(counts["time_bucket_assignments"], 180);
    assert_eq!(counts["split_assignments"], 240);
    assert!(counts["joined_table"] > 0 && counts["group_compare_table"] > 0);
    assert_eq!(counts["passed_table"], counts["joined_table"]);
    assert_eq!(counts["blocked_payload"], counts["joined_table"]);
    assert_eq!(counts["approved_payload"], 0);
    let outcomes = &first.results;
    assert_eq!(outcomes["result_gate_summary"][0]["passed"], true);
    assert_eq!(outcomes["review_gate_summary"][0]["waiting"], true);
    assert_eq!(outcomes["review_gate_summary"][0]["status"], "open");
    let route = &outcomes["conditional_route_summary"][0];
    assert_eq!(route["corpus_input_count"], 180);
    let hits = route["matched_count"]
        .as_u64()
        .context("Missing route hits")?;
    let misses = route["unmatched_count"]
        .as_u64()
        .context("Missing route misses")?;
    assert!(hits > 0 && misses > 0);
    assert_eq!(hits + misses, 180);
    assert!(
        rows(&outcomes["audit_table"])
            .iter()
            .any(|v| v["rule_entry_id"] == "runtime-standard_terms-1")
    );
    let request = sample.path.join(field(plan, "request_path"));
    let resolved = session
        .execute(
            ApplyReviewResolution,
            &json!({"project_id":id,"review_id":review,"resolution":{"decision":"resolve"}}),
            |_| {},
        )?
        .workspace
        .context("Missing reviewed workspace")?;
    let reviewed = resolved
        .corpus
        .iter()
        .find(|d| d["doc_id"] == reviewed_id)
        .context("Reviewed paper missing")?;
    assert_eq!(reviewed["author"], "Reviewed");
    assert_eq!(
        reviewed["extra_metadata"]["source_url"],
        original["extra_metadata"]["source_url"]
    );
    drop(resolved);
    let second = run(&mut session)?;
    assert_eq!(
        second.results["review_gate_summary"][0]["status"],
        "resolved"
    );
    assert_eq!(
        second.result_counts["approved_payload"],
        counts["joined_table"]
    );
    assert_eq!(second.result_counts["blocked_payload"], 0);
    assert_eq!(
        second.latest().unwrap()["execution_plan"]["reused_documents"],
        180
    );
    let q = textflow_compute::exchange::load(&request)?;
    let original = textflow_compute::analyze(q)?;
    assert_eq!(original.input_sha256, plan["input_sha256"]);
    assert_eq!(
        original.tables.extra["review_gate_summary"][0]["status"],
        "open"
    );
    assert!(original.tables.extra["approved_payload"].is_empty());
    println!(
        "Connected {} catalog entries, {} executing nodes, {} joined keys, review snapshot replayed",
        keys.len(),
        rows(&r["node_runs"]).len(),
        counts["joined_table"]
    );
    Ok(())
}
#[test]
#[ignore = "Runs the bundled NTRS reference projects"]
fn repeated_analytics_follow_ports_through_export_and_replay() -> Result<()> {
    use textflow_core::workflow::Edge;
    let (_tmp, mut session) = sandbox()?;
    let initial = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let sample = initial
        .recent_projects
        .iter()
        .find(|p| p.id == bundled::PAPERS)
        .unwrap();
    let id = &sample.id;
    let ws = session
        .execute(OpenProject, &json!({"project_id":id}), |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let mut graph = project.workflow().unwrap().clone();
    let id_for = |k: &str| {
        graph
            .nodes
            .iter()
            .find(|n| n.node_type == k)
            .unwrap()
            .node_id
            .clone()
    };
    let old = id_for("cooccurrence_analysis");
    let net = id_for("build_network");
    let png = id_for("save_png");
    let csv = id_for("save_csv");
    let xlsx = id_for("save_xlsx");
    let html = id_for("save_html_report");
    let mut larger = graph.node(&old).unwrap().clone();
    larger.node_id = "zz-wide".to_string();
    larger.label = "宽窗口共现".to_string();
    larger.config = json!({"cooccurrence_window":11,"min_cooccurrence":1});
    let mut csv2 = graph.node(&csv).unwrap().clone();
    csv2.node_id = "zz-csv".to_string();
    csv2.config["file_prefix"] = "wide".into();
    graph.nodes.extend([larger, csv2]);
    graph.edges.push(Edge {
        edge_id: "input-wide".into(),
        to_node: "zz-wide".into(),
        ..graph
            .edges
            .iter()
            .find(|e| e.to_node == old)
            .unwrap()
            .clone()
    });
    // A downstream analysis is unique but needs the second pass, a separate CSV
    // sink sees just the second projection, and a workbook may contain both.
    for edge in graph
        .edges
        .iter_mut()
        .filter(|e| e.to_node == net && e.from_node == old)
    {
        edge.from_node = "zz-wide".into();
    }
    for (sink, input) in [
        ("zz-csv", "table_in"),
        (&png, "render_in"),
        (&xlsx, "table_in"),
        (&html, "report_in"),
    ] {
        graph.connect(
            "zz-wide",
            "cooccurrence_table",
            sink,
            input,
            &ws.port_compatibility,
        )?;
    }
    graph.nodes.reverse();
    let inspection =
        textflow_core::inspect_workflow(&graph).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    assert_eq!(inspection.fused.len(), 1);
    session.execute(SaveProject, &project.workflow_patch(&graph), |_| {})?;
    let run = |s: &mut Session| -> Result<_> {
        Ok(s.execute(
            RunWorkflow,
            &json!({"project_id":id,"run_mode":"incremental","execution_mode":"rust"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
    };
    let first = run(&mut session)?;
    let history = first.latest().unwrap();
    let plan = &history["execution_plan"];
    let main = "cooccurrence_table";
    let second = "cooccurrence_table__2";
    ensure!(plan["analysis_passes"] == 2, "plan {plan}");
    assert_eq!(plan["analysis_outputs"][main]["node_id"], old);
    assert_eq!(plan["analysis_outputs"][second]["node_id"], "zz-wide");
    assert_eq!(plan["analysis_outputs"]["graph_edge_table"]["pass"], 2);
    assert_ne!(first.results[main], first.results[second]);
    let request = sample.path.join(field(plan, "request_path"));
    let query = textflow_compute::exchange::load(&request)?;
    let replay = textflow_compute::analyze(textflow_compute::exchange::load(&request)?)?;
    assert_eq!(replay.input_sha256, plan["input_sha256"]);
    let mut standalone = query;
    let mut pass = standalone.options.analysis_passes.remove(0).options;
    pass.corpus_graph = standalone.options.corpus_graph.take();
    pass.corpus_stages = std::mem::take(&mut standalone.options.corpus_stages);
    standalone.options = pass;
    let only = textflow_compute::analyze(standalone)?;
    for key in [main, second, "graph_edge_table", "graph_metric_table"] {
        let items = session.call(LoadResult, &json!({"project_id":id,"key":key}), |_| {})?;
        let expect = replay.tables.view(key, usize::MAX)?;
        assert!(expect.0 > 0);
        assert_eq!(expect.1, rows(&items["rows"]));
        if key != main {
            assert_eq!(
                expect,
                only.tables
                    .view(textflow_compute::result_base(key), usize::MAX)?
            );
        }
    }
    for (key, node) in [(main, old.as_str()), (second, "zz-wide")] {
        let item = rows(&history["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .unwrap();
        assert_eq!(item["node_id"], node);
        let preview = rows(&history["node_runs"])
            .iter()
            .find(|a| a["node_id"] == node)
            .unwrap();
        assert_eq!(
            preview["output_previews"][main]["row_count"],
            first.result_counts[key]
        );
    }
    let artifact = |id: &str| {
        rows(&history["artifacts"])
            .iter()
            .find(|a| a["node_id"] == id && a["kind"] == "export")
            .unwrap()
    };
    let first_csv = rows(&artifact(&csv)["output_files"]);
    assert!(
        !first_csv
            .iter()
            .any(|f| f.as_str().unwrap().contains(second))
    );
    let isolated = rows(&artifact("zz-csv")["output_files"]);
    assert_eq!(isolated.len(), 1);
    assert!(isolated[0].as_str().unwrap().contains(second));
    let pngs = rows(&artifact(&png)["output_files"]);
    for suffix in ["cooccurrence.png", "cooccurrence__2.png"] {
        ensure!(
            pngs.iter().any(|p| p
                .as_str()
                .is_some_and(|p| p.ends_with(suffix) && sample.path.join(p).exists())),
            "no {suffix} in {pngs:?}"
        );
    }
    let file = artifact(&html)["output_files"][0].as_str().unwrap();
    let page = std::fs::read_to_string(sample.path.join(file))?;
    assert!(page.contains("宽窗口共现"));
    let second_run = run(&mut session)?;
    assert_eq!(
        second_run.latest().unwrap()["execution_plan"]["reused_documents"],
        180
    );
    assert_eq!(first.results[second], second_run.results[second]);
    Ok(())
}
#[test]
#[ignore = "Requires the bundled NTRS reference workspace"]
fn text_routes_share_only_safe_work_and_keep_their_own_sources() -> Result<()> {
    let (_tmp, mut session) = sandbox()?;
    let initial = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let sample = initial
        .recent_projects
        .iter()
        .find(|p| p.id == bundled::PAPERS)
        .unwrap();
    let id = &sample.id;
    let ws = session
        .execute(OpenProject, &json!({"project_id":id}), |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let g = project.workflow().unwrap();
    let token = g.nodes.iter().find(|n| n.node_type == "tokenize").unwrap();
    let (mut candidate, copy) = g.branch_analysis(
        &token.node_id,
        Default::default(),
        false,
        &ws.port_compatibility,
    )?;
    let alt = candidate.node_mut(&copy).unwrap();
    alt.config["enable_ngrams"] = false.into();
    alt.label = "仅单词".into();
    candidate.nodes.reverse();
    textflow_core::inspect_workflow(&candidate)
        .map_err(|i| anyhow::anyhow!("{} {:?}", i.message, i.node_id))?;
    session.execute(SaveProject, &project.workflow_patch(&candidate), |_| {})?;
    let run = |s: &mut Session| -> Result<_> {
        Ok(s.execute(
            RunWorkflow,
            &json!({"project_id":id,"run_mode":"incremental","execution_mode":"rust"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap())
    };
    let first = run(&mut session)?;
    let latest = first.latest().unwrap();
    let plan = &latest["execution_plan"];
    let meta = &plan["analysis_outputs"];
    assert_eq!(meta["frequency_table__2"]["route"], 2);
    assert_eq!(meta["cooccurrence_table__2"]["route"], 2);
    let check_exports = |result: &serde_json::Value, enabled: bool| -> Result<()> {
        use std::io::Read;
        let paths = rows(&result["report_files"])
            .iter()
            .filter_map(|path| path.as_str())
            .map(|path| sample.path.join(path))
            .collect::<Vec<_>>();
        let csv = paths.iter().find(|p| p.ends_with("frequency_table__2.csv"));
        assert_eq!(csv.is_some(), enabled);
        if let Some(path) = csv {
            assert!(std::fs::metadata(path)?.len() > 0);
        }
        let workbook = paths.iter().find(|p| p.ends_with("tables.xlsx")).unwrap();
        let mut book = zip::ZipArchive::new(std::fs::File::open(workbook)?)?;
        let mut xml = String::new();
        book.by_name("xl/workbook.xml")?.read_to_string(&mut xml)?;
        assert!(xml.contains(r#"sheet name="词频""#));
        assert_eq!(xml.contains(r#"sheet name="词频 · 2"#), enabled);
        Ok(())
    };
    check_exports(&first.results, false)?;
    assert_eq!(plan["text_routes"][0]["documents"], 180);
    assert_eq!(plan["text_routes"][1]["documents"], 180);
    assert_eq!(latest["processed_document_count"], 180);
    for item in rows(&plan["text_routes"]) {
        assert_eq!(item["reused"], 0);
    }
    let request = sample.path.join(field(plan, "request_path"));
    let mut query = textflow_compute::exchange::load(&request)?;
    let whole = textflow_compute::analyze(textflow_compute::exchange::load(&request)?)?;
    assert_eq!(whole.input_sha256, plan["input_sha256"]);
    query.options = query.options.text_routes.remove(0).options;
    let alternate = textflow_compute::analyze(query)?;
    for key in [
        "filtered_documents",
        "frequency_table",
        "cooccurrence_table",
        "audit_table",
        "similarity_table",
        "keyword_result",
        "graph_edge_table",
        "topic_summary_table",
        "technology_indicator_table",
    ] {
        let k = format!("{key}__2");
        let rows2 = whole.tables.view(&k, usize::MAX)?;
        if key == "cooccurrence_table" {
            let row = rows2.1.first().context("missing cooccurrence row")?;
            let mut evidence = json!({"project_id":id,"run_id":latest["run_id"],"result_key":k,
                "expected_count": row["cooccurrence_count"],"target":{"term":row["term_a"],"second":row["term_b"]}});
            let view = session
                .execute(Concordance, &evidence, |_| {})?
                .concordance
                .unwrap();
            assert_eq!(view.window, Some(alternate.options.cooccurrence_window));
            assert_eq!(view.occurrences as u64, row["cooccurrence_count"]);
            assert_eq!(
                view.focused,
                alternate.options.focus.as_ref().is_some_and(|cfg| cfg
                    .consumers
                    .contains(&textflow_compute::Projection::CooccurrenceAnalysis))
            );
            let exported = session
                .execute(
                    ExportConcordance,
                    &json!({"project_id":id,"handle":view.handle}),
                    |_| {},
                )?
                .value;
            let mut csv = csv::Reader::from_path(field(&exported["files"][0], "path"))?;
            let header = csv.headers()?.clone();
            let position = |key: &str| header.iter().position(|item| item == key).unwrap();
            let rows = csv.records().collect::<Result<Vec<_>, _>>()?;
            assert_eq!(rows.len(), view.occurrences);
            for hit in rows {
                let tokens: Vec<String> = serde_json::from_str(&hit[position("窗口词项 JSON")])?;
                assert!(tokens.iter().any(|t| t == &view.target.term));
                assert!(
                    tokens
                        .iter()
                        .any(|t| Some(t) == view.target.second.as_ref())
                );
                assert!(tokens.len() <= view.window.unwrap());
                assert_eq!(
                    hit[position("结束词序")].parse::<usize>()? + 1
                        - hit[position("起始词序")].parse::<usize>()?,
                    tokens.len()
                );
            }
            evidence["expected_count"] = json!(view.occurrences + 1);
            assert!(session.execute(Concordance, &evidence, |_| {}).is_err());
        }
        ensure!(
            rows2 == alternate.tables.view(key, usize::MAX)?,
            "extra path differs for {key}"
        );
        let stored = session.call(LoadResult, &json!({"project_id":id,"key":k}), |_| {})?;
        ensure!(
            rows(&stored["rows"]) == rows2.1,
            "archived and independent {k} differ"
        );
    }
    assert_ne!(first.result_counts["filtered_documents"], 0);
    for key in [
        "frequency_table",
        "term_document_table",
        "term_year_table",
        "cooccurrence_table",
    ] {
        let other = format!("{key}__2");
        let request = json!({"project_id":id,"run_id":latest["run_id"],"left":key,"right":other});
        let reply = session.execute(CompareCounts, &request, |_| {})?;
        let comparison = reply.packed.context("missing count table")?;
        let summary = &reply.value["summary"];
        assert_eq!(
            comparison.len(),
            first.result_counts[key] + summary["仅右表"].as_u64().unwrap() as usize
        );
        assert_eq!(
            comparison.len(),
            first.result_counts[&other] + summary["仅左表"].as_u64().unwrap() as usize
        );
        assert!(!comparison.is_empty());
        if key == "frequency_table" {
            let mut scope = textflow_core::table::Selection::default();
            scope.sort = Some(("left_count".to_owned(), true));
            comparison.select_changes(&mut scope, "", None, textflow_core::table::Changes::Left);
            let export = json!({"project_id":id,"handle":reply.value["handle"],"scope":"left","sort":scope.sort});
            let response = session.execute(ExportCounts, &export, |_| {})?.value;
            assert_eq!(response["rows"], scope.visible.len());
            let mut source = csv::Reader::from_path(field(&response["files"][0], "path"))?;
            let keys = source.headers()?.clone();
            let term = keys.iter().position(|s| s == "term").unwrap();
            let delta = keys.iter().position(|s| s == "count_delta").unwrap();
            let filter = keys.iter().position(|s| s == "filter_scope").unwrap();
            let sort = keys.iter().position(|s| s == "sort_by").unwrap();
            let exported = source.records().collect::<Result<Vec<_>, _>>()?;
            assert_eq!(exported.len(), scope.visible.len());
            for (row, i) in exported.iter().zip(scope.visible) {
                assert_eq!(&row[0], latest["run_id"].as_str().unwrap());
                assert_eq!(
                    &row[term],
                    textflow_files::spreadsheet_text(comparison.cell(i, "term").as_str().unwrap())
                );
                assert!(row[delta].is_empty());
                assert_eq!(&row[filter], "仅左表");
                assert_eq!(&row[sort], "left_count");
            }
            drop(comparison);
            assert!(session.execute(ExportCounts, &export, |_| {}).is_err());
        } else if key == "cooccurrence_table" {
            let export =
                json!({"project_id":id,"handle":reply.value["handle"],"scope":"all","sort":null});
            let response = session.execute(ExportCounts, &export, |_| {})?.value;
            let mut source = csv::Reader::from_path(field(&response["files"][0], "path"))?;
            let keys = source.headers()?.clone();
            let row = source.records().next().unwrap()?;
            let details: serde_json::Value =
                serde_json::from_slice(&std::fs::read(field(&response["files"][1], "path"))?)?;
            for (side, k) in [("left", key), ("right", other.as_str())] {
                let basis = &latest["execution_plan"]["count_inputs"][k];
                assert_eq!(details[side]["input"], *basis);
                let column = keys
                    .iter()
                    .position(|s| s == format!("{side}_window"))
                    .unwrap();
                assert_eq!(row.get(column).unwrap(), basis["window"].to_string());
            }
        }
    }
    for (run, other) in [
        ("unknown", "frequency_table__2"),
        (field(latest, "run_id"), "term_year_table__2"),
    ] {
        let payload = json!({"project_id":id,"run_id":run,"left":"frequency_table","right":other});
        assert!(session.execute(CompareCounts, &payload, |_| {}).is_err());
    }
    for include in [false, true] {
        let bundle = session.execute(
            ExportProject,
            &json!({"project_id":id,"from_snapshot":true,"run_id":latest["run_id"],"formats":["csv"],"include_audit":include}),
            |_| {},
        )?.value;
        let output = std::path::Path::new(bundle["export_dir"].as_str().unwrap());
        for suffix in ["", "__2"] {
            assert!(
                output
                    .join(format!("frequency_table{suffix}.csv"))
                    .is_file()
            );
            for name in ["filtered_documents", "audit_table"] {
                assert_eq!(
                    output.join(format!("{name}{suffix}.csv")).is_file(),
                    include
                );
            }
        }
    }
    assert_ne!(
        first.result_counts["frequency_table"],
        first.result_counts["frequency_table__2"]
    );
    let target = alternate.tables.frequency_table.iter().find(|row| {
        whole
            .tables
            .frequency_table
            .iter()
            .any(|other| other.term == row.term && other.tf != row.tf)
    });
    if let Some(t) = target {
        let observed=session.execute(Concordance,&json!({"project_id":id,"run_id":latest["run_id"],"result_key":"frequency_table__2","target":{"term":t.term}}),|_|{})?;
        let kwic = observed.concordance.unwrap();
        assert_eq!(kwic.occurrences, t.tf);
    }
    let unique = whole
        .tables
        .frequency_table
        .iter()
        .find(|row| {
            !alternate
                .tables
                .frequency_table
                .iter()
                .any(|other| other.term == row.term)
        })
        .context("missing phrase exclusive to the first route")?;
    let find_term = |s: &mut Session, key: &str| {
        s.execute(Concordance,&json!({"project_id":id,"run_id":latest["run_id"],"result_key":key,"target":{"term":unique.term}}),|_|{})
    };
    assert_eq!(
        find_term(&mut session, "frequency_table")?
            .concordance
            .unwrap()
            .occurrences,
        unique.tf
    );
    assert_eq!(
        find_term(&mut session, "frequency_table__2")?
            .concordance
            .unwrap()
            .occurrences,
        0
    );
    let again = run(&mut session)?;
    let meta = &again.latest().unwrap()["execution_plan"];
    for item in rows(&meta["text_routes"]) {
        assert_eq!(item["reused"], 180);
    }
    assert_eq!(meta["reused_documents"], 180);
    let filter = g
        .nodes
        .iter()
        .find(|n| n.node_type == "filter_terms")
        .unwrap();
    let (mut filters, second_filter) = g.branch_analysis(
        &filter.node_id,
        Default::default(),
        true,
        &ws.port_compatibility,
    )?;
    filters.node_mut(&second_filter).unwrap().config["min_term_frequency"] = 7.into();
    session.execute(SaveProject, &again.workflow_patch(&filters), |_| {})?;
    let both = session
        .execute(
            RunWorkflow,
            &json!({"project_id":id,"run_mode":"full","execution_mode":"rust"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let trace = &both.latest().unwrap()["execution_plan"];
    assert_eq!(trace["text_routes"][0]["reused"], 0);
    assert_eq!(trace["text_routes"][1]["reused"], 180);
    assert_eq!(trace["text_routes"][1]["shared_from"], 1);
    assert_eq!(trace["reused_documents"], 0);
    assert!(both.result_counts["frequency_table"] > both.result_counts["frequency_table__2"]);
    check_exports(&both.results, true)?;
    let again = run(&mut session)?;
    check_exports(&again.results, true)?;
    assert_eq!(
        again.latest().unwrap()["execution_plan"]["reused_documents"],
        180
    );
    Ok(())
}
#[test]
#[ignore = "Runs the bundled NTRS reference projects"]
fn resource_reserve_rejects_early_and_refreshes_audit_on_reuse() -> Result<()> {
    use serde_json::Value;
    use std::{collections::BTreeSet, fs};
    use textflow_core::{
        engine::{Action, RunControl},
        resources::{self, Decision, MIB},
    };

    let (_temp, mut studio) = sandbox()?;
    let project = studio
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap()
        .recent_projects
        .remove(0);
    let id = &project.id;
    let root = &project.path;
    studio.execute(OpenProject, &json!({"project_id":id}), |_| {})?;
    let workflow = |mode| json!({"project_id":id,"run_mode":mode,"execution_mode":"rust"});
    let watched = |mib| RunControl::watched().with_memory_reserve_mib(Some(mib));
    let allowed = |s: &mut Session, action: Action, p: &Value, mib: u64| -> Result<_> {
        let mut observed = None;
        let reply = s.execute_watched(action, p, watched(mib), |event| {
            if let Some(detail) = event.detail
                && detail["resources"].is_object()
            {
                observed = detail["resources"]["budget"]["configured_reserve_mib"].as_u64();
            }
        })?;
        assert_eq!(observed, Some(mib));
        Ok(reply)
    };
    let audit = |run: &Value, mib: u64| -> Result<()> {
        let plan = &run["execution_plan"];
        let decision: Decision = serde_json::from_value(plan["resources"].clone())?;
        assert_eq!(decision.budget.configured_reserve_mib, Some(mib));
        assert_eq!(decision.budget.reserve_bytes, mib * MIB);
        assert_eq!(plan["workers"], decision.estimate.threads);
        assert_eq!(decision.estimated_bytes, decision.estimate.bytes());
        let dir = root.join("runs").join(field(run, "run_id"));
        let logs: Value = serde_json::from_slice(&fs::read(dir.join("logs.json"))?)?;
        assert_eq!(logs, run["logs"]);
        assert!(
            rows(&logs)
                .iter()
                .any(|e| e["step"] == "内存检查" && e["message"] == decision.summary())
        );
        Ok(())
    };

    let saved = allowed(&mut studio, RunWorkflow, &workflow("full"), 1)?
        .workspace
        .unwrap();
    let first = saved.current_project.as_ref().unwrap();
    let run = first.latest().context("missing original run")?;
    audit(run, 1)?;
    let selected = saved
        .corpus
        .iter()
        .take(3)
        .map(|d| &d["doc_id"])
        .collect::<Vec<_>>();
    let quick = json!({"project_id":id,"doc_ids":selected,"options":{"include_tokens":true}});
    let old_quick = allowed(&mut studio, QuickAnalyze, &quick, 2)?.value;
    assert_eq!(old_quick["resources"]["budget"]["reserve_bytes"], 2 * MIB);
    let table =
        json!({"project_id":id,"key":"frequency_table","input_sha256":old_quick["input_sha256"]});
    let old_table = studio.call(LoadQuickTable, &table, |_| {})?;
    assert!(!rows(&old_table["rows"]).is_empty());

    let manifest = fs::read(root.join("project.json"))?;
    let runs = || -> std::io::Result<BTreeSet<_>> {
        fs::read_dir(root.join("runs"))?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    };
    let original_runs = runs()?;
    let csv = rows(&first.results["report_files"])
        .iter()
        .filter_map(Value::as_str)
        .find(|file| file.ends_with("frequency_table.csv"))
        .context("missing CSV")?;
    let original_csv = fs::read(root.join(csv))?;
    let artifact = rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "frequency_table")
        .context("missing historical frequency table")?;
    let historical = json!({"project_id":id,"artifact_id":artifact["artifact_id"]});
    let original_rows = studio.call(LoadArtifactPayload, &historical, |_| {})?;
    assert!(!rows(&original_rows).is_empty());
    let current = json!({"project_id":id,"key":"frequency_table"});

    // The largest representable reserve exceeds physical RAM. On hosts
    // without measurements, exercise the invalid setting path instead.
    let impossible = if resources::memory().is_some() {
        u64::MAX / MIB
    } else {
        u64::MAX
    };
    let mut changed = quick.clone();
    changed["doc_ids"].as_array_mut().unwrap().pop();
    for (action, request) in [
        (RunWorkflow, workflow("full")),
        (RunWorkflow, workflow("incremental")),
        (QuickAnalyze, changed),
    ] {
        let mut progress = 0f32;
        let error = studio
            .execute_watched(action, &request, watched(impossible), |event| {
                progress = progress.max(event.progress);
            })
            .err()
            .context("an impossible reserve was accepted")?;
        ensure!(format!("{error:#}").contains("预留"), "{error:#}");
        assert!(progress < 0.1, "{action:?} reached analysis");
        assert_eq!(runs()?, original_runs);
        assert!(
            fs::read(root.join("project.json"))? == manifest,
            "{action:?} changed the manifest"
        );
        assert!(
            fs::read(root.join(csv))? == original_csv,
            "{action:?} changed the CSV"
        );
        assert_eq!(
            studio.call(LoadResult, &current, |_| {})?["rows"],
            original_rows
        );
        assert_eq!(
            studio.call(LoadArtifactPayload, &historical, |_| {})?,
            original_rows
        );
        assert_eq!(studio.call(LoadQuickTable, &table, |_| {})?, old_table);
    }

    let fresh = allowed(&mut studio, QuickAnalyze, &quick, 3)?.value;
    assert_eq!(fresh["resources"]["budget"]["reserve_bytes"], 3 * MIB);
    assert_eq!(fresh["input_sha256"], old_quick["input_sha256"]);
    assert_eq!(fresh["results"], old_quick["results"]);
    let next = allowed(&mut studio, RunWorkflow, &workflow("incremental"), 4)?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert!(next.run_history.starts_with(&first.run_history));
    assert_eq!(next.run_history.len(), first.run_history.len() + 1);
    let reused = next.latest().unwrap();
    audit(reused, 4)?;
    let trace = &reused["execution_plan"];
    assert_eq!(trace["resources"]["estimate"]["reissue"], true);
    assert_eq!(
        run["execution_plan"]["resources"]["estimate"]["reissue"],
        false
    );
    assert_eq!(trace["result_reuse_source"], run["run_id"]);
    assert_eq!(trace["input_sha256"], run["execution_plan"]["input_sha256"]);
    let params = |run: &Value| -> Result<Value> {
        Ok(serde_json::from_slice(&fs::read(
            root.join(field(run, "params_snapshot_path")),
        )?)?)
    };
    let snapshot = params(run)?;
    assert!(snapshot["runtime_profile"].get("resources").is_none());
    assert_eq!(params(reused)?, snapshot);
    assert_eq!(
        studio.call(LoadArtifactPayload, &historical, |_| {})?,
        original_rows
    );
    Ok(())
}

#[test]
#[ignore = "Runs the bundled NTRS reference projects"]
fn identical_incremental_runs_publish_independent_artifacts_and_link_the_computation() -> Result<()>
{
    use std::fs;
    let (_tmp, mut s) = sandbox()?;
    let project = s
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap()
        .recent_projects
        .remove(0);
    let id = &project.id;
    let loaded = s
        .execute(OpenProject, &json!({"project_id":id}), |_| {})?
        .workspace
        .unwrap();
    let mut moved = loaded.workflow().unwrap().clone();
    moved.nodes[0].position.x += 75.;
    let run = |s: &mut Session, mode: &str| -> Result<_> {
        let p = s
            .execute(
                RunWorkflow,
                &json!({"project_id":id,"run_mode":mode}),
                |_| {},
            )?
            .workspace
            .unwrap()
            .current_project
            .unwrap();
        Ok((p.latest().unwrap().clone(), p.results, p.result_counts))
    };
    let (first, results, counts) = run(&mut s, "full")?;
    let source = field(&first, "run_id");
    let csv = rows(&results["report_files"])
        .iter()
        .filter_map(|f| f.as_str())
        .find(|f| f.ends_with("frequency_table.csv"))
        .unwrap();
    let old = project.path.join(csv);
    let data = fs::read(&old)?;
    fs::write(&old, b"edited")?;
    let mut previous = source.to_string();
    for i in 0..2 {
        if i == 1 {
            s.execute(
                SaveProject,
                &loaded
                    .current_project
                    .as_ref()
                    .unwrap()
                    .workflow_patch(&moved),
                |_| {},
            )?;
        }
        let (again, output, rows_now) = run(&mut s, "incremental")?;
        if i == 1 {
            assert_ne!(again["workflow_hash"], first["workflow_hash"]);
            assert_eq!(
                again["execution_plan"]["execution_hash"],
                first["execution_plan"]["execution_hash"]
            );
        }
        let current = field(&again, "run_id");
        let t = &again["execution_plan"];
        assert_ne!(current, previous);
        assert_eq!(again["incremental_scope"]["previous_run_id"], previous);
        assert_eq!(t["result_reuse_source"], source);
        assert_eq!(t["io"]["request_reused"], true);
        assert_eq!(t["input_sha256"], first["execution_plan"]["input_sha256"]);
        assert_eq!(t["total_compute_ms"].as_f64(), Some(0.));
        assert_eq!(t["groups"], json!([]));
        assert!(
            rows(&again["node_runs"])
                .iter()
                .any(|v| v["node_type"] == "topic_modeling"
                    && v["cache_hit"] == true
                    && v["duration_ms"] == 0)
        );
        assert_eq!(rows_now, counts);
        assert_eq!(t["io"]["reused_files"], rows(&output["report_files"]).len());
        assert_eq!(again["comparison_snapshot"], first["comparison_snapshot"]);
        let comparison = s.call(
            CompareRuns,
            &json!({"project_id":id,"left_run_id":source,"right_run_id":current}),
            |_| {},
        )?;
        let topics = &comparison["topic_comparison"][0];
        assert_eq!(topics["available"], true, "{topics}");
        assert_eq!(topics["matched"], topics["left"]["topic_count"]);
        assert_eq!(
            topics["right"]["document_count"],
            counts["document_topic_table"]
        );
        assert!(rows(&topics["pairs"]).iter().all(|pair| {
            pair["similarity"] == 1.0 && rows(&pair["years"]).iter().all(|year| year["delta"] == 0)
        }));
        assert!(
            rows(&topics["pairs"])
                .iter()
                .any(|pair| !rows(&pair["years"]).is_empty())
        );
        assert_ne!(
            again["artifacts"][0]["artifact_id"],
            first["artifacts"][0]["artifact_id"]
        );
        let dir = project.path.join("runs").join(current);
        for file in [
            "request.json.gz",
            "params_snapshot.json",
            "corpus_snapshot.json",
            "logs.json",
            "logs.txt",
        ] {
            assert!(dir.join(file).is_file(), "{file}");
        }
        for name in rows(&output["report_files"])
            .iter()
            .map(|v| v.as_str().unwrap())
        {
            assert!(name.starts_with(&format!("runs/{current}/")));
            let file = project.path.join(name);
            if name.ends_with(".html") {
                let html = fs::read_to_string(file)?;
                assert!(
                    html.contains(current)
                        && html.contains(source)
                        && html.contains("复用该次计算")
                );
                assert!(html.contains("<svg") && html.contains("<tbody>"));
            } else if name.ends_with("frequency_table.csv") {
                assert_eq!(fs::read(file)?, data);
            } else {
                assert_eq!(
                    fs::read(file)?,
                    fs::read(project.path.join(name.replacen(current, source, 1)))?
                );
            }
        }
        assert_eq!(fs::read(&old)?, b"edited");
        previous = current.into();
    }
    // An external write to even an unrelated table revokes the proof. A
    // fresh analysis can still reuse per-document data, never stale timings.
    {
        let db = rusqlite::Connection::open(project.path.join("project.db"))?;
        db.execute("CREATE TABLE test_external_revision(id INTEGER)", [])?;
    }
    let (recomputed, _, _) = run(&mut s, "incremental")?;
    assert!(recomputed["execution_plan"]["result_reuse_source"].is_null());
    assert_eq!(recomputed["execution_plan"]["io"]["request_reused"], false);
    assert!(
        recomputed["execution_plan"]["total_compute_ms"]
            .as_f64()
            .unwrap()
            > 0.
    );
    let (fresh, _, _) = run(&mut s, "full")?;
    assert!(fresh["execution_plan"]["result_reuse_source"].is_null());
    assert_eq!(fresh["execution_plan"]["io"]["request_reused"], false);
    assert_eq!(fresh["execution_plan"]["reused_documents"], 0);
    Ok(())
}
#[test]
#[ignore = "Uses the bundled native catalog"]
fn checked_file_options_cannot_silently_change_the_import() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let mut call = |op, p: &serde_json::Value| session.execute(op, p, |_| {});
    call(LoadWorkspace, &json!({}))?;
    let created = call(CreateProject, &json!({"name":"逐文件读取"}))?
        .workspace
        .unwrap();
    let dir = created.recent_projects[0].path.join("corpus/imported");
    let project = created.current_project.unwrap();
    let a = temp.path().join("甲.csv");
    let b = temp.path().join("乙.csv");
    std::fs::write(&a, "id,title,text\n1,甲,第一条材料\n")?;
    let set = |title: &str| {
        std::fs::write(
            &b,
            format!("文件说明\nid;title;text\n2;{title};第二条材料\n"),
        )
    };
    set("旧标题")?;
    let mut request = json!({"project_id":project.id,"file_paths":[a,b],"import_template":project.import_template,"interactive":true,
        "readers":[{"path":a},{"path":b,"options":{"header_row":2,"delimiter":"semicolon"}}]});
    let confirm = |preview: &serde_json::Value, req: &mut serde_json::Value| {
        req["readers"] = json!([
            preview["samples"][0]["reader"],
            preview["samples"][1]["reader"]
        ]);
        req["previewed"] = true.into();
    };
    let preview = call(InspectSources, &request)?.value;
    assert_eq!(
        preview["samples"][1]["examples"][0]["mapped"]["title"],
        "旧标题"
    );
    confirm(&preview, &mut request);
    set("新标题")?;
    let failed = call(ImportProjectFiles, &request)
        .err()
        .context("Changed input unexpectedly imported")?;
    ensure!(format!("{failed:#}").contains("预览后已改变"), "{failed:#}");
    assert_eq!(std::fs::read_dir(&dir)?.count(), 0);
    let rolled_back = call(LoadWorkspace, &json!({}))?.workspace.unwrap();
    assert!(
        rolled_back.corpus.is_empty()
            && rolled_back.current_project.unwrap().source_files.is_empty()
    );
    let updated = call(InspectSources, &request)?.value;
    confirm(&updated, &mut request);
    let ok = call(ImportProjectFiles, &request)?.workspace.unwrap();
    assert_eq!(ok.corpus.len(), 2);
    assert_eq!(ok.corpus[1]["title"], "新标题");
    assert_eq!(
        ok.corpus[1]["raw_text"],
        updated["samples"][1]["examples"][0]["mapped"]["raw_text"]
    );
    let record = &ok.current_project.unwrap().source_files[1];
    assert_eq!(record["reader"]["header_row"], 2);
    assert_eq!(record["reader"]["delimiter"], "semicolon");
    assert_eq!(record["sha256"], updated["samples"][1]["reader"]["sha256"]);
    assert_ne!(record["sha256"], preview["samples"][1]["reader"]["sha256"]);
    assert_eq!(std::fs::read_dir(&dir)?.count(), 2);
    Ok(())
}
#[test]
#[ignore = "Uses the bundled native catalog"]
fn selected_text_units_and_nested_records_reopen_with_their_exact_sources() -> Result<()> {
    let (dir, mut session) = sandbox()?;
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let saved = session
        .execute(CreateProject, &json!({"name":"读取单位"}), |_| {})?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let txt = dir.path().join("退款.txt");
    let wrapped = dir.path().join("外层.json");
    let contents = "充电很快，值得推荐。\r\n续航太差，不推荐。\r\n\r\n服务态度好。\r\n待机很短。";
    std::fs::write(&txt, contents)?;
    std::fs::write(
        &wrapped,
        r#"{"total":2,"data":{"items":[{"id":"0001","text":"到站后步行五分钟。","year":2025},{"id":"0002","text":"最后一班地铁还没到。","year":2026}]}}"#,
    )?;
    let mut req = json!({
        "project_id":saved.id, "import_template":saved.import_template,
        "file_paths":[txt,wrapped], "interactive":true,
        "readers":[{"path":txt},{"path":wrapped}]
    });
    let preview = session.execute(InspectSources, &req, |_| {})?.value;
    let first = &preview["samples"][0]["examples"][0];
    assert_eq!(first["mapped"]["title"], "退款");
    assert_eq!(first["mapped"]["raw_text"], contents);
    assert_eq!(first["text_sources"], json!(["raw_text"]));
    assert_eq!(
        preview["samples"][1]["record_paths"],
        json!([["data.items", 2]])
    );
    req["readers"][1]["options"] = json!({"json_path":"data.items"});
    req["readers"][0]["options"] = json!({"text_unit":"paragraph","filename_as_title":true});
    let paired = session.execute(InspectSources, &req, |_| {})?.value;
    assert_eq!(paired["samples"][0]["count"], 2);
    assert_eq!(
        paired["samples"][0]["examples"][0]["text_sources"],
        json!(["title", "raw_text"])
    );
    req["readers"][0]["options"] = json!({"text_unit":"line"});
    let preview = session.execute(InspectSources, &req, |_| {})?.value;
    let samples = &preview["samples"];
    assert_eq!(samples[0]["count"], 4);
    assert_eq!(samples[1]["count"], 2);
    req["readers"] = json!([samples[0]["reader"], samples[1]["reader"]]);
    req["previewed"] = true.into();
    let done = session.execute(ImportProjectFiles, &req, |_| {})?;
    assert_eq!(done.value["imported_documents"], 6);
    let ws = session
        .execute(OpenProject, &json!({"project_id":saved.id}), |_| {})?
        .workspace
        .unwrap();
    assert_eq!(ws.corpus.len(), 6);
    for (i, line) in contents.lines().filter(|line| !line.is_empty()).enumerate() {
        assert_eq!(ws.corpus[i]["raw_text"], line);
        assert_eq!(ws.corpus[i]["title"], "退款");
    }
    assert_eq!(ws.corpus[4]["doc_id"], "0001");
    assert_eq!(ws.corpus[5]["year"], 2026);
    let pr = ws.current_project.unwrap();
    assert_eq!(pr.source_files[0]["reader"]["text_unit"], "line");
    assert_eq!(pr.source_files[1]["reader"]["json_path"], "data.items");
    Ok(())
}
#[test]
#[ignore = "Uses the bundled native catalog"]
fn stop_preview_and_large_import_before_publish_then_retry() -> Result<()> {
    use textflow_core::engine::RunControl;
    let (temp, mut session) = sandbox()?;
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let workspace = session
        .execute(CreateProject, &json!({"name":"取消导入"}), |_| {})?
        .workspace
        .unwrap();
    let pr = workspace.current_project.unwrap();
    let base = &workspace.recent_projects[0].path;
    let imported = base.join("corpus/imported");
    let manifest = std::fs::read(base.join("project.json"))?;
    let first = temp.path().join("卷首.txt");
    std::fs::write(&first, "卷首内容")?;
    let path = temp.path().join("研究.csv");
    let mut csv = String::from("id,title,text\n");
    let body = "城际网络".repeat(54);
    for i in 0..2400 {
        csv.push_str(&format!("A{i},标题{i},{body}{i}\n"));
    }
    ensure!(csv.len() > 1024 * 1024);
    std::fs::write(&path, csv)?;
    let mut request = json!({"project_id":pr.id,"import_template":pr.import_template,"file_paths":[first,path],"interactive":true});
    let stop = RunControl::watched();
    let interrupted = session.execute_watched(InspectSources, &request, stop.clone(), |_| {
        stop.request_stop();
    })?;
    assert_eq!(interrupted.value["stopped"], true);
    assert!(interrupted.value.get("samples").is_none());
    let preview = session.execute(InspectSources, &request, |_| {})?.value;
    let selections = &preview["samples"];
    request["previewed"] = true.into();
    request["readers"] = json!([selections[0]["reader"], selections[1]["reader"]]);
    assert_eq!(request["readers"][1]["count"], 2400);
    let stop = RunControl::watched();
    let mut last = 0.;
    let interrupted = session.execute_watched(ImportProjectFiles, &request, stop.clone(), |e| {
        assert!(e.progress >= last && e.progress <= 1.);
        last = e.progress;
        if e.progress > 0.6 && stop.is_running() {
            assert!(stop.request_stop())
        }
    })?;
    assert_eq!(interrupted.value["stopped"], true);
    assert!(
        interrupted.value["message"]
            .as_str()
            .unwrap()
            .contains("导入")
    );
    assert_eq!(std::fs::read(base.join("project.json"))?, manifest);
    assert_eq!(std::fs::read_dir(&imported)?.count(), 0);
    let restored = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    assert!(restored.corpus.is_empty());
    assert!(restored.current_project.unwrap().source_files.is_empty());
    let late = RunControl::watched();
    let mut checked = false;
    let ok = session.execute_watched(ImportProjectFiles, &request, late.clone(), |e| {
        if e.message.contains("正在保存") {
            checked = true;
            assert!(!late.request_stop());
        }
    })?;
    assert!(checked);
    assert_eq!(ok.value["imported_documents"], 2401);
    let docs = ok.workspace.unwrap().corpus;
    assert_eq!(docs.len(), 2401);
    assert_eq!(docs[0]["title"], "卷首");
    assert_eq!(docs.last().unwrap()["doc_id"], "A2399");
    assert_eq!(std::fs::read_dir(&imported)?.count(), 2);
    Ok(())
}

#[test]
fn table_graph_snapshots_branch_export_and_reopen_without_documents() -> Result<()> {
    use std::fs;
    let (_tmp, mut session) = sandbox()?;
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = session
        .execute(
            CreateProject,
            &json!({"name":"表格管线验证","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let p = ws.current_project.as_ref().unwrap();
    let mut g = p.workflow().context("empty graph")?.clone();
    let mut add = |k| g.add(ws.definition(k).unwrap(), Default::default());
    let source = add("table_input");
    let mapping = add("map_terms");
    let cloud = add("word_cloud");
    let ranking = add("ranking_chart");
    let report = add("save_html_report");
    let png = add("save_png");
    let sheet = add("save_csv");
    let mut csv = String::from("词语,权重\n");
    for i in 1..=377 {
        csv.push_str(&format!("term{i},{i}\n"));
    }
    g.node_mut(&source).unwrap().config["table_text"] = csv.into();
    g.node_mut(&mapping).unwrap().config["term_field"] = "词语".into();
    g.node_mut(&mapping).unwrap().config["weight_field"] = "权重".into();
    g.node_mut(&png).unwrap().config["chart_dpi"] = 96.into();
    g.node_mut(&cloud).unwrap().config["view_title"] = "覆盖范围".into();
    for (a, out, b, input) in [
        (&source, "source_rows", &mapping, "table_in"),
        (&mapping, "weighted_terms", &cloud, "terms_in"),
        (&mapping, "weighted_terms", &ranking, "terms_in"),
        (&mapping, "weighted_terms", &sheet, "table_in"),
        (&cloud, "term_cloud", &report, "report_in"),
        (&ranking, "term_ranking", &report, "report_in"),
        (&cloud, "term_cloud", &png, "render_in"),
        (&ranking, "term_ranking", &png, "render_in"),
    ] {
        g.connect(a, out, b, input, &ws.port_compatibility)?;
    }
    let mut typo = g.clone();
    typo.node_mut(&mapping).unwrap().config["weight_field"] = "不存在的列".into();
    let Err(issue) = textflow_core::inspect_workflow(&typo) else {
        panic!("invalid pasted header passed inspection")
    };
    assert!(issue.message.contains("不存在的列"));
    let preview = textflow_core::inspect_workflow(&g).unwrap();
    assert!(preview.table_only);
    assert_eq!(
        preview.bindings.nodes[&mapping].outputs[0].consumers.len(),
        3
    );
    let mut initial = String::new();
    let mut saved = ws.current_project.unwrap();
    for pass in 0..2 {
        session.execute(SaveProject, &saved.workflow_patch(&g), |_| {})?;
        let opened = session
            .execute(OpenProject, &json!({"project_id":saved.id}), |_| {})?
            .workspace
            .unwrap();
        assert_eq!(opened.workflow(), Some(&g));
        let next = session
            .execute(
                RunWorkflow,
                &json!({"project_id":saved.id,"execution_mode":"rust"}),
                |_| {},
            )?
            .workspace
            .unwrap();
        assert!(next.corpus.is_empty());
        let current = next.current_project.as_ref().unwrap();
        let run = current.latest().unwrap();
        assert_eq!(run["execution_plan"]["input_rows"], 377);
        assert_eq!(current.result_counts["weighted_terms"], 377);
        assert_eq!(
            current.result_counts["term_cloud"],
            if pass == 0 { 60 } else { 12 }
        );
        assert_eq!(current.result_counts["term_ranking"], 10);
        assert_eq!(current.results["weighted_terms"][0]["term"], "term377");
        let path = &next
            .recent_projects
            .iter()
            .find(|r| r.id == current.id)
            .unwrap()
            .path;
        let mut total = 0;
        for f in rows(&current.results["report_files"]) {
            let f = path.join(f.as_str().unwrap());
            if f.extension().unwrap() == "html" {
                let html = fs::read_to_string(&f)?;
                assert!(
                    html.contains("覆盖范围")
                        && html.contains("按权重降序")
                        && html.contains("term377")
                );
            }
            if f.extension().unwrap() == "png" {
                assert!(fs::read(&f)?.starts_with(b"\x89PNG"));
            }
            total += 1;
        }
        assert_eq!(total, 4);
        if pass == 0 {
            initial = field(run, "run_id").to_owned();
            let a = rows(&run["artifacts"])
                .iter()
                .find(|a| a["result_key"] == "source_rows")
                .unwrap();
            let cfg = &mut g.node_mut(&source).unwrap().config;
            cfg["artifact_id"] = a["artifact_id"].clone();
            cfg["table_text"] = "".into();
            g.node_mut(&cloud).unwrap().config["view_limit"] = 12.into();
        } else {
            assert_ne!(run["run_id"], initial);
            assert_eq!(current.run_history.len(), 2);
        }
        saved = next.current_project.unwrap();
    }
    g.node_mut(&mapping).unwrap().config["weight_field"] = "不存在的列".into();
    session.execute(SaveProject, &saved.workflow_patch(&g), |_| {})?;
    assert!(
        session
            .execute(
                RunWorkflow,
                &json!({"project_id":saved.id,"execution_mode":"rust"}),
                |_| {}
            )
            .is_err()
    );
    let opened = session
        .execute(OpenProject, &json!({"project_id":saved.id}), |_| {})?
        .workspace
        .unwrap();
    assert_eq!(
        opened.current_project.as_ref().unwrap().run_history.len(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "Runs the bundled NTRS reference project"]
fn live_frequency_maps_tf_and_df_to_separate_figures() -> Result<()> {
    let (_tmp, mut session) = sandbox()?;
    let initial = session
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let sample = initial
        .recent_projects
        .iter()
        .find(|p| p.id == bundled::PAPERS)
        .unwrap();
    let ws = session
        .execute(OpenProject, &json!({"project_id":sample.id}), |_| {})?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let mut g = project.workflow().unwrap().clone();
    let freq = g
        .nodes
        .iter()
        .find(|n| n.node_type == "frequency_statistics")
        .unwrap()
        .clone();
    let mut ids = vec![];
    for (weight, chart) in [("tf", "word_cloud"), ("df", "ranking_chart")] {
        let map = g.add(ws.definition("map_terms").unwrap(), Default::default());
        let fig = g.add(ws.definition(chart).unwrap(), Default::default());
        g.node_mut(&map).unwrap().config["weight_field"] = weight.into();
        g.connect(
            &freq.node_id,
            &freq.outputs[0].port_id,
            &map,
            "table_in",
            &ws.port_compatibility,
        )?;
        g.connect(
            &map,
            "weighted_terms",
            &fig,
            "terms_in",
            &ws.port_compatibility,
        )?;
        ids.push(map);
    }
    session.execute(SaveProject, &project.workflow_patch(&g), |_| {})?;
    let result = session
        .execute(
            RunWorkflow,
            &json!({"project_id":sample.id,"run_mode":"incremental","execution_mode":"rust"}),
            |_| {},
        )?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    let history = result.latest().unwrap();
    for id in ids {
        let run = rows(&history["node_runs"])
            .iter()
            .find(|n| n["node_id"] == id)
            .unwrap();
        assert_eq!(run["timing_scope"], "node");
        assert_eq!(
            run["output_previews"]["weighted_terms"]["row_count"],
            result.result_counts["frequency_table"]
        );
    }
    for (mapped, figure, field) in [
        ("weighted_terms", "term_cloud", "tf"),
        ("weighted_terms__2", "term_ranking", "df"),
    ] {
        let top = &result.results[mapped][0];
        assert!(top["weight"].as_f64().unwrap() > 0.);
        assert_eq!(result.results[figure][0]["term"], top["term"]);
        assert_eq!(result.results[figure][0]["weight"], top["weight"]);
        if let Some(original) = rows(&result.results["frequency_table"])
            .iter()
            .find(|r| r["term"] == top["term"])
        {
            assert_eq!(top["weight"].as_f64(), original[field].as_f64());
        }
    }
    Ok(())
}
