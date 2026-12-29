use super::*;
use crate::{inspect_workflow, workflow::Workflow};
use textflow_compute::RunControl;

// Ports and edge producers from the first v2 editor. No current template,
// Python runtime or packaged teaching data is needed for these tests.
fn early_graph() -> Value {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (kind, parent, input, ty, out) in [
        ("corpus_input", "", "", "", "corpus"),
        (
            "tokenize",
            "corpus_input",
            "corpus_in",
            "Corpus",
            "token_corpus",
        ),
        (
            "filter_terms",
            "tokenize",
            "token_corpus_in",
            "TokenCorpus",
            "filtered_token_corpus",
        ),
        (
            "keyword_extraction",
            "filter_terms",
            "token_corpus_in",
            "FilteredTokenCorpus",
            "keyword_table",
        ),
        (
            "keyword_clustering",
            "keyword_extraction",
            "keyword_table_in",
            "KeywordTable",
            "keyword_cluster_table",
        ),
        (
            "institution_topic_analysis",
            "filter_terms",
            "token_corpus_in",
            "FilteredTokenCorpus",
            "institution_topic_table",
        ),
    ] {
        let mut inputs = vec![];
        if !parent.is_empty() {
            let producer = nodes
                .iter()
                .find(|n: &&Value| n["node_id"] == parent)
                .unwrap();
            edges.push(json!({"edge_id":kind,"from_node":parent,"from_port":producer["outputs"][0]["port_id"],"to_node":kind,"to_port":input}));
            inputs.push(json!({"port_id":input,"label":input,"port_type":ty}));
        }
        nodes.push(json!({"node_type":kind,"node_id":kind,"label":kind,"inputs":inputs,
            "outputs":[{"port_id":out,"label":out,"port_type":out}],"config":{},"ui_state":{},"position":{"x":0,"y":0}}));
    }
    json!({"workflow_id":"old","name":"旧图","nodes":nodes,"edges":edges,"meta":{"template_id":"standard_analysis"}})
}

#[test]
fn preserves_early_graph_and_validates_exact_port_and_producer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let graph = early_graph();
    let mut original = json!({"workflow_definitions":[graph],"active_workflow_id":"old"});
    let mut manifest = json!({});
    let mut warnings = vec![];
    workflow::convert(
        dir.path(),
        &mut original,
        &mut manifest,
        Value::Null,
        &mut warnings,
    )?;
    let migrated = &manifest["workflow_definitions"][0];
    assert_eq!(migrated["edges"], graph["edges"]);
    assert_eq!(migrated["nodes"][4]["inputs"], graph["nodes"][4]["inputs"]);
    assert_eq!(migrated["nodes"][5]["inputs"], graph["nodes"][5]["inputs"]);
    assert!(warnings.iter().any(|w| w.contains("token_corpus_in")));
    assert!(warnings.iter().any(|w| w.contains("keyword_table_in")));
    assert!(!warnings.iter().any(|w| w.contains("运行前需调整")));
    assert_eq!(migrated["nodes"][3]["config"]["keyword_method"], "auto");
    assert_eq!(migrated["meta"]["template_id"], "standard_analysis");
    assert_eq!(migrated["meta"]["execution_profile"], "rust-v1");
    let mut g: Workflow = serde_json::from_value(migrated.clone())?;
    inspect_workflow(&g).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    // Neither early branch requires the other. Dropping the keyword
    // extraction and clustering path must leave runnable token topics.
    let mut standalone = g.clone();
    standalone.remove("keyword_clustering");
    standalone.remove("keyword_extraction");
    inspect_workflow(&standalone).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let mut keywords = g.clone();
    keywords.remove("institution_topic_analysis");
    inspect_workflow(&keywords).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    // A valid producer ID with an unrelated output is not a token stream.
    let mut audit = standalone.nodes[2].outputs[0].clone();
    audit.port_id = "audit_table".into();
    standalone.nodes[2].outputs.push(audit);
    standalone.edges.last_mut().unwrap().from_port = "audit_table".into();
    let issue = inspect_workflow(&standalone).unwrap_err();
    assert_eq!(issue.node_id.as_deref(), Some("institution_topic_analysis"));
    assert!(issue.message.contains("词项"));
    g.nodes[4].inputs[0].port_type = "Unknown".into();
    assert!(inspect_workflow(&g).is_err());
    g.nodes[4].inputs[0].port_type = "KeywordTable".into();
    g.edges[3].from_node = "filter_terms".into();
    g.edges[3].from_port = "filtered_token_corpus".into();
    assert!(inspect_workflow(&g).is_err());
    Ok(())
}

#[test]
fn missing_templates_explain_installation_without_publishing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let blank = tmp.path().join("missing");
    assert!(
        blank_project(&blank)
            .unwrap_err()
            .to_string()
            .contains("安装资源")
    );
    let mut old = json!({});
    let result = database::convert(
        tmp.path(),
        &blank,
        &mut old,
        &mut json!({}),
        &mut vec![],
        &RunControl::default(),
    );
    assert!(result.is_err_and(|e| e.to_string().contains("安装资源")));
    assert_eq!(fs::read_dir(tmp.path())?.count(), 0);
    Ok(())
}

#[test]
fn rejects_live_database_and_nested_destination_without_copying() -> Result<()> {
    let root = tempfile::tempdir()?;
    let stage = tempfile::tempdir()?;
    fs::write(root.path().join("project.json"), "{}")?;
    let watch = RunControl::default();
    let mut sink = |_| {};
    let mut task = Task::start(&watch, &mut sink);
    let inner = tempfile::tempdir_in(root.path())?;
    assert!(copy_source(root.path(), inner.path(), &mut task).is_err());
    fs::write(root.path().join("project.db-wal"), "pending")?;
    assert!(copy_source(root.path(), stage.path(), &mut task).is_err());
    assert_eq!(fs::read_dir(stage.path())?.count(), 0);
    assert_eq!(
        fs::read_to_string(root.path().join("project.db-wal"))?,
        "pending"
    );
    Ok(())
}

#[test]
fn custom_nodes_remain_inspectable_with_warnings_and_no_execution() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut graph = early_graph();
    graph["nodes"][3]["node_type"] = "old_python_plugin".into();
    graph["nodes"][3]["config"] = json!({"extension":"original","user_setting":3});
    let mut input = json!({"workflow_definitions":[graph],"active_workflow_id":"missing"});
    let mut manifest = json!({});
    let mut warnings = vec![];
    workflow::convert(
        dir.path(),
        &mut input,
        &mut manifest,
        Value::Null,
        &mut warnings,
    )?;
    assert_eq!(
        manifest["workflow_definitions"][0]["nodes"][3],
        graph["nodes"][3]
    );
    assert_eq!(manifest["active_workflow_id"], "old");
    assert!(warnings.iter().any(|w| w.contains("运行前需调整")));
    Ok(())
}
