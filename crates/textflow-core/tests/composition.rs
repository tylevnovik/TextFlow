//! Exercise the same project commands as the native graph, including reopen.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{Workspace, field, rows},
    workflow::Workflow,
};

#[path = "composition/archives.rs"]
mod archives;
#[path = "composition/bulk.rs"]
mod bulk;
#[path = "composition/dictionaries.rs"]
mod dictionaries;
#[path = "composition/field_cases.rs"]
mod field_cases;
#[path = "composition/library.rs"]
mod library;
#[path = "composition/merges.rs"]
mod merges;
#[path = "composition/network.rs"]
mod network;
#[path = "composition/panels.rs"]
mod panels;
#[path = "composition/plugin.rs"]
mod plugin;
#[path = "composition/presentation.rs"]
mod presentation;
#[path = "composition/profile.rs"]
mod profile;
#[path = "composition/publication.rs"]
mod publication;
#[path = "composition/resume.rs"]
mod resume;
#[path = "composition/standardize.rs"]
mod standardize;
#[path = "composition/summaries.rs"]
mod summaries;
#[path = "composition/timeline.rs"]
mod timeline;
#[path = "composition/versions.rs"]
mod versions;

struct Case {
    session: Session,
    ws: Box<Workspace>,
    g: Workflow,
    pid: String,
    // Keep the directory alive until all open project handles are released.
    _temp: tempfile::TempDir,
}
impl Case {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let mut session = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
        session.execute(LoadWorkspace, &json!({}), |_| {})?;
        let ws = session
            .execute(
                CreateProject,
                &json!({"name":"表格运行验证","empty":true}),
                |_| {},
            )?
            .workspace
            .unwrap();
        let pid = ws.current_project.as_ref().unwrap().id.clone();
        let g = ws.workflow().unwrap().clone();
        Ok(Self {
            _temp: temp,
            session,
            ws,
            g,
            pid,
        })
    }
    fn node(&mut self, kind: &str, config: Value) -> String {
        let id = self
            .g
            .add(self.ws.definition(kind).unwrap(), Default::default());
        let n = self.g.node_mut(&id).unwrap();
        for (k, v) in config.as_object().unwrap() {
            n.config[k] = v.clone();
        }
        id
    }
    fn edge(&mut self, a: &str, port: &str, b: &str, input: &str) -> Result<()> {
        self.g
            .connect(a, port, b, input, &self.ws.port_compatibility)?;
        Ok(())
    }
    fn wire(&mut self, a: &str, b: &str) -> Result<()> {
        let port = self.g.node(a).unwrap().outputs[0].port_id.clone();
        self.edge(a, &port, b, "table_in")
    }
    fn save(&mut self) -> Result<()> {
        let patch = self
            .ws
            .current_project
            .as_ref()
            .unwrap()
            .workflow_patch(&self.g);
        self.ws = self
            .session
            .execute(SaveProject, &patch, |_| {})?
            .workspace
            .unwrap();
        Ok(())
    }
    fn run(&mut self) -> Result<()> {
        self.save()?;
        self.ws = self
            .session
            .execute(
                RunWorkflow,
                &json!({"project_id":self.pid,"execution_mode":"rust","run_mode":"incremental"}),
                |_| {},
            )?
            .workspace
            .unwrap();
        Ok(())
    }
    fn open(&mut self) -> Result<()> {
        self.ws = self
            .session
            .execute(OpenProject, &json!({"project_id":self.pid}), |_| {})?
            .workspace
            .unwrap();
        Ok(())
    }
    fn last(&self) -> &Value {
        self.ws.current_project.as_ref().unwrap().latest().unwrap()
    }
    fn replay_request(&self, rid: &str) -> Result<textflow_compute::Tables> {
        let path = self
            .ws
            .active_summary()
            .unwrap()
            .path
            .join("runs")
            .join(rid)
            .join("request.json.gz");
        let query = textflow_compute::exchange::load(&path)?;
        Ok(textflow_compute::analyze(query)?.tables)
    }
    fn stored(&self, key: &str) -> Result<Vec<Value>> {
        let db = rusqlite::Connection::open_with_flags(
            self.ws.active_summary().unwrap().path.join("project.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let raw: Vec<u8> = db
            .query_row(
                "SELECT payload_json_gz FROM result_tables WHERE result_key=?",
                [key],
                |row| row.get(0),
            )
            .with_context(|| format!("table {key}"))?;
        Ok(serde_json::from_reader(flate2::read::GzDecoder::new(
            &raw[..],
        ))?)
    }
    fn record(&self, id: &str) -> &Value {
        rows(&self.last()["node_runs"])
            .iter()
            .find(|v| v["node_id"] == id)
            .unwrap()
    }
}

#[test]
fn joined_tables_are_not_overwritten_and_reopen_with_immediate_provenance() -> Result<()> {
    let mut c = Case::new()?;
    let a = c.node(
        "table_input",
        json!({"table_text":"id,name\n001,Alpha\n002,Beta"}),
    );
    let b = c.node(
        "table_input",
        json!({"table_text":"id,score\n001,5\n001,10\n002,1"}),
    );
    let d = c.node(
        "table_input",
        json!({"table_text":"id,year\n001,2020\n002,2021\n002,2022"}),
    );
    let x = c.node("join_results", json!({"join_keys_text":"id"}));
    let y = c.node("join_results", json!({"join_keys_text":"id"}));
    let gr = c.node(
        "aggregate_rows",
        json!({"group_by":"name","value_field":"score","aggregation":"sum","new_field":"s"}),
    );
    let csv = c.node("save_csv", json!({}));
    for (left, port, right, join) in [(&a, "source_rows", &b, &x), (&x, "joined_table", &d, &y)] {
        // Reverse connection order on purpose. Slots are defined by port id.
        c.edge(right, "source_rows", join, "right_table_in")?;
        c.edge(left, port, join, "left_table_in")?;
    }
    c.wire(&y, &gr)?;
    for from in [&x, &y, &gr] {
        c.wire(from, &csv)?;
    }
    assert_eq!(
        textflow_core::views::input_columns(&c.g, &gr, 0, |_| vec![]),
        ["id", "name", "score", "year"]
    );
    let inspected = c.ws.inspect_workflow(&c.g).unwrap();
    assert_eq!(
        inspected.bindings.nodes[&x].settings["连接规模"],
        "3 行 × 3 列"
    );
    assert!(inspected.bindings.nodes[&y].settings["连接规模"].contains("读取实际输入"));
    let mut bad = c.g.clone();
    bad.node_mut(&gr).unwrap().config["value_field"] = json!("absent_column");
    let check = c.ws.inspect_workflow(&bad).unwrap();
    assert!(
        check.bindings.nodes[&gr]
            .notices
            .iter()
            .any(|s| s.contains("absent_column"))
    );
    let group =
        c.g.group("匹配和计数", &[x.clone(), y.clone(), gr.clone()])?;
    c.run()?;
    c.open()?;
    assert_eq!(c.ws.workflow().unwrap().components(), vec![group.clone()]);
    assert_eq!(c.last()["status"], "completed");
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.result_counts["joined_table"], 3);
    assert_eq!(p.result_counts["joined_table__2"], 4);
    assert_eq!(
        p.results["grouped_rows"][0],
        json!({"name":"Alpha","s":15.})
    );
    assert_eq!(p.results["grouped_rows"][1], json!({"name":"Beta","s":2.}));
    assert_eq!(rows(&p.results["report_files"]).len(), 3);
    let trace = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"grouped_rows","index":0});
    let proof = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
    assert_eq!(proof["row_count"], 4);
    assert_eq!(proof["documents"], 0);
    assert_eq!(rows(&proof["steps"]).len(), 6);
    let op = &c.last()["execution_plan"]["operations"][format!("@{y}")];
    assert_eq!(op["details"]["estimated_rows"], 4);
    assert_eq!(
        op["details"]["input_tables"],
        json!(["joined_table", "source_rows__3"])
    );
    for (key, id) in [
        ("joined_table", &x),
        ("joined_table__2", &y),
        ("grouped_rows", &gr),
    ] {
        let a = rows(&c.last()["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .context("missing output")?;
        assert_eq!(a["node_id"], *id);
        assert_eq!(a["has_origins"], true);
    }
    let grouped = p.results["grouped_rows"].clone();
    c.g.ungroup(&group.id)?;
    c.run()?;
    c.open()?;
    assert!(c.ws.workflow().unwrap().components().is_empty());
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["grouped_rows"],
        grouped
    );
    Ok(())
}

#[test]
fn partial_runs_keep_sibling_csv_and_gate_the_report_by_exact_run_id() -> Result<()> {
    let mut c = Case::new()?;
    let a = c.node("table_input", json!({"table_text":"term,n\nink,3\nblue,5"}));
    let b = c.node("map_terms", json!({"term_field":"term","weight_field":"n"}));
    let good = c.node(
        "filter_rows",
        json!({"field":"n","operator":"gte","values_text":"4"}),
    );
    let cloud = c.node("word_cloud", json!({}));
    let csv = c.node("save_csv", json!({}));
    let html = c.node("save_html_report", json!({}));
    c.wire(&a, &b)?;
    c.wire(&a, &good)?;
    c.wire(&good, &csv)?;
    c.edge(&b, "weighted_terms", &cloud, "terms_in")?;
    c.edge(&good, "filtered_rows", &html, "report_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "completed");
    let first = c.last()["run_id"].clone();
    let old = c.last()["artifacts"].clone();
    c.g.node_mut(&b).unwrap().config["weight_field"] = "missing_column".into();
    let check = textflow_core::inspect_workflow(&c.g).unwrap();
    assert!(
        check.bindings.nodes[&b]
            .notices
            .iter()
            .any(|t| t.contains("missing_column"))
    );
    c.run()?;
    c.open()?;
    let run = c.last();
    assert_eq!(run["status"], "partial");
    assert_eq!(run["report_pending"], true);
    assert_eq!(c.record(&b)["status"], "failed");
    assert_eq!(c.record(&cloud)["status"], "blocked");
    assert_eq!(c.record(&good)["status"], "completed");
    assert_eq!(c.record(&html)["status"], "awaiting_confirmation");
    assert_eq!(c.record(&csv)["status"], "completed");
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.run_history[0]["artifacts"], old);
    assert_eq!(p.results["filtered_rows"][0]["term"], "blue");
    assert!(!p.result_counts.contains_key("term_cloud"));
    let files = rows(&p.results["report_files"]);
    assert_eq!(files.len(), 1);
    assert!(files[0].as_str().unwrap().ends_with(".csv"));
    let id = run["run_id"].clone();
    let mut params = json!({"project_id":c.pid,"scope":"rebuild","formats":["html"],"run_id":id});
    for wrong in [Value::Null, first] {
        params["confirm_partial_run"] = wrong;
        assert!(c.session.execute(ExportProject, &params, |_| {}).is_err());
    }
    params["confirm_partial_run"] = id;
    let output = c.session.execute(ExportProject, &params, |_| {})?.value;
    let html = std::fs::read_to_string(field(&output["files"][0], "path"))?;
    assert!(html.contains("部分完成") && html.contains("missing_column") && html.contains("blue"));
    Ok(())
}

impl Case {
    fn source_preview(&mut self, node: &str, path: &std::path::Path) -> Result<Value> {
        Ok(self
            .session
            .execute(
                InspectTableSource,
                &json!({"project_id":self.pid,"node_id":node,"path":path}),
                |_| {},
            )?
            .value)
    }
    fn store_source(&mut self, p: &Value, mode: &str) -> Result<String> {
        let input = json!({"project_id":self.pid,"node_id":p["node_id"],"path":p["path"],"binding":p["binding"],
            "sha256":p["info"]["sha256"],"options":p["info"]["options"],"storage":mode});
        let r = self.session.execute(StoreTableSource, &input, |_| {})?;
        self.ws = r.workspace.unwrap();
        let id = field(&r.value["source"], "id").to_string();
        self.g.node_mut(field(p, "node_id")).unwrap().config["artifact_id"] = id.clone().into();
        Ok(id)
    }
}

#[test]
fn snapshots_survive_edits_and_checked_references_reject_same_size_changes() -> Result<()> {
    use std::fs;
    for mode in ["snapshot", "reference"] {
        let mut c = Case::new()?;
        let path = c._temp.path().join("columns.csv");
        let a = c.node("table_input", json!({}));
        let convert = c.node("convert_column", json!({"field":"n","data_type":"integer"}));
        let sort = c.node(
            "sort_rows",
            json!({"field":"n","direction":"desc","order_type":"numeric","limit":1}),
        );
        c.wire(&a, &convert)?;
        c.wire(&convert, &sort)?;
        let initial = "word,n\nink,1\nblue,4\n";
        let changed = "word,n\nink,9\nblue,4\n";
        fs::write(&path, initial)?;
        let p = c.source_preview(&a, &path)?;
        assert_eq!(p["info"]["row_count"], 2);
        assert_eq!(p["info"]["columns"], json!(["word", "n"]));
        assert!(p["info"]["snapshot_bytes"].as_u64().unwrap() > 0);
        fs::write(&path, changed)?;
        assert!(c.store_source(&p, mode).is_err());
        fs::write(&path, initial)?;
        let id = c.store_source(&p, mode)?;
        assert!(!serde_json::to_string(&c.g)?.contains("columns.csv"));
        let saved = mode == "snapshot";
        let binding = c.ws.inspect_workflow(&c.g).unwrap().bindings;
        let settings = &binding.nodes[&a].settings;
        assert!(settings["表格来源"].starts_with(if saved {
            "项目快照"
        } else {
            "路径引用"
        }));
        assert_eq!(settings["来源 SHA-256"], p["info"]["sha256"]);
        assert_eq!(settings["接入时行数"], "2");
        assert_eq!(settings.contains_key("压缩快照"), saved);
        assert!(!serde_json::to_string(&binding)?.contains("columns.csv"));
        c.run()?;
        c.open()?;
        let project = c.ws.current_project.as_ref().unwrap();
        assert_eq!(c.record(&a)["binding"]["settings"], json!(settings));
        assert_eq!(project.table_sources.len(), 1);
        assert_eq!(project.table_sources[0]["id"], id);
        assert_eq!(project.results["sorted_rows"][0]["word"], "blue");
        assert_eq!(
            project.result_counts.contains_key("source_rows"),
            mode == "snapshot"
        );
        let prev = c.last()["run_id"].clone();
        let root = &c
            .ws
            .recent_projects
            .iter()
            .find(|r| r.id == c.pid)
            .unwrap()
            .path;
        let m = fs::read_to_string(root.join("project.json"))?;
        assert!(
            !m.contains(
                &c._temp
                    .path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            )
        );
        let trace = json!({"project_id":c.pid,"run_id":prev,"result_key":"sorted_rows","index":0});
        let proof = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
        assert_eq!(proof["rows"][0]["source_row"], 2);
        fs::write(&path, changed)?;
        let after = c.session.execute(TraceEvidence, &trace, |_| {});
        assert_eq!(after.is_ok(), mode == "snapshot");
        if mode == "snapshot" {
            c.run()?;
            assert_eq!(
                c.ws.current_project.as_ref().unwrap().results["sorted_rows"][0]["word"],
                "blue"
            );
            assert_ne!(c.last()["run_id"], prev);
        } else {
            let e = c.run().unwrap_err();
            assert!(format!("{e:#}").contains("校验失败"), "{e:#}");
            c.open()?;
            assert_eq!(c.last()["run_id"], prev);
            assert_eq!(
                c.ws.current_project.as_ref().unwrap().results["sorted_rows"][0]["word"],
                "blue"
            );
        }
    }
    Ok(())
}

#[test]
fn external_network_id_survives_archive_and_rejects_cross_typed_rewiring() -> Result<()> {
    let mut c = Case::new()?;
    let source = c.node(
        "table_input",
        json!({"table_text":"source,target,wt\n001,002,2\n002,001,3\n003,001,4\n002,002,1"}),
    );
    let graph = c.node(
        "edge_graph",
        json!({"direction":"undirected","weight_field":"wt","loop_mode":"drop"}),
    );
    let tree = c.node("graph_backbone", json!({}));
    let members = c.node(
        "graph_partition",
        json!({"community_method":"greedy_modularity"}),
    );
    c.wire(&source, &graph)?;
    assert!(c.wire(&source, &tree).is_err());
    c.wire(&graph, &tree)?;
    c.wire(&graph, &members)?;
    let check = c.ws.inspect_workflow(&c.g).unwrap();
    assert_eq!(
        check.bindings.nodes[&tree].inputs[0].source,
        Some(graph.clone())
    );
    c.run()?;
    c.open()?;
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.result_counts["relation_edges"], 2);
    assert_eq!(p.result_counts["relation_groups"], 3);
    assert_eq!(p.results["relation_edges"][0]["source"], "001");
    assert_eq!(p.results["relation_edges"][0]["weight"], 5.);
    assert_eq!(p.results["relation_backbone"][0]["edge_weight"], 5);
    let details = &c.last()["execution_plan"]["operations"][format!("@{graph}")]["details"];
    assert_eq!(details["exclusions"]["self_loop"], 1);
    assert_eq!(details["duplicates"], 1);
    c.g.node_mut(&graph).unwrap().config["direction"] = json!("directed");
    let issue = c.ws.inspect_workflow(&c.g).unwrap_err();
    assert_eq!(issue.node_id, Some(members));
    assert!(issue.message.contains("无向网络"));
    Ok(())
}

#[test]
fn signed_feature_table_runs_without_text_and_persists_objects() -> Result<()> {
    let mut c = Case::new()?;
    let input = c.node(
        "table_input",
        json!({"table_text":"key,x,y\na,-1,0\nb,-3,1\nc,3,1\nd,1,0\ne,0,0"}),
    );
    let m = c.node(
        "vector_matrix",
        json!({"id_field":"key","unit":"record","vector_format":"wide","features":"x,y"}),
    );
    c.wire(&input, &m)?;
    let members = c.node("matrix_clusters", json!({"groups":2}));
    let points = c.node("matrix_projection", json!({}));
    c.wire(&m, &members)?;
    c.wire(&m, &points)?;
    let q = c.node("matrix_evaluation", json!({}));
    c.edge(&m, "vector_space", &q, "left_table_in")?;
    c.edge(&members, "matrix_members", &q, "right_table_in")?;
    c.run()?;
    c.open()?;
    assert_eq!(
        c.last()["status"],
        "completed",
        "{:?}",
        c.last()["node_runs"]
    );
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.result_counts["vector_space"], 5);
    assert_eq!(p.result_counts["matrix_members"], 5);
    assert_eq!(p.result_counts["matrix_coordinates"], 5);
    assert_eq!(p.results["matrix_members"][4]["exclusion"], "零向量");
    assert_eq!(p.results["matrix_metrics"][0]["cluster_size"], 4);
    assert_eq!(
        p.results["matrix_metrics"][0]["space_id"],
        p.results["vector_space"][0]["space_id"]
    );
    assert_eq!(
        c.last()["execution_plan"]["operations"][format!("@{q}")]["details"]["eligible"],
        4
    );
    let first = c.last()["run_id"].clone();
    let points0 = p.results["matrix_coordinates"].clone();
    c.session = Session::new(Config::for_workspace(c._temp.path().join("workspace"))?);
    c.session.execute(LoadWorkspace, &json!({}), |_| {})?;
    c.open()?;
    c.g.node_mut(&members).unwrap().config["groups"] = 3.into();
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    for id in [&input, &members, &q] {
        assert_eq!(c.record(id)["cache_hit"], false);
    }
    for id in [&m, &points] {
        assert_eq!(c.record(id)["reuse_source"], first, "{:?}", c.record(id));
    }
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["matrix_coordinates"],
        points0
    );
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["matrix_metrics"][0]["cluster_count"],
        3
    );
    // An interrupted or corrupt local checkpoint is a miss. Its sibling
    // can still be reused once the matrix has been rebuilt and checked.
    let cache =
        c.ws.recent_projects
            .iter()
            .find(|r| r.id == c.pid)
            .unwrap()
            .path
            .join("cache/frames-v1.sqlite");
    assert!(cache.is_file(), "{cache:?}");
    let key = field(
        &c.last()["execution_plan"]["operations"][format!("@{m}")]["details"],
        "checkpoint_key",
    );
    let db = rusqlite::Connection::open(&cache)?;
    assert_eq!(
        db.execute(
            "UPDATE frames SET payload=zeroblob(length(payload)) WHERE identity=?",
            [key]
        )?,
        1
    );
    drop(db);
    c.run()?;
    assert_eq!(c.record(&m)["cache_hit"], false);
    assert_eq!(c.record(&points)["reuse_source"], first);
    c.g.node_mut(&input).unwrap().config["table_text"] =
        json!("key,x,y\na,-1,0\nb,-3,1\nc,3,1\nd,1,1\ne,0,0");
    c.run()?;
    assert_eq!(c.last()["execution_plan"]["cache_hits"], 0);
    Ok(())
}

#[test]
fn ntrs_recipe_analyzes_the_same_documents_with_and_without_grouping() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let base = Workflow::default();
    let preset = textflow_core::workflow::RECIPES
        .iter()
        .find(|r| r.key == "groups")
        .unwrap();
    let (g, component) = base.insert_recipe(&c.ws, preset, Default::default())?;
    c.g = g;
    assert_eq!(component.nodes.len(), 8);
    c.run()?;
    c.open()?;
    assert_eq!(
        c.last()["status"],
        "completed",
        "{:?}",
        c.last()["node_runs"]
    );
    let p = c.ws.current_project.as_ref().unwrap();
    let count = p.result_counts["term_space"];
    assert_eq!(count, 240, "{:?}", p.result_counts);
    assert_eq!(p.result_counts["matrix_members"], count);
    assert_eq!(p.result_counts["matrix_coordinates"], count);
    let metrics = p.results["matrix_metrics"].clone();
    assert_eq!(metrics[0]["cluster_size"], count);
    assert_eq!(metrics[0]["cluster_count"], 4);
    assert_eq!(
        metrics[0]["space_id"],
        p.results["term_space"][0]["space_id"]
    );
    c.g.ungroup(&component.id)?;
    c.run()?;
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["matrix_metrics"],
        metrics
    );
    Ok(())
}

#[test]
fn evidence_from_chart_can_be_pinned_and_reused_but_never_guesses_document_identity() -> Result<()>
{
    let mut c = Case::new()?;
    let input = c.node(
        "table_input",
        json!({"table_text":"term,n,doc_id\nalpha,5,A\nbeta,1,B\nalpha,3,C"}),
    );
    let map = c.node(
        "map_terms",
        json!({"term_field":"term","weight_field":"n","combine":"sum"}),
    );
    let cloud = c.node("word_cloud", json!({}));
    c.wire(&input, &map)?;
    c.edge(&map, "weighted_terms", &cloud, "terms_in")?;
    c.run()?;
    let mut p =
        json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"term_cloud","index":0});
    let v = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(v["row_count"], 2);
    assert_eq!(v["documents"], 0);
    assert_eq!(v["rows"][0]["source_row"], 1);
    assert_eq!(v["rows"][1]["source_row"], 3);
    assert_eq!(rows(&v["steps"]).len(), 3);
    assert!(c.session.execute(PinEvidence, &p, |_| {}).is_err());
    p["sha256"] = v["sha256"].clone();
    let info = c.session.execute(PinEvidence, &p, |_| {})?.value["source"].clone();
    assert_eq!(info["snapshot_bytes"], v["snapshot_bytes"]);
    assert_eq!(
        c.session.execute(PinEvidence, &p, |_| {})?.value["existing"],
        true
    );
    p["mode"] = "upstream".into();
    assert!(c.session.execute(PinEvidence, &p, |_| {}).is_err());
    let selection = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(selection["rows"][0]["weight"], 8.);
    c.open()?;
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().table_sources.len(),
        1
    );
    c.g = Workflow::default();
    let id = c.node("table_input", json!({"artifact_id":info["id"]}));
    let sink = c.node("save_csv", json!({}));
    c.wire(&id, &sink)?;
    c.run()?;
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["source_rows"],
        v["rows"]
    );
    p["artifact_id"] = "other".into();
    assert!(c.session.execute(TraceEvidence, &p, |_| {}).is_err());
    Ok(())
}
#[test]
fn ntrs_contributions_use_archived_originals_across_edits_and_history_roots() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.run()?;
    let rid = c.last()["run_id"].clone();
    let p = |key: &str| json!({"project_id":"project-open-papers-01","run_id":rid,"result_key":key,"index":0});
    let counts = c
        .session
        .execute(TraceEvidence, &p("frequency_table"), |_| {})?
        .value;
    assert_eq!(counts["documents"], 110);
    assert_eq!(counts["occurrences"], 112);
    let track = c
        .session
        .execute(TraceEvidence, &p("term_year_table"), |_| {})?
        .value;
    assert_eq!(track["occurrences"], 13);
    assert!(rows(&track["rows"]).iter().all(|r| r["year"] == 1991));
    let pair = c
        .session
        .execute(TraceEvidence, &p("cooccurrence_table"), |_| {})?
        .value;
    let pr = c.ws.current_project.as_ref().unwrap();
    assert_eq!(
        pair["occurrences"],
        pr.results["cooccurrence_table"][0]["cooccurrence_count"]
    );
    let first = &counts["rows"][0];
    let artifact = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "frequency_table")
        .unwrap()["artifact_id"]
        .clone();
    c.session.execute(UpdateCorpusDocument,&json!({"project_id":c.pid,"document":{"doc_id":first["doc_id"],"title":"changed","raw_text":"changed text"}}),|_|{})?;
    c.g = Workflow::default();
    let input = c.node("table_input", json!({"artifact_id":artifact}));
    let map = c.node(
        "map_terms",
        json!({"term_field":"term","weight_field":"tf"}),
    );
    let chart = c.node("ranking_chart", json!({}));
    c.wire(&input, &map)?;
    c.edge(&map, "weighted_terms", &chart, "terms_in")?;
    c.run()?;
    let replay=c.session.execute(TraceEvidence,&json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"term_ranking","index":0}),|_|{})?.value;
    assert_eq!(replay["occurrences"], 112);
    assert_eq!(replay["rows"], counts["rows"]);
    assert_eq!(replay["steps"][3]["run_id"], rid);
    Ok(())
}
#[test]
fn ntrs_excluded_patent_has_archived_text_and_no_retained_terms() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-patents-02".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.run()?;
    for key in ["clustering_result", "document_topic_table"] {
        let p = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":key,"mode":"losses"});
        let lost = c.session.execute(TraceEvidence, &p, |_| {})?.value;
        assert_eq!(lost["row_count"], 1);
        assert_eq!(lost["steps"][0]["total"], 180);
        let r = &lost["rows"][0];
        assert_eq!(r["kept_tokens"], 0);
        assert_eq!(r["doc_id"], "NTRS-19780005931");
        assert!(!field(r, "raw_text").is_empty());
        assert!(field(r, "exclusion").contains("保留词为空"));
    }
    let p = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"mode":"downstream","doc_id":"NTRS-19780005931"});
    let doc = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(doc["in_scope"], true);
    for key in ["clustering_result", "document_topic_table"] {
        let step = rows(&doc["steps"])
            .iter()
            .find(|s| s["key"] == key)
            .unwrap();
        assert_eq!(step["selected"], 0);
        assert!(field(step, "reason").contains("保留词为空"), "{step}");
    }
    Ok(())
}

#[test]
fn every_mapped_chart_shares_its_marks_across_table_history_png_and_html() -> Result<()> {
    let mut c = Case::new()?;
    let inputs=c.node("table_input",json!({"table_text":"term,year,tf_in_year,x,y,group,source,target,count\nA,2020,0,-1,2,g1,a,b,4\nA,2022,3,0,3,g2,a,c,2\nB,2020,6,1,4,g1,b,d,3\nB,2021,5,1,5,g2,c,d,1"}));
    let network = c.node(
        "edge_graph",
        json!({"direction":"directed","weight_field":"count"}),
    );
    c.wire(&inputs, &network)?;
    let report = c.node("save_html_report", json!({}));
    let png = c.node("save_png", json!({"chart_dpi":96}));
    let svg = c.node("save_svg", json!({"file_prefix":"矢量图"}));
    let cases = [
        (
            "trend_chart",
            json!({"series_field":"term","gap_policy":"zero","figure_width_mm":170,"font_family":"serif","show_legend":false,"show_brand":false,"line_style":"alternate"}),
        ),
        (
            "scatter_chart",
            json!({"label_field":"term","series_field":"group","plot_labels":true}),
        ),
        ("heatmap_chart", json!({})),
        (
            "value_chart",
            json!({"measure_field":"tf_in_year","series_field":"group","plot_mode":"stacked"}),
        ),
        ("distribution_chart", json!({"measure_field":"y","bins":3})),
        (
            "distribution_chart",
            json!({"measure_field":"y","plot_mode":"box","series_field":"term"}),
        ),
        ("flow_chart", json!({"flow_unit":"quantity"})),
        ("network_chart", json!({"centre":"a","depth":1})),
    ];
    let mut ids = vec![];
    for (kind, cfg) in cases {
        let chart = c.node(kind, cfg);
        let out = c.g.node(&chart).unwrap().outputs[0].port_id.clone();
        c.wire(
            if kind == "network_chart" {
                &network
            } else {
                &inputs
            },
            &chart,
        )?;
        c.edge(&chart, &out, &png, "render_in")?;
        c.edge(&chart, &out, &svg, "render_in")?;
        c.edge(&chart, &out, &report, "report_in")?;
        ids.push(chart);
    }
    c.run()?;
    c.open()?;
    for id in &ids {
        assert_eq!(c.record(id)["status"], "completed", "{}", c.record(id));
    }
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    assert_eq!(p.result_counts["network_plot"], 2);
    assert_eq!(p.result_counts["distribution_plot__2"], 2);
    assert_eq!(p.result_counts["trend_plot"], 6);
    assert_eq!(p.results["trend_plot"][1]["missing"], true);
    assert_eq!(p.results["trend_plot"][1]["observations"], 0);
    assert_eq!(p.results["heatmap_plot"][0]["y"], 0.);
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|pr| pr.id == c.pid)
        .unwrap()
        .path;
    let mut figures = 0;
    let mut embeds = 0;
    let mut vectors = vec![];
    for file in rows(&p.results["report_files"]) {
        let path = dir.join(file.as_str().unwrap());
        if path.extension().unwrap() == "png" {
            let data = std::fs::read(path)?;
            assert!(data.starts_with(b"\x89PNG\r\n\x1a\n"));
            if file.as_str().unwrap().contains("trend_plot") {
                assert_eq!(data[16..20], 643u32.to_be_bytes());
            }
            figures += 1;
        } else if path.extension().unwrap() == "svg" {
            assert!(
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("矢量图-")
            );
            let vector = std::fs::read_to_string(path)?;
            assert!(vector.contains("<svg") && vector.contains("</svg>"));
            vectors.push(vector);
        } else if path.extension().unwrap() == "html" {
            let html = std::fs::read_to_string(path)?;
            embeds += html.matches("<svg ").count();
            assert!(!html.contains("<th>view_spec</th>") && html.contains("<th>中位数</th>"));
            assert!(
                html.contains("显式补零") && html.contains("转移总量") && html.contains("四分位距")
            );
        }
    }
    assert_eq!(figures, 8);
    assert_eq!(embeds, 8);
    assert_eq!(vectors.len(), 8);
    let trend = vectors.iter().find(|v| v.contains("170mm")).unwrap();
    assert!(
        trend.contains("SimSun")
            && trend.contains("stroke-dasharray=\"12 7\"")
            && !trend.contains("TextFlow Studio")
    );
    let rerender=c.session.execute(ExportProject,&json!({"project_id":c.pid,"run_id":c.last()["run_id"],"scope":"rebuild","formats":["svg"]}),|_|{})?.value;
    for f in rows(&rerender["files"]) {
        let restored = std::fs::read_to_string(field(f, "path"))?;
        if !vectors.contains(&restored) {
            let (n, a) = vectors
                .iter()
                .map(|s| {
                    (
                        s.chars()
                            .zip(restored.chars())
                            .take_while(|(a, b)| a == b)
                            .count(),
                        s,
                    )
                })
                .max_by_key(|(n, _)| *n)
                .unwrap();
            let excerpt = |s: &str| {
                s.chars()
                    .skip(n.saturating_sub(22))
                    .take(120)
                    .collect::<String>()
            };
            anyhow::bail!(
                "{} archived SVG changed at {n}, orig={} reissue={}",
                f["chart_table"],
                excerpt(a),
                excerpt(&restored)
            );
        }
        assert_eq!(f["format"], "svg");
    }
    assert_eq!(rows(&rerender["files"]).len(), 8);
    let mut save = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"current_chart":{
        "key":"trend_plot","title":"趋势","query":"","sort":null,"sort_label":"原顺序","visible":2,
        "loaded":6,"total":6,"selected":0,"selection":"测试",
        "plot":{"kind":"mapped","indices":[2,0],"rows":[p.results["trend_plot"][2],p.results["trend_plot"][0]]}
    }});
    save["current_chart"]["highlighted"] = json!([2]);
    let receipt = c.session.execute(ExportProject, &save, |_| {})?.value;
    let saved =
        std::path::PathBuf::from(receipt["export_dir"].as_str().unwrap()).join("当前图.svg");
    assert!(std::fs::read_to_string(saved)?.contains("aria-label=\"选集\""));
    let mut related = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"trend_plot","indices":[0,1,2],"mode":"related","target_key":"distribution_plot__2"});
    let hits = c.session.execute(TraceEvidence, &related, |_| {})?.value;
    assert_eq!(hits["indices"], json!([0]));
    assert_eq!(hits["selected"], 3);
    related["indices"] = json!([1]);
    assert_eq!(
        c.session.execute(TraceEvidence, &related, |_| {})?.value["indices"],
        json!([])
    );
    related["indices"] = json!([0, 2]);
    related["target_key"] = "network_plot".into();
    assert_eq!(
        c.session.execute(TraceEvidence, &related, |_| {})?.value["indices"],
        json!([0, 1])
    );
    save["current_chart"]["plot"]["rows"][1]["y"] = json!(999.);
    assert!(
        c.session
            .execute(ExportProject, &save, |_| {})
            .err()
            .unwrap()
            .to_string()
            .contains("原运行")
    );
    let p =
        json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"trend_plot","index":1});
    let empty = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(empty["row_count"], 0);
    assert!(empty["notes"][0].as_str().unwrap().contains("观测"));
    let prior = c.last()["run_id"].clone();
    for id in &ids {
        let cfg = &mut c.g.node_mut(id).unwrap().config;
        cfg["palette"] = "ink".into();
        cfg["font_scale"] = 105.into();
        cfg["view_title"] = "图表样式复验".into();
        for (k, title) in [("x_caption", "横轴名称"), ("y_caption", "纵轴名称")] {
            if cfg.get(k).is_some() {
                cfg[k] = title.into();
            }
        }
    }
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    for id in &ids {
        assert_eq!(c.record(id)["reuse_source"], prior, "{}", c.record(id));
        assert_eq!(
            c.record(id)["step_reuse"]["decision"],
            "restyled",
            "{}",
            c.record(id)
        );
    }
    let capture = |c: &Case| -> Result<Vec<_>> {
        let p = c.ws.current_project.as_ref().unwrap();
        let mut images = rows(&p.results["report_files"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|f| f.ends_with(".svg"))
            .map(|f| std::fs::read(c.ws.active_summary().unwrap().path.join(f)))
            .collect::<std::io::Result<Vec<_>>>()?;
        images.sort();
        assert_eq!(images.len(), 8);
        Ok(images)
    };
    let warm = capture(&c)?;
    c.ws = c
        .session
        .execute(
            RunWorkflow,
            &json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"full"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    assert!(
        warm == capture(&c)?,
        "drawing change altered compared with full rendering"
    );

    Ok(())
}

#[test]
fn grouped_terms_keep_their_own_contributors_in_both_figures_and_reopened_evidence() -> Result<()> {
    let mut c = Case::new()?;
    let src=c.node("table_input",json!({"table_text":"term,tf,source\n共享,3,甲\n共享,9,乙\n共享,4,甲\n其他,8,乙\n其他,2,丙"}));
    let map = c.node("map_terms", json!({"term_group_field":"source"}));
    c.wire(&src, &map)?;
    let svg = c.node("save_svg", json!({}));
    for (kind, out) in [
        ("word_cloud", "term_cloud"),
        ("ranking_chart", "term_ranking"),
    ] {
        let chart = c.node(kind, json!({}));
        c.edge(&map, "weighted_terms", &chart, "terms_in")?;
        c.edge(&chart, out, &svg, "render_in")?;
    }
    c.run()?;
    c.open()?;
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    assert_eq!(p.result_counts["weighted_terms"], 4);
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|pr| pr.id == c.pid)
        .unwrap()
        .path;
    let files = rows(&p.results["report_files"]);
    assert_eq!(files.len(), 2);
    for file in files {
        let image = std::fs::read_to_string(dir.join(file.as_str().unwrap()))?;
        for s in [
            "1·乙",
            "2·甲",
            "3·丙",
            "1·共享",
            "2·共享",
            "甲 · 共享",
            "乙 · 共享",
        ] {
            assert!(image.contains(s), "{s} missing");
        }
    }
    let id = c.last()["run_id"].clone();
    for key in ["term_cloud", "term_ranking"] {
        let data = c.stored(key)?;
        assert_eq!(data[0]["term_group"], "乙");
        assert_eq!(data[2]["term_group"], "甲");
        assert_eq!(data[2]["weight"], 7.);
        assert_eq!(data[2]["group_order"], 2);
        assert_eq!(data[2]["source_count"], 2);
        for (index, contributors) in [(0, json!([2])), (2, json!([1, 3]))] {
            let r = c
                .session
                .execute(
                    TraceEvidence,
                    &json!({"project_id":c.pid,"run_id":id,"result_key":key,"index":index}),
                    |_| {},
                )?
                .value;
            assert_eq!(rows(&r["steps"]).last().unwrap()["examples"], contributors);
        }
    }
    Ok(())
}

#[test]
fn promote_preserves_the_exact_row_scope_and_traces_the_original_table() -> Result<()> {
    let mut c = Case::new()?;
    c.node(
        "table_input",
        json!({"table_text":"term,tf\nfirst,7\nsecond,13\nthird,8"}),
    );
    c.run()?;
    let src = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "source_rows")
        .unwrap();
    let rid = c.last()["run_id"].clone();
    let artifact = field(src, "artifact_id").to_owned();
    let mut empty = c.g.clone();
    empty.nodes.clear();
    for (kind, _) in textflow_core::views::chart_kinds() {
        let branch =
            empty.branch_from_artifact(&c.ws, &artifact, None, kind, Default::default())?;
        assert_eq!(branch.draft.node(&branch.output).unwrap().node_type, kind);
        assert_eq!(branch.draft.edges.len() + 1, branch.draft.nodes.len());
    }
    let branch = empty.branch_from_artifact(
        &c.ws,
        &artifact,
        Some(&[2, 0]),
        "ranking_chart",
        Default::default(),
    )?;
    c.g = branch.draft;
    c.run()?;
    c.open()?;
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.results["source_rows"][0]["term"], "third");
    assert_eq!(p.results["term_ranking"][1]["term"], "first");
    let reply=c.session.execute(TraceEvidence,&json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"term_ranking","index":0}),|_|{})?.value;
    let last = rows(&reply["steps"]).last().unwrap();
    assert_eq!(last["run_id"], rid);
    assert_eq!(last["examples"], json!([3]));
    Ok(())
}

#[test]
fn scores_truth_and_curves_use_separate_inputs_and_reject_an_unconfirmed_reference() -> Result<()> {
    let mut c = Case::new()?;
    let input = c.node(
        "table_input",
        json!({"table_text":"id,A,B\none,0.9,0.1\ntwo,0.6,0.4\nthree,0.6,0.4\nfour,0.2,0.8"}),
    );
    let truth = c.node(
        "table_input",
        json!({"table_text":"doc_id,truth\nthree,B\none,A\nfour,B\ntwo,A"}),
    );
    let scores = c.node(
        "class_scores",
        json!({"score_source":"columns","score_columns":"A,B","id_field":"id","task_name":"测试"}),
    );
    c.wire(&input, &scores)?;
    let decided = c.node("class_decision", json!({"min_confidence":0.8}));
    c.wire(&scores, &decided)?;
    let cells = c.node("class_evaluation", json!({"independent_truth":true}));
    let curve = c.node(
        "class_curve",
        json!({"positive_label":"A","independent_truth":true}),
    );
    for (table, out, quality) in [
        (&decided, "class_decisions", &cells),
        (&scores, "class_scores", &curve),
    ] {
        c.edge(table, out, quality, "left_table_in")?;
        c.edge(&truth, "source_rows", quality, "right_table_in")?;
    }
    let heat=c.node("heatmap_chart",json!({"row_field":"actual","column_field":"predicted","measure_field":"count","view_title":"混淆矩阵"}));
    c.wire(&cells, &heat)?;
    let report = c.node("save_html_report", json!({}));
    c.edge(&heat, "heatmap_plot", &report, "report_in")?;
    for chart in ["roc", "pr"] {
        let plot = c.node("curve_chart", json!({"plot_mode":chart}));
        c.wire(&curve, &plot)?;
        c.edge(&plot, "curve_plot", &report, "report_in")?;
    }
    c.run()?;
    c.open()?;
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.result_counts["classification_curve"], 4);
    assert_eq!(p.results["classification_curve"][0]["roc_auc"], 0.875);
    assert_eq!(p.result_counts["heatmap_plot"], 6);
    assert_eq!(p.result_counts["curve_plot"], 4);
    assert_eq!(p.result_counts["curve_plot__2"], 3);
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|pr| pr.id == c.pid)
        .unwrap()
        .path;
    let file = rows(&p.results["report_files"])
        .iter()
        .filter_map(Value::as_str)
        .find(|s| s.ends_with(".html"))
        .context("missing chart report")?;
    let body = std::fs::read_to_string(dir.join(file))?;
    assert!(
        body.contains("曲线下面积 0.8750")
            && body.contains("平均精确率 0.8333")
            && body.contains("混淆矩阵")
    );
    c.g.node_mut(&curve).unwrap().config["independent_truth"] = false.into();
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&cells)["status"], "completed");
    assert_eq!(c.record(&curve)["status"], "failed");
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().result_counts["heatmap_plot"],
        6
    );
    Ok(())
}

#[test]
fn color_and_file_changes_reuse_the_actual_compute_request_but_an_edit_cannot() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let id =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "frequency_statistics")
            .unwrap()
            .node_id
            .clone();
    let mapped = c.node(
        "map_terms",
        json!({"term_field":"term","weight_field":"tf","combine":"sum"}),
    );
    c.wire(&id, &mapped)?;
    let cloud = c.node("word_cloud", json!({"view_limit":20}));
    c.edge(&mapped, "weighted_terms", &cloud, "terms_in")?;
    c.run()?;
    let first = c.last()["run_id"].clone();
    let terms = c.ws.current_project.as_ref().unwrap().results["frequency_table"].clone();
    c.g.node_mut(&cloud).unwrap().config["palette"] = json!("ink");
    c.g.node_mut(&cloud).unwrap().config["cloud_seed"] = json!(37);
    c.g.node_mut(&cloud).unwrap().config["figure_width_mm"] = json!(90);
    c.run()?;
    let plan = &c.last()["execution_plan"];
    assert_eq!(plan["total_compute_ms"], 0.0);
    assert_eq!(plan["analysis_reuse_source"], first);
    assert!(plan["result_reuse_source"].is_null());
    for key in [&id, &mapped] {
        assert_eq!(c.record(key)["reuse_source"], first);
    }
    assert_eq!(c.record(&cloud)["cache_hit"], false);
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["term_cloud"][0]["palette"],
        "ink"
    );
    let colored = c.last()["run_id"].clone();
    c.g.nodes
        .iter_mut()
        .find(|n| n.node_type == "save_png")
        .unwrap()
        .config["chart_dpi"] = 96.into();
    c.run()?;
    assert_eq!(c.last()["execution_plan"]["analysis_reuse_source"], first);
    assert_eq!(c.record(&cloud)["reuse_source"], colored);
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().results["frequency_table"],
        terms
    );
    c.g.node_mut(&id).unwrap().config["frequency_min_tf"] = 10.into();
    c.run()?;
    let changed = &c.last()["execution_plan"];
    assert!(changed["analysis_reuse_source"].is_null());
    for kind in [
        "term_document_analysis",
        "term_year_analysis",
        "document_clustering",
        "keyword_extraction",
    ] {
        let node = c.g.nodes.iter().find(|n| n.node_type == kind).unwrap();
        assert_eq!(
            c.record(&node.node_id)["reuse_source"],
            first,
            "{kind}: {:?}",
            changed["analysis_checkpoints"]
        );
    }
    assert_eq!(c.record(&id)["cache_hit"], false);
    assert_ne!(
        c.ws.current_project.as_ref().unwrap().results["frequency_table"],
        terms
    );
    assert_eq!(c.record(&mapped)["cache_hit"], false);
    let tables = |c: &Case| -> Result<std::collections::BTreeMap<String, String>> {
        let root = &c
            .ws
            .recent_projects
            .iter()
            .find(|r| r.id == c.pid)
            .unwrap()
            .path;
        let db = rusqlite::Connection::open_with_flags(
            root.join("project.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut stmt=db.prepare("SELECT result_key,payload_json_gz FROM result_tables WHERE result_key<>'report_files' ORDER BY result_key")?;
        let mut rows = stmt.query([])?;
        let mut out = std::collections::BTreeMap::new();
        while let Some(row) = rows.next()? {
            let bytes: Vec<u8> = row.get(1)?;
            let table: Value = serde_json::from_reader(flate2::read::GzDecoder::new(&bytes[..]))?;
            out.insert(row.get(0)?, textflow_compute::fingerprint(&table)?);
        }
        Ok(out)
    };
    let latest = tables(&c)?;
    c.ws = c
        .session
        .execute(
            RunWorkflow,
            &json!({"project_id":c.pid,"run_mode":"full","execution_mode":"rust"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    assert_eq!(c.last()["execution_plan"]["cache_hits"], 0);
    let fresh = tables(&c)?;
    assert_eq!(
        fresh.keys().collect::<Vec<_>>(),
        latest.keys().collect::<Vec<_>>()
    );
    for (key, prior) in latest {
        assert_eq!(fresh[&key], prior, "{key}");
    }
    Ok(())
}

#[test]
fn outlet_scope_keeps_the_entire_draft_but_never_executes_its_other_branches_or_files() -> Result<()>
{
    use textflow_core::workflow::Target;
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.run()?;
    let first = c.last()["run_id"].clone();
    let expected = c.ws.current_project.as_ref().unwrap().results["frequency_table"].clone();
    let n =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "frequency_statistics")
            .unwrap();
    let id = n.node_id.clone();
    let dest = Target::new(n, &n.outputs[0].port_id);
    let impossible = c.node(
        "map_terms",
        json!({"term_field":"wrong","weight_field":"n"}),
    );
    assert!(c.ws.inspect_workflow(&c.g).is_err());
    let branch = c.g.for_targets(std::slice::from_ref(&dest))?;
    assert!(branch.nodes.iter().all(|n| !matches!(
        n.node_type.as_str(),
        "term_year_analysis" | "cooccurrence_analysis" | "save_png" | "save_html_report"
    )));
    assert!(
        branch
            .nodes
            .iter()
            .any(|n| n.node_type == "dictionary_input")
    );
    assert!(c.ws.inspect_workflow(&branch).is_ok());
    let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &patch, |_| {})?;
    let hash = c.g.snapshot_hash()?;
    let mut p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[dest],"canvas_hash":hash});
    c.ws = c
        .session
        .execute(RunWorkflow, &p, |_| {})?
        .workspace
        .unwrap();
    let r = c.last();
    assert_eq!(r["target_scope"]["canvas_hash"], hash);
    assert_eq!(
        r["target_scope"]["outputs"][0]["result_key"],
        "frequency_table"
    );
    assert_eq!(c.record(&id)["status"], "completed");
    assert_eq!(r["status"], "completed");
    assert!(field(r, "output_summary").contains("局部运行"));
    assert!(
        rows(&r["node_runs"])
            .iter()
            .all(|v| v["node_id"] != impossible && !field(v, "node_type").starts_with("save_"))
    );
    let root = &c
        .ws
        .recent_projects
        .iter()
        .find(|r| r.id == c.pid)
        .unwrap()
        .path;
    let params: Value =
        serde_json::from_slice(&std::fs::read(root.join(field(r, "params_snapshot_path")))?)?;
    assert_eq!(params["target_scope"], r["target_scope"]);
    assert_eq!(params["canvas_definition"], json!(c.g));
    assert_eq!(params["workflow_definition"], json!(branch));
    let last = r["run_id"].clone();
    for (k, v) in [
        ("targets", json!([])),
        ("targets", json!([{"node_id":id,"port_id":"absent"}])),
        ("canvas_hash", json!("changed")),
    ] {
        let mut bad = p.clone();
        bad[k] = v;
        assert!(c.session.execute(RunWorkflow, &bad, |_| {}).is_err());
    }
    let export =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "save_png")
            .unwrap();
    p["targets"] = json!([{"node_id":export.node_id,"port_id":"artifact"}]);
    assert!(c.session.execute(RunWorkflow, &p, |_| {}).is_err());
    c.open()?;
    assert_eq!(c.last()["run_id"], last);
    let project = c.ws.current_project.as_ref().unwrap();
    assert!(project.run_history.iter().any(|r| r["run_id"] == first));
    assert_eq!(project.results["frequency_table"], expected);
    // The public v2 project always includes zero counts for unused base keys.
    assert_eq!(project.result_counts["term_year_table"], 0);
    assert!(
        !rows(&c.last()["artifacts"])
            .iter()
            .any(|a| a["result_key"] == "term_year_table")
    );
    assert_eq!(project.result_counts["report_files"], 0);
    assert!(c.ws.workflow().unwrap().node(&impossible).is_some());
    Ok(())
}

#[test]
fn local_documents_stop_at_the_requested_boundary_before_and_after_tokenization() -> Result<()> {
    use textflow_core::workflow::Target;
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    for (kind, port, key, stage) in [
        ("corpus_input", "corpus", "text_documents", "corpus"),
        (
            "sample_corpus",
            "sampled_corpus",
            "text_documents",
            "corpus",
        ),
        ("clean_text", "clean_corpus", "text_documents", "clean"),
        (
            "normalize_text",
            "normalized_corpus",
            "text_documents",
            "normalized",
        ),
        ("tokenize", "token_corpus", "filtered_documents", ""),
        (
            "filter_terms",
            "filtered_token_corpus",
            "filtered_documents",
            "",
        ),
    ] {
        let n =
            c.g.nodes
                .iter()
                .find(|n| n.node_type == kind)
                .context(kind)?;
        let target = Target::new(n, port);
        let id = n.node_id.clone();
        let graph = c.g.for_targets(std::slice::from_ref(&target))?;
        c.ws.inspect_workflow(&graph)
            .map_err(|e| anyhow::anyhow!("{kind} {}", e.message))?;
        let p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[target]});
        c.ws = c
            .session
            .execute(RunWorkflow, &p, |_| {})
            .with_context(|| kind)?
            .workspace
            .unwrap();
        let run = c.last();
        assert_eq!(
            run["target_scope"]["outputs"][0]["result_key"], key,
            "{kind}"
        );
        assert_eq!(c.record(&id)["status"], "completed", "{kind}");
        let pr = c.ws.current_project.as_ref().unwrap();
        assert!(
            pr.result_keys().contains(&key),
            "{kind} {:?}",
            pr.result_keys()
        );
        let row = &pr.results[key][0];
        assert!(row["doc_id"].is_string(), "{kind}");
        if stage.is_empty() {
            assert!(row["filtered_tokens"].is_array());
            assert!(!pr.result_keys().contains(&"text_documents"));
        } else {
            assert_eq!(row["text_stage"], stage, "{kind}");
            assert!(row["text"].is_string());
            assert!(!pr.result_keys().contains(&"filtered_documents"));
            assert!(
                rows(&run["node_runs"])
                    .iter()
                    .all(|n| n["node_type"] != "tokenize")
            );
        }
    }
    let focus =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "focus_terms")
            .unwrap();
    let dest = Target::new(focus, "focused_token_corpus");
    let p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[dest]});
    for _ in 0..2 {
        c.ws = c
            .session
            .execute(RunWorkflow, &p, |_| {})?
            .workspace
            .unwrap();
        let pr = c.ws.current_project.as_ref().unwrap();
        assert_eq!(pr.result_counts["focused_documents"], 180);
        assert!(pr.results["focused_documents"][0]["filtered_tokens"].is_array());
        assert_eq!(
            c.last()["target_scope"]["outputs"][0]["result_key"],
            "focused_documents"
        );
    }
    Ok(())
}

#[test]
fn local_router_materializes_only_the_requested_side_including_empty_outputs() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let source =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "corpus_input")
            .unwrap()
            .node_id
            .clone();
    let route = c.node(
        "conditional_router",
        json!({"field":"year","operator":"gte","values_text":"1988"}),
    );
    c.edge(&source, "corpus", &route, "corpus_in")?;
    for (year, port) in [
        (1988, "matched_corpus"),
        (1988, "unmatched_corpus"),
        (2500, "matched_corpus"),
    ] {
        c.g.node_mut(&route).unwrap().config["values_text"] = year.to_string().into();
        let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
        c.session.execute(SaveProject, &patch, |_| {})?;
        let p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental",
            "targets":[{"node_id":route,"port_id":port}]});
        c.ws = c
            .session
            .execute(RunWorkflow, &p, |_| {})?
            .workspace
            .unwrap();
        c.open()?;
        let pr = c.ws.current_project.as_ref().unwrap();
        let selected = port == "matched_corpus";
        let count =
            c.ws.corpus
                .iter()
                .filter(|doc| doc["year"].as_i64().is_some_and(|y| y >= year) == selected)
                .count();
        assert_eq!(
            pr.result_counts.get("text_documents"),
            Some(&count),
            "{port} {year}"
        );
        assert!(
            rows(&pr.results["text_documents"])
                .iter()
                .all(|r| (r["year"].as_i64().unwrap() >= year) == selected)
        );
        let saved = &c.record(&route)["output_previews"];
        assert!(saved.get("matched_table").is_none());
        assert_eq!(saved[port]["row_count"], count);
    }
    Ok(())
}

#[test]
fn attempts_preserve_the_last_commit_and_resume_only_matching_checkpoints() -> Result<()> {
    let mut c = Case::new()?;
    let input = c.node("table_input", json!({"table_text":"term,n\nink,3\nblue,5"}));
    let mapper = c.node("map_terms", json!({"term_field":"term","weight_field":"n"}));
    let cloud = c.node("word_cloud", json!({}));
    c.wire(&input, &mapper)?;
    c.edge(&mapper, "weighted_terms", &cloud, "terms_in")?;
    let lookup = json!({"project_id":c.pid});
    assert!(
        rows(&c.session.execute(ListRunAttempts, &lookup, |_| {})?.value["records"]).is_empty()
    );
    c.run()?;
    let published = c.last()["run_id"].clone();
    c.g.node_mut(&mapper).unwrap().config["weight_field"] = "missing".into();
    assert!(c.run().is_err());
    c.g.node_mut(&mapper).unwrap().config["weight_field"] = "n".into();
    c.g.node_mut(&input).unwrap().config["table_text"] = "term,n\nink,6\nblue,10".into();
    let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &patch, |_| {})?;
    let manifest = c.ws.active_summary().unwrap().path.join("project.json");
    let before = std::fs::read(&manifest)?;
    let stop = textflow_core::engine::RunControl::watched();
    let cancelled = c.session.execute_watched(
        RunWorkflow,
        &json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental"}),
        stop.clone(),
        |event| {
            if event.progress >= 0.72 && !stop.is_stopping() {
                assert!(stop.request_stop());
            }
        },
    )?;
    assert_eq!(cancelled.value["stopped"], true);
    assert_eq!(std::fs::read(&manifest)?, before);
    c.session = Session::new(Config::for_workspace(c._temp.path().join("workspace"))?);
    c.session.execute(LoadWorkspace, &json!({}), |_| {})?;
    c.open()?;
    assert_eq!(c.last()["run_id"], published);
    let attempts = c.session.execute(ListRunAttempts, &lookup, |_| {})?.value;
    assert_eq!(attempts["latest_success"], published);
    let r = rows(&attempts["records"]);
    assert_eq!(r.len(), 3);
    assert_eq!(r[0]["state"], "cancelled", "{attempts}");
    assert_eq!(r[1]["state"], "failed");
    assert!(field(&r[1], "reason").contains("missing"), "{attempts}");
    assert_eq!(r[2]["state"], "completed");
    assert_eq!(r[0]["checkpoints"], 2, "{attempts}");
    assert_eq!(std::fs::read(&manifest)?, before);
    c.run()?;
    assert_eq!(c.record(&mapper)["reuse_source"], r[0]["run"]);
    assert_eq!(c.record(&cloud)["reuse_source"], r[0]["run"]);
    assert_eq!(c.ws.current_project.as_ref().unwrap().run_history.len(), 2);
    Ok(())
}

#[test]
fn partial_native_analysis_preserves_real_siblings_and_blocks_dependent_controls() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let select = |kind: &str| {
        c.g.nodes
            .iter()
            .find(|n| n.node_type == kind)
            .unwrap()
            .node_id
            .clone()
    };
    let freq = select("frequency_statistics");
    let year = select("term_year_analysis");
    let html = select("save_html_report");
    let join = c.node(
        "join_results",
        json!({"join_keys_text":"no_matching_field"}),
    );
    c.edge(&freq, "frequency_table", &join, "left_table_in")?;
    c.edge(&year, "term_year_table", &join, "right_table_in")?;
    let blocked = c.node("save_csv", json!({"file_prefix":"unavailable"}));
    c.edge(&join, "joined_table", &blocked, "table_in")?;
    let plan = c.ws.inspect_workflow(&c.g).unwrap();
    assert!(
        plan.bindings.nodes[&join]
            .notices
            .iter()
            .any(|s| s.contains("no_matching_field"))
    );
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.last()["report_pending"], true);
    assert_eq!(c.record(&join)["status"], "failed");
    assert!(field(c.record(&join), "error_message").contains("no_matching_field"));
    assert_eq!(c.record(&html)["status"], "awaiting_confirmation");
    assert_eq!(c.record(&blocked)["status"], "blocked");
    assert_eq!(c.record(&freq)["status"], "completed");
    assert_eq!(c.record(&year)["status"], "completed");
    let project = c.ws.current_project.as_ref().unwrap();
    assert_eq!(project.run_history.len(), 1);
    assert_eq!(project.result_counts["frequency_table"], 398);
    assert!(!project.result_counts.contains_key("joined_table"));
    assert!(project.workflow().unwrap().node(&join).is_some());
    let files = rows(&project.results["report_files"]);
    assert!(files.iter().any(|f| field_or_empty(f).ends_with(".csv")));
    assert!(files.iter().all(
        |f| !field_or_empty(f).contains("unavailable") && !field_or_empty(f).ends_with(".html")
    ));
    fn field_or_empty(v: &Value) -> &str {
        v.as_str().unwrap_or_default()
    }
    let path =
        c.ws.active_summary()
            .unwrap()
            .path
            .join(field(c.last(), "params_snapshot_path"));
    let snapshot: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(
        rows(&snapshot["requested_definition"]["nodes"]).len(),
        c.g.nodes.len()
    );
    assert_eq!(
        rows(&snapshot["workflow_definition"]["nodes"]).len(),
        c.g.nodes.len() - 2
    );
    c.g.node_mut(&join).unwrap().config["join_keys_text"] = "term".into();
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    assert_eq!(c.record(&join)["status"], "completed");
    assert_eq!(c.record(&blocked)["status"], "completed");
    Ok(())
}

#[test]
fn partial_missing_encoder_does_not_suppress_a_classical_sibling_or_publish_its_downstream()
-> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let tokens =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "filter_terms")
            .unwrap()
            .node_id
            .clone();
    let model = c.node(
        "semantic_embedding",
        json!({"model":"bge-small-zh-v1.5-int8"}),
    );
    c.edge(&tokens, "filtered_token_corpus", &model, "token_corpus_in")?;
    let semantic = c.node("semantic_neighbors", json!({}));
    c.edge(&model, "semantic_embedding", &semantic, "embedding_in")?;
    let plan = c.ws.inspect_workflow(&c.g).unwrap();
    if c.ws
        .models
        .iter()
        .any(|m| m.id == "bge-small-zh-v1.5-int8" && m.state == textflow_models::State::Ready)
    {
        // Exercise the same diagnostic without touching a real installation.
        c.ws.models.clear();
        assert!(!c.ws.inspect_workflow(&c.g).unwrap().independent.is_empty());
        return Ok(());
    }
    assert!(!plan.independent.is_empty());
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&model)["status"], "failed");
    assert_eq!(c.record(&semantic)["status"], "blocked");
    let p = c.ws.current_project.as_ref().unwrap();
    assert_eq!(p.result_counts["frequency_table"], 398);
    assert!(!p.result_counts.contains_key("semantic_embedding"));
    assert!(!p.result_counts.contains_key("semantic_neighbors"));
    Ok(())
}

#[test]
fn partial_empty_text_keeps_a_direct_external_export_and_never_bypasses_the_report() -> Result<()> {
    let mut c = Case::new()?;
    let corpus = c.node("corpus_input", json!({}));
    let token = c.node("tokenize", json!({}));
    c.edge(&corpus, "corpus", &token, "corpus_in")?;
    let input = c.node("table_input", json!({"table_text":"name,n\nink,5"}));
    let csv = c.node("save_csv", json!({}));
    let html = c.node("save_html_report", json!({}));
    c.wire(&input, &csv)?;
    c.edge(&input, "source_rows", &html, "report_in")?;
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&corpus)["status"], "failed");
    assert_eq!(c.record(&token)["status"], "blocked");
    assert_eq!(c.record(&csv)["status"], "completed");
    assert_eq!(c.record(&html)["status"], "awaiting_confirmation");
    assert_eq!(
        rows(&c.ws.current_project.as_ref().unwrap().results["report_files"]).len(),
        1
    );
    Ok(())
}

#[test]
fn document_matrix_accepts_independent_research_metadata_and_uses_stored_groups() -> Result<()> {
    let mut c = Case::new()?;
    let vectors = c.node(
        "table_input",
        json!({"table_text":"doc_id,x,y\na,2,1\nb,5,1\nc,1,3\nd,5,2"}),
    );
    let meta=c.node("table_input",json!({"table_text":"id,year,class,team\nd,2014,patent,4\nb,2011,paper,3\nc,2013,patent,4\na,2009,paper,3"}));
    let matrix = c.node(
        "vector_matrix",
        json!({"id_field":"doc_id","unit":"document","vector_format":"wide","features":"x,y"}),
    );
    c.wire(&vectors, &matrix)?;
    let mut ids = vec![];
    for metric in ["research_gaps", "research_routes", "research_novelty"] {
        let measure=c.node("matrix_study",json!({"study_metric":metric,"id_field":"id","kind_field":"class","research_group_field":"team","min_similarity":-1.0}));
        c.edge(&matrix, "vector_space", &measure, "left_table_in")?;
        c.edge(&meta, "source_rows", &measure, "right_table_in")?;
        ids.push(measure);
    }
    c.ws.inspect_workflow(&c.g).unwrap();
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    let project = c.ws.current_project.as_ref().unwrap();
    assert_eq!(project.results["matrix_study"][0]["topic_id"], 3);
    assert_eq!(project.results["matrix_study"][0]["gap_pp"], 100.);
    assert_eq!(project.results["matrix_study__2"][0]["source_doc_id"], "c");
    assert_eq!(project.results["matrix_study__2"][0]["target_doc_id"], "d");
    assert_eq!(project.result_counts["matrix_study__3"], 4);
    assert!(
        c.last()["execution_plan"]["report_notes"]
            .to_string()
            .contains("覆盖缺口")
    );
    for id in &ids {
        let audit = &c.last()["execution_plan"]["operations"][format!("@{id}")]["details"];
        assert_eq!(audit["documents"], 4);
        assert_eq!(audit["study_details"]["grouping"]["method"], "supplied");
    }
    c.g.node_mut(&ids[1]).unwrap().config["min_similarity"] = 1.into();
    c.run()?;
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().result_counts["matrix_study__2"],
        0
    );
    assert!(
        c.last()["execution_plan"]["operations"][format!("@{}", ids[1])]["details"]["empty_reason"]
            .as_str()
            .unwrap()
            .contains("相似度")
    );
    assert_eq!(c.record(&ids[0])["cache_hit"], true);
    assert_eq!(c.record(&ids[2])["cache_hit"], true);
    Ok(())
}

#[test]
fn cartesian_experiment_forecasts_saved_matrix_and_retains_only_committed_groups_on_cancel()
-> Result<()> {
    use textflow_core::{
        resources::Budget,
        workflow::{Axis, expand_grid},
    };
    let mut c = Case::new()?;
    let input = c.node(
        "table_input",
        json!({"table_text":"term,tf\nabc,1\ndef,2\nghi,3"}),
    );
    let terms = c.node("map_terms", json!({}));
    let view = c.node("ranking_chart", json!({}));
    c.wire(&input, &terms)?;
    c.edge(&terms, "weighted_terms", &view, "terms_in")?;
    let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &patch, |_| {})?;
    let axis = |id: &str, key: &str, raw: &str| {
        let node = c.g.node(id).unwrap();
        Axis::parse(node, c.ws.definition(&node.node_type).unwrap(), key, raw)
    };
    let axes = [
        axis(&terms, "minimum", "0\n2")?,
        axis(&view, "palette", "暖色\n蓝绿\n单色")?,
    ];
    assert!(axis(&view, "palette", "暖色\nearth").is_err());
    assert!(axis(&terms, "minimum", "3\n3").is_err());
    assert!(expand_grid(&[axes[0].clone(), axes[0].clone()]).is_err());
    let many: Vec<_> = (0..8)
        .map(|i| Axis {
            node_id: i.to_string(),
            key: "k".into(),
            values: vec![0.into(), 1.into(), 2.into()],
        })
        .collect();
    assert!(expand_grid(&many).unwrap_err().to_string().contains("6561"));
    let matrix = expand_grid(&axes)?;
    assert_eq!(rows(&matrix).len(), 6);
    assert_eq!(matrix[0]["node_overrides"][&terms]["minimum"], 0);
    assert_eq!(matrix[2]["node_overrides"][&view]["palette"], "ink");
    assert_eq!(matrix[3]["node_overrides"][&view]["palette"], "earth");
    assert_eq!(matrix[3]["node_overrides"][&terms]["minimum"], 2);
    let raw = json!({"name":"阈值和配色","workflow_id":c.g.workflow_id,"axes":axes});
    let saved = c
        .session
        .execute(
            SaveExperimentSpec,
            &json!({"project_id":c.pid,"experiment":raw}),
            |_| {},
        )?
        .value;
    let spec = &saved["experiment"];
    assert_eq!(spec["variant_matrix"], matrix);
    c.open()?;
    assert_eq!(
        c.ws.current_project.as_ref().unwrap().experiment_specs[0],
        *spec
    );
    assert!(
        c.ws.experiment_forecast(&c.g, spec, Budget::default(), || true)
            .is_err()
    );
    let estimate =
        c.ws.experiment_forecast(&c.g, spec, Budget::default(), || false)?;
    assert_eq!(estimate.count, 6);
    assert_eq!(estimate.peak, *estimate.estimated.iter().max().unwrap());
    assert!(estimate.max_input > 0 && estimate.tables && !estimate.text);
    let mut payload = json!({"project_id":c.pid,"experiment_id":spec["experiment_id"],"execution_mode":"rust","experiment_stamp":"stale"});
    let stale = c
        .session
        .execute(RunExperimentMatrix, &payload, |_| {})
        .err()
        .unwrap();
    assert!(format!("{stale:#}").contains("预估"), "{stale:#}");
    payload["experiment_stamp"] = estimate.stamp.into();
    let stop = textflow_core::engine::RunControl::watched();
    let mut fired = false;
    let cancelled =
        c.session
            .execute_watched(RunExperimentMatrix, &payload, stop.clone(), |event| {
                if !fired && event.message.starts_with("[2/6]") {
                    fired = stop.request_stop();
                }
            })?;
    assert_eq!(cancelled.value["stopped"], true, "{fired}");
    c.open()?;
    let project = c.ws.current_project.as_ref().unwrap();
    assert_eq!(project.run_history.len(), 1);
    assert_eq!(project.latest().unwrap()["variant_index"], 0);
    let completed = c
        .session
        .execute(RunExperimentMatrix, &payload, |_| {})?
        .workspace
        .unwrap()
        .current_project
        .unwrap();
    assert_eq!(completed.run_history.len(), 7);
    assert_eq!(completed.latest().unwrap()["variant_index"], 5);
    assert_eq!(completed.latest().unwrap()["variant_overrides"], matrix[5]);
    assert_eq!(completed.workflow().unwrap(), &c.g);
    assert_eq!(completed.result_counts["weighted_terms"], 2);
    Ok(())
}

#[test]
fn cartesian_experiment_rejects_a_parameter_when_one_variant_turns_it_off() -> Result<()> {
    use textflow_core::{
        resources::Budget,
        workflow::{Axis, expand_grid},
    };
    let mut c = Case::new()?;
    let input = c.node("table_input", json!({"table_text":"term,tf\nabc,1\ndef,2"}));
    let plot = c.node(
        "distribution_chart",
        json!({"measure_field":"tf","series_field":"term","plot_mode":"histogram"}),
    );
    c.wire(&input, &plot)?;
    let axes = [
        Axis {
            node_id: plot.clone(),
            key: "plot_mode".into(),
            values: vec!["histogram".into(), "box".into()],
        },
        Axis {
            node_id: plot.clone(),
            key: "bins".into(),
            values: vec![3.into(), 4.into()],
        },
    ];
    let spec = json!({"name":"统计方式与箱数","workflow_id":c.g.workflow_id,"axes":axes,"variant_matrix":expand_grid(&axes)?});
    let err =
        c.ws.experiment_forecast(&c.g, &spec, Budget::default(), || false)
            .unwrap_err();
    assert!(format!("{err:#}").contains("未参与计算"), "{err:#}");
    let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &patch, |_| {})?;
    let saved = c
        .session
        .execute(
            SaveExperimentSpec,
            &json!({"project_id":c.pid,"experiment":spec}),
            |_| {},
        )?
        .value;
    let error=c.session.execute(RunExperimentMatrix,&json!({"project_id":c.pid,"experiment_id":saved["experiment"]["experiment_id"],"execution_mode":"rust"}),|_|{}).err().unwrap();
    assert!(format!("{error:#}").contains("未参与计算"), "{error:#}");
    c.open()?;
    assert!(
        c.ws.current_project
            .as_ref()
            .unwrap()
            .run_history
            .is_empty()
    );
    Ok(())
}

#[test]
fn composed_html_follows_slots_and_restores_the_same_figures_from_history() -> Result<()> {
    use textflow_core::views::PanelSlot;
    let mut c = Case::new()?;
    let src = c.node(
        "table_input",
        json!({"table_text":"term,tf,df,private\nink,9,2,DO_NOT_EMBED\nblue,5,3,unused"}),
    );
    let count = c.node("map_terms", json!({"weight_field":"tf"}));
    let coverage = c.node("map_terms", json!({"weight_field":"df"}));
    let cloud = c.node("word_cloud", json!({"view_title":"出现次数"}));
    let rank = c.node("ranking_chart", json!({"view_title":"覆盖篇数"}));
    let panel = c.node(
        "compose_report",
        json!({
            "view_title":"两种统计口径","section_note":"两者不可相加 <script>",
            "panel_layout":PanelSlot::encode(&[
                PanelSlot{source:rank.clone(),caption:"每篇只计一次".into()},
                PanelSlot{source:cloud.clone(),caption:"每次都计 <b>".into()},
            ])?
        }),
    );
    let html = c.node("save_html_report", json!({}));
    for m in [&count, &coverage] {
        c.wire(&src, m)?;
    }
    c.edge(&count, "weighted_terms", &cloud, "terms_in")?;
    c.edge(&coverage, "weighted_terms", &rank, "terms_in")?;
    assert!(
        c.edge(&count, "weighted_terms", &panel, "figures_in")
            .is_err()
    );
    c.edge(&cloud, "term_cloud", &panel, "figures_in")?;
    c.edge(&rank, "term_ranking", &panel, "figures_in")?;
    c.edge(&panel, "report_panels", &html, "report_in")?;
    let mut bad = c.g.clone();
    bad.edges.retain(|e| e.from_node != cloud);
    let error = c.ws.inspect_workflow(&bad).unwrap_err();
    assert!(error.message.contains("顺序和图注"), "{error:?}");
    let group =
        c.g.group("报告组合", &[cloud.clone(), rank.clone(), panel.clone()])?;
    let (copy, second) = c.g.duplicate_component(&c.ws, &group, Default::default())?;
    let node = second
        .nodes
        .iter()
        .filter_map(|id| copy.node(id))
        .find(|n| n.node_type == "compose_report")
        .unwrap();
    let links = PanelSlot::draft(&copy, node, &node.config);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].caption, "每篇只计一次");
    assert_ne!(links[0].source, rank);
    c.ws.inspect_workflow(&copy).unwrap();
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["node_runs"]);
    let p = c.ws.current_project.as_ref().unwrap();
    let panels = rows(&p.results["report_panels"]);
    assert_eq!(panels.len(), 2);
    assert_eq!(panels[0]["source_key"], "term_ranking");
    assert_eq!(panels[1]["source_key"], "term_cloud");
    assert_eq!(
        panels[0]["source_sha256"],
        textflow_compute::fingerprint(&p.results["term_ranking"])?
    );
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|p| p.id == c.pid)
        .unwrap()
        .path;
    let output = rows(&p.results["report_files"])
        .iter()
        .find_map(Value::as_str)
        .unwrap();
    let body = std::fs::read_to_string(dir.join(output))?;
    let check = |body: &str| {
        let portion = body.split("<h2>结果表").next().unwrap();
        assert!(portion.contains("两者不可相加 &lt;script&gt;"));
        assert!(!portion.contains("<script>") && !portion.contains("DO_NOT_EMBED"));
        assert_eq!(portion.matches("<figcaption>").count(), 2);
        let (_, rest) = portion.split_once("每篇只计一次").unwrap();
        assert!(rest.contains("每次都计 &lt;b&gt;"));
        assert!(
            portion
                .split_once("每篇只计一次")
                .unwrap()
                .0
                .contains("权重列 df")
                && rest.contains("权重列 tf")
        );
        let gallery = portion.split_once("plots panels cols-2").unwrap().1;
        let anchors = gallery
            .split("href=\"#data-")
            .skip(1)
            .map(|link| link.split('"').next().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(anchors.len(), 2);
        assert_ne!(anchors[0], anchors[1]);
        for anchor in anchors {
            assert_eq!(
                body.matches(&format!("<section id=\"data-{anchor}\">"))
                    .count(),
                1
            );
        }
        assert_eq!(
            gallery
                .split("</figure>")
                .take(2)
                .map(|p| p.matches("<svg").count())
                .collect::<Vec<_>>(),
            [1, 1]
        );
    };
    check(&body);
    assert!(!body.contains("DO_NOT_EMBED"));
    let id = c.last()["run_id"].clone();
    let trace = json!({"project_id":c.pid,"run_id":id,"result_key":"report_panels","index":0});
    let proof = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
    let steps = rows(&proof["steps"]);
    assert!(
        steps
            .iter()
            .any(|s| s["key"] == "term_ranking" && s["selected"] == 2),
        "{proof}"
    );
    assert!(!steps.iter().any(|s| s["key"] == "term_cloud"));
    c.g.node_mut(&html).unwrap().config["include_charts"] = false.into();
    c.run()?;
    let p = c.ws.current_project.as_ref().unwrap();
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|p| p.id == c.pid)
        .unwrap()
        .path;
    let output = rows(&p.results["report_files"])
        .iter()
        .find_map(Value::as_str)
        .unwrap();
    let body = std::fs::read_to_string(dir.join(output))?;
    assert!(!body.contains("<svg") && !body.contains(">blue<") && body.contains("每篇只计一次"));
    let params = json!({"project_id":c.pid,"scope":"rebuild","formats":["html"],"run_id":id});
    let output = c.session.execute(ExportProject, &params, |_| {})?.value;
    check(&std::fs::read_to_string(field(
        &output["files"][0],
        "path",
    ))?);
    Ok(())
}

#[test]
fn partition_two_token_paths_keep_exact_members_after_reopen_and_local_run() -> Result<()> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.g.nodes.clear();
    c.g.edges.clear();
    let root = c.node("corpus_input", json!({}));
    let split = c.node(
        "split_corpus",
        json!({"splits_text":"train:2\ntest:1","split_strategy":"ratio","seed":77}),
    );
    c.edge(&root, "corpus", &split, "corpus_in")?;
    let by_time = c.node("bucket_by_time", json!({"granularity":"5_year"}));
    c.edge(&root, "corpus", &by_time, "corpus_in")?;
    let window = c.node(
        "select_partition",
        json!({"labels_text":"1981-1985\n1986-1990"}),
    );
    c.edge(&by_time, "time_bucket_table", &window, "assignment_in")?;
    let count = c.node(
        "aggregate_rows",
        json!({"aggregation":"count","new_field":"papers","group_by":"time_bucket"}),
    );
    c.edge(&by_time, "time_bucket_table", &count, "table_in")?;
    let mut paths = Vec::new();
    for name in ["train", "test"] {
        let select = c.node("select_partition", json!({"labels_text":name}));
        let token = c.node("tokenize", json!({}));
        let freq = c.node("frequency_statistics", json!({}));
        c.edge(&split, "split_assignment_table", &select, "assignment_in")?;
        c.edge(&select, "selected_corpus", &token, "corpus_in")?;
        c.edge(&token, "token_corpus", &freq, "token_corpus_in")?;
        paths.push((name, select, token, freq));
    }
    for total in [240, 120] {
        if total == 120 {
            let sample = c.node(
                "sample_corpus",
                json!({"sample_mode":"first","sample_size":120}),
            );
            c.g.edges.retain(|e| e.to_node != split);
            c.edge(&root, "corpus", &sample, "corpus_in")?;
            c.edge(&sample, "sampled_corpus", &split, "corpus_in")?;
        }
        let plan =
            c.ws.inspect_workflow(&c.g)
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        assert!(
            plan.bindings.nodes[&window]
                .notices
                .iter()
                .any(|s| s.contains("文档编号"))
        );
        c.run()?;
        c.open()?;
        let p = c.ws.current_project.as_ref().unwrap();
        let mut assigned = BTreeMap::<&str, BTreeSet<String>>::new();
        let assignments = c.stored("split_assignments")?;
        for row in &assignments {
            assert!(
                assigned
                    .entry(field(row, "split_name"))
                    .or_default()
                    .insert(field(row, "doc_id").to_owned())
            );
        }
        assert_eq!(assigned["train"].len(), total * 2 / 3);
        assert_eq!(assigned["test"].len(), total / 3);
        assert!(assigned["train"].is_disjoint(&assigned["test"]));
        for (name, _, token, freq) in &paths {
            let route = plan.bindings.nodes[token].route;
            let key = textflow_compute::result_key("filtered_documents", route);
            let freq_key = textflow_compute::result_key("frequency_table", route);
            assert_eq!(route, plan.bindings.nodes[freq].route);
            assert!(p.result_counts[&freq_key] > 5);
            let observed = c
                .stored(&key)?
                .iter()
                .map(|r| field(r, "doc_id").to_string())
                .collect::<BTreeSet<_>>();
            assert_eq!(observed, assigned[name], "{name} · {key}");
        }
        let summary = c.stored("grouped_rows")?;
        let dates = c.stored("time_bucket_assignments")?;
        assert_eq!(
            summary
                .iter()
                .map(|v| v["papers"].as_u64().unwrap())
                .sum::<u64>(),
            dates.len() as u64
        );
        assert!(summary.iter().all(|s| {
            s["papers"]
                == dates
                    .iter()
                    .filter(|r| r["time_bucket"] == s["time_bucket"])
                    .count()
        }));
    }
    let p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[{"node_id":window,"port_id":"selected_corpus"}]});
    c.ws = c
        .session
        .execute(RunWorkflow, &p, |_| {})?
        .workspace
        .unwrap();
    c.open()?;
    let pr = c.ws.current_project.as_ref().unwrap();
    let expected =
        c.ws.corpus
            .iter()
            .filter(|d| {
                d["year"]
                    .as_i64()
                    .is_some_and(|y| (1981..=1990).contains(&y))
            })
            .map(|d| field(d, "doc_id"))
            .collect::<BTreeSet<_>>();
    assert!(!expected.is_empty());
    let docs = c.stored("text_documents")?;
    let observed = docs
        .iter()
        .map(|d| field(d, "doc_id"))
        .collect::<BTreeSet<_>>();
    assert_eq!(observed, expected);
    // Base table placeholders in the workspace are not stored artifacts.
    assert_eq!(
        pr.result_counts
            .get("frequency_table")
            .copied()
            .unwrap_or(0),
        0
    );
    assert!(
        rows(&c.last()["node_runs"])
            .iter()
            .all(|r| r["node_type"] != "frequency_statistics")
    );
    assert!(
        rows(&c.last()["artifacts"])
            .iter()
            .all(|r| r["result_key"] != "frequency_table")
    );
    Ok(())
}

#[test]
fn partition_duplicates_bind_their_own_tables_and_empty_group_only_stops_one_route() -> Result<()> {
    use textflow_core::workflow::RECIPES;
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.g.nodes.clear();
    c.g.edges.clear();
    let recipe = RECIPES.iter().find(|r| r.key == "partition").unwrap();
    let (first, a) = c.g.insert_recipe(&c.ws, recipe, Default::default())?;
    let (both, b) = first.duplicate_component(&c.ws, &a, Default::default())?;
    c.g = both;
    let split = |g: &Workflow, ids: &Vec<String>| {
        ids.iter()
            .find(|id| g.node(id).unwrap().node_type == "split_corpus")
            .unwrap()
            .clone()
    };
    let second = split(&c.g, &b.nodes);
    let cfg = &mut c.g.node_mut(&second).unwrap().config;
    cfg["split_strategy"] = "ordered".into();
    cfg["splits_text"] = "train:1\ntest:3".into();
    c.run()?;
    let plan = c.ws.inspect_workflow(&c.g).unwrap();
    for (group, n) in [(&a, 168), (&b, 60)] {
        let base = split(&c.g, &group.nodes);
        let key = &plan.bindings.nodes[&base].outputs[0].key;
        let data = c.stored(key)?;
        let train = data
            .iter()
            .filter(|r| r["split_name"] == "train")
            .map(|r| field(r, "doc_id"))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(train.len(), n, "{key}");
        let slot = group
            .nodes
            .iter()
            .find(|id| c.g.node(id).unwrap().config["labels_text"] == "train")
            .unwrap();
        let token =
            &c.g.edges
                .iter()
                .find(|e| e.from_node == *slot)
                .unwrap()
                .to_node;
        let docs = c.stored(&textflow_compute::result_key(
            "filtered_documents",
            plan.bindings.nodes[token].route,
        ))?;
        assert_eq!(
            docs.iter()
                .map(|r| field(r, "doc_id"))
                .collect::<std::collections::BTreeSet<_>>(),
            train
        );
    }
    let empty = b
        .nodes
        .iter()
        .find(|id| c.g.node(id).unwrap().config["labels_text"] == "test")
        .unwrap();
    c.g.node_mut(empty).unwrap().config["labels_text"] = "absent".into();
    let downstream = |id: &str| {
        c.g.edges
            .iter()
            .find(|e| e.from_node == id)
            .unwrap()
            .to_node
            .clone()
    };
    let token = downstream(empty);
    let freq = downstream(&token);
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&token)["status"], "failed");
    assert_eq!(c.record(&freq)["status"], "blocked");
    assert_eq!(
        rows(&c.last()["node_runs"])
            .iter()
            .filter(|r| r["node_type"] == "frequency_statistics" && r["status"] == "completed")
            .count(),
        3
    );
    Ok(())
}

#[test]
fn keyword_scope_projections_reuse_order_scores_and_correct_archived_route() -> Result<()> {
    use textflow_core::concordance::Target;
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.g.nodes.clear();
    c.g.edges.clear();
    let root = c.node("corpus_input", json!({}));
    let mut extraction = vec![];
    for k in [3, 7] {
        let token = c.node("tokenize", json!({"enable_ngrams":k==7}));
        c.edge(&root, "corpus", &token, "corpus_in")?;
        let terms = c.node(
            "keyword_extraction",
            json!({"top_k_project":k,"top_k_per_doc":k}),
        );
        c.edge(&token, "token_corpus", &terms, "token_corpus_in")?;
        extraction.push(terms);
    }
    c.run()?;
    for n in &extraction {
        let preview = &c.record(n)["output_previews"];
        let doc = preview["document_keyword_rows"]["row_count"]
            .as_u64()
            .unwrap();
        let all = preview["keyword_table"]["row_count"].as_u64().unwrap();
        let project = preview["project_keyword_rows"]["row_count"]
            .as_u64()
            .unwrap();
        assert!(doc > project && project > 0);
        assert_eq!(all, doc + project);
        assert_eq!(c.g.node(n).unwrap().config["top_k_project"], project);
    }
    assert!(
        !rows(&c.last()["artifacts"])
            .iter()
            .any(|r| field(r, "result_key").starts_with("document_keyword_rows"))
    );
    let no_link = c.last()["node_runs"].clone();
    c.run()?;
    for n in &extraction {
        assert_eq!(
            c.record(n)["output_previews"],
            rows(&no_link).iter().find(|r| r["node_id"] == *n).unwrap()["output_previews"]
        );
    }
    let export = c.node("save_csv", json!({}));
    for n in &extraction {
        for p in ["document_keyword_rows", "project_keyword_rows"] {
            c.edge(n, p, &export, "table_in")?;
        }
    }
    let mapping = c.node(
        "map_terms",
        json!({"term_field":"keyword","weight_field":"score"}),
    );
    let first = c.g.node(&extraction[0]).unwrap();
    let map = c.g.node(&mapping).unwrap();
    assert!(
        c.g.connection_route(&c.ws, first, &first.outputs[0], map, &map.inputs[0])
            .is_err()
    );
    c.edge(&extraction[0], "project_keyword_rows", &mapping, "table_in")?;
    c.run()?;
    c.open()?;
    let run = c.last()["run_id"].clone();
    let plan = c.ws.inspect_workflow(&c.g).unwrap();
    let mut routes = std::collections::BTreeSet::new();
    for n in &extraction {
        let binding = &plan.bindings.nodes[n];
        let get = |key: &str| {
            binding
                .outputs
                .iter()
                .find(|s| s.port == key)
                .unwrap()
                .key
                .as_str()
        };
        let full = get("keyword_table");
        let single = get("document_keyword_rows");
        let overall = get("project_keyword_rows");
        let all = c.stored(full)?;
        let docs = c.stored(single)?;
        let total = c.stored(overall)?;
        assert!(!total.is_empty() && !docs.is_empty());
        assert!(
            docs.iter()
                .all(|r| r["scope"] == "doc" && r["doc_id"].is_string())
        );
        assert!(
            total
                .iter()
                .all(|r| r["scope"] == "project" && r["doc_id"].is_null())
        );
        assert!(docs.iter().chain(&total).eq(all.iter()));
        for (alias, data) in [(single, &docs), (overall, &total)] {
            let info = &c.last()["execution_plan"]["analysis_outputs"][alias];
            assert_eq!(info["source"], full);
            assert_eq!(info["route"], binding.route);
            routes.insert(binding.route);
            let project = c.ws.current_project.as_ref().unwrap();
            let path = rows(&project.results["report_files"])
                .iter()
                .find_map(|p| p.as_str().filter(|s| s.ends_with(&format!("{alias}.csv"))))
                .context("scope export missing")?;
            let records = csv::Reader::from_path(c.ws.active_summary().unwrap().path.join(path))
                .with_context(|| format!("范围表 {path}"))?
                .records()
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(records.len(), data.len());
            let trace = json!({"project_id":c.pid,"run_id":run,"result_key":alias,"index":0});
            let proof = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
            assert!(proof["documents"].as_u64().unwrap() > 0);
            let query = Target::for_row(alias, &data[0]).unwrap();
            let p = json!({"project_id":c.pid,"run_id":run,"result_key":alias,"target":query});
            let hits = c
                .session
                .execute(Concordance, &p, |_| {})?
                .concordance
                .unwrap();
            assert_eq!(hits.result_key, alias);
            assert!(hits.occurrences > 0);
            if alias == single {
                assert_eq!(hits.documents.len(), 1);
            }
        }
    }
    assert_eq!(routes.len(), 2);
    let request = json!({"project_id":c.pid,"run_mode":"incremental","execution_mode":"rust","targets":[{"node_id":extraction[1],"port_id":"project_keyword_rows"}]});
    c.ws = c
        .session
        .execute(RunWorkflow, &request, |_| {})?
        .workspace
        .unwrap();
    assert_eq!(c.stored("project_keyword_rows")?.len(), 7);
    assert!(rows(&c.last()["report_files"]).is_empty());
    Ok(())
}

#[test]
fn row_subset_export_reloads_full_archive_in_display_order_and_rejects_stale_indexes() -> Result<()>
{
    let mut c = Case::new()?;
    let mut raw = "label,value\n".to_string();
    for i in 0..5000 {
        raw.push_str(&format!("item{i},{i}\n"));
    }
    let id = c.node("table_input", json!({"table_text":raw}));
    c.run()?;
    c.open()?;
    let rid = c.last()["run_id"].clone();
    c.g.node_mut(&id).unwrap().config["table_text"] = "label,value\nother,1".into();
    c.run()?;
    let key = "source_rows";
    let cmd = json!({"project_id":c.pid,"run_id":rid,"current_table":key,"scope":"current","formats":["csv","xlsx"],
        "row_selection":{"kind":"visible","total":5000,"key":key,"rows":[4870,3,29]}});
    let receipt = c.session.execute(ExportProject, &cmd, |_| {})?.value;
    assert_eq!(receipt["row_selection"]["rows"], 3);
    assert_eq!(receipt["row_selection"]["total"], 5000);
    assert_eq!(receipt["tables"][0]["rows"], 3);
    assert_eq!(rows(&receipt["files"]).len(), 2);
    for file in rows(&receipt["files"]) {
        let table = textflow_files::read(std::path::Path::new(field(file, "path")), 20)?;
        let label = table
            .fields
            .iter()
            .position(|name| name == "label")
            .context("missing label")?;
        assert_eq!(table.count, 3);
        assert_eq!(
            table.rows.iter().map(|r| &r[label]).collect::<Vec<_>>(),
            ["item4870", "item3", "item29"]
        );
    }
    for (name, value) in [
        ("rows", json!([])),
        ("rows", json!([1, 1])),
        ("rows", json!([5000])),
        ("rows", json!([-1])),
        ("total", json!(4999)),
        ("kind", json!("selected")),
        ("key", json!("different")),
    ] {
        let mut p = cmd.clone();
        p["row_selection"][name] = value;
        assert!(c.session.execute(ExportProject, &p, |_| {}).is_err());
    }
    for (name, value) in [
        ("scope", json!("include")),
        ("formats", json!(["html"])),
        ("run_id", c.last()["run_id"].clone()),
    ] {
        let mut p = cmd.clone();
        p[name] = value;
        assert!(c.session.execute(ExportProject, &p, |_| {}).is_err());
    }
    assert_eq!(c.stored("source_rows")?[0]["label"], "other");
    Ok(())
}

#[test]
fn column_units_survive_history_renames_and_reissued_reports_without_name_guessing() -> Result<()> {
    use textflow_core::views::{input_schema, metrics::Metric};
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    c.run()?;
    c.open()?;
    let freq = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "frequency_table")
        .unwrap();
    let id = field(freq, "artifact_id").to_string();
    assert_eq!(
        c.ws.artifact_schema(&id).measures["avg_per_doc"],
        Metric::TfPerHit
    );
    c.g = Workflow::default();
    let root = c.node("table_input", json!({"artifact_id":id}));
    let project = c.node(
        "select_columns",
        json!({"columns":"term,df=tf,tf=次数,avg_per_doc,coverage_ratio=比例"}),
    );
    let sort = c.node("sort_rows", json!({"field":"tf","limit":3}));
    let chart = c.node("map_terms", json!({"weight_field":"tf","combine":"reject"}));
    let cloud = c.node("word_cloud", json!({}));
    let article = c.node("save_html_report", json!({}));
    c.wire(&root, &project)?;
    c.wire(&project, &sort)?;
    c.wire(&sort, &chart)?;
    c.edge(&chart, "weighted_terms", &cloud, "terms_in")?;
    c.edge(&sort, "sorted_rows", &article, "report_in")?;
    let spec = input_schema(&c.g, &chart, 0, |x| c.ws.artifact_schema(x));
    assert_eq!(spec.measures["tf"], Metric::Df);
    assert_eq!(spec.measures["次数"], Metric::Tf);
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    let coded = |key: &str| {
        rows(&c.last()["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .unwrap()
    };
    let sort_schema = textflow_core::views::Schema::archive(coded("sorted_rows"));
    assert_eq!(sort_schema.measures, spec.measures);
    assert_eq!(
        textflow_core::views::Schema::archive(coded("term_cloud")).measures["weight"],
        Metric::Df
    );
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|p| p.id == c.pid)
        .unwrap()
        .path;
    let output = rows(&c.ws.current_project.as_ref().unwrap().results["report_files"])
        .iter()
        .find_map(Value::as_str)
        .unwrap();
    let check = |body: &str| {
        assert!(body.contains("<dt>tf</dt><dd>含词文档数（篇）"));
        assert!(body.contains("<dt>次数</dt><dd>总词频（次）"));
        assert!(body.contains("总词频 ÷ 含词文档数") && body.contains("含词文档数 ÷ 范围内文档数"));
        assert!(!body.contains("<dt>tf</dt><dd>总词频"));
    };
    check(&std::fs::read_to_string(dir.join(output))?);
    let params = json!({"project_id":c.pid,"scope":"current","current_table":"sorted_rows","formats":["html"],"run_id":c.last()["run_id"]});
    let output = c.session.execute(ExportProject, &params, |_| {})?.value;
    check(&std::fs::read_to_string(field(
        &output["files"][0],
        "path",
    ))?);
    let query = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"sorted_rows","mode":"selected","index":0});
    let trace = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    let mut payload = trace["query"].clone();
    payload["project_id"] = c.pid.clone().into();
    payload["sha256"] = trace["sha256"].clone();
    let pinned = c.session.execute(PinEvidence, &payload, |_| {})?.value;
    let source = field(&pinned["source"], "id");
    c.open()?;
    assert_eq!(c.ws.artifact_schema(source).measures["tf"], Metric::Df);
    c.g = Workflow::default();
    let pinned_source = c.node("table_input", json!({"artifact_id":source}));
    let passthrough = c.node("select_columns", json!({"columns":"term,tf"}));
    c.wire(&pinned_source, &passthrough)?;
    c.run()?;
    let artifact = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "selected_rows")
        .unwrap();
    assert_eq!(
        textflow_core::views::Schema::archive(artifact).measures["tf"],
        Metric::Df
    );
    Ok(())
}

#[test]
fn document_forward_hits_match_archived_counts_cloud_and_pairs_after_an_edit() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let freq =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "frequency_statistics")
            .unwrap()
            .node_id
            .clone();
    let mapping = c.node("map_terms", json!({"weight_field":"tf"}));
    c.wire(&freq, &mapping)?;
    let cloud = c.node("word_cloud", json!({"view_limit":40}));
    c.edge(&mapping, "weighted_terms", &cloud, "terms_in")?;
    let doc_id = field(&c.ws.corpus[0], "doc_id").to_owned();
    let ext = c.node(
        "table_input",
        json!({"table_text":format!("doc_id,term\n{doc_id},laser")}),
    );
    let pass = c.node("select_columns", json!({"columns":"doc_id"}));
    c.wire(&ext, &pass)?;
    c.run()?;
    let rid = c.last()["run_id"].clone();
    let original = |key: &str| json!({"project_id":"project-open-papers-01","run_id":rid,"result_key":key,"index":0,"limit":50});
    let forward = |id: &str| json!({"project_id":"project-open-papers-01","run_id":rid,"mode":"downstream","doc_id":id});
    let mut subset = original("source_rows");
    subset["mode"] = "selected".into();
    assert_eq!(
        c.session.execute(TraceEvidence, &subset, |_| {})?.value["documents"],
        0
    );
    let query = forward(&doc_id);
    let before = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    assert_eq!(before["in_scope"], true, "{before}");
    fn table<'a>(v: &'a Value, key: &str) -> &'a Value {
        rows(&v["steps"])
            .iter()
            .find(|s| s["key"] == key)
            .unwrap_or_else(|| panic!("missing {key}"))
    }
    for key in ["source_rows", "selected_rows"] {
        let step = table(&before, key);
        assert_eq!(step["selected"], 0);
        assert_eq!(step["incomplete"], true);
    }
    assert_eq!(table(&before, "filtered_documents")["selected"], 1);
    for key in [
        "frequency_table",
        "term_year_table",
        "cooccurrence_table",
        "term_cloud",
    ] {
        let reverse = c
            .session
            .execute(TraceEvidence, &original(key), |_| {})?
            .value;
        let r = &reverse["rows"][0];
        let doc = field(r, "doc_id");
        assert!(!doc.is_empty(), "{key} returned no doc");
        let proof = c
            .session
            .execute(TraceEvidence, &forward(doc), |_| {})?
            .value;
        let step = table(&proof, key);
        assert_eq!(step["incomplete"], false, "{step}");
        assert!(
            rows(&step["indices"]).contains(&json!(0)),
            "{key} {doc} {step}"
        );
        let selected = json!({"project_id":c.pid,"run_id":rid,"mode":"selected","result_key":key,"artifact_id":step["artifact_id"],"indices":step["indices"]});
        let subset = c.session.execute(TraceEvidence, &selected, |_| {})?.value;
        assert_eq!(subset["row_count"], step["selected"]);
    }
    let missing = c
        .session
        .execute(TraceEvidence, &forward("absent"), |_| {})?
        .value;
    assert_eq!(missing["in_scope"], false);
    c.session.execute(UpdateCorpusDocument,&json!({"project_id":c.pid,"document":{"doc_id":doc_id,"title":"different","raw_text":"different text"}}),|_|{})?;
    c.open()?;
    let after = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    assert_eq!(before, after);
    Ok(())
}

#[test]
fn document_changes_track_real_winners_rules_and_effective_year_per_branch() -> Result<()> {
    let mut c = Case::new()?;
    for (title, year) in [
        ("Duplicate", 2007),
        ("Duplicate", 2007),
        ("Excluded", 1988),
        ("Tail", 2011),
    ] {
        c.session.execute(UpdateCorpusDocument,&json!({"project_id":c.pid,"document":{
            "title":title,"raw_text":"orbital experiment","year":1999,"extra_metadata":{"observed":year}
        }}),|_|{})?;
    }
    c.open()?;
    let docs =
        c.ws.corpus
            .iter()
            .map(|d| field(d, "doc_id").to_owned())
            .collect::<Vec<_>>();
    assert_eq!(docs.len(), 4);
    let input = c.node("corpus_input", json!({}));
    let norm = c.node(
        "normalize_metadata",
        json!({"year_source_field":"extra_metadata.observed"}),
    );
    let dedup = c.node(
        "deduplicate_documents",
        json!({"dedupe_keys_text":"title","strategy":"keep_last"}),
    );
    let filtered = c.node(
        "filter_by_metadata",
        json!({"field":"year","operator":"gte","values_text":"2000"}),
    );
    let sample = c.node(
        "sample_corpus",
        json!({"sample_mode":"first","sample_size":1}),
    );
    let token = c.node("tokenize", json!({}));
    let years = c.node("term_year_analysis", json!({}));
    for (from, to) in [
        (&input, &norm),
        (&norm, &dedup),
        (&dedup, &filtered),
        (&filtered, &sample),
        (&sample, &token),
    ] {
        let port = c.g.node(from).unwrap().outputs[0].port_id.clone();
        c.edge(from, &port, to, "corpus_in")?;
    }
    c.edge(&token, "token_corpus", &years, "token_corpus_in")?;
    for _ in 0..2 {
        c.run()?;
        c.open()?;
        assert_eq!(c.last()["status"], "completed");
        let pid = c.pid.clone();
        let rid = c.last()["run_id"].clone();
        let trace = |key: &str| json!({"project_id":pid,"run_id":rid,"result_key":key,"index":0});
        let forward =
            |id: &str| json!({"project_id":pid,"run_id":rid,"mode":"downstream","doc_id":id});
        for (node, idx, message) in [
            (&dedup, 0, "重复"),
            (&filtered, 2, "数值"),
            (&sample, 3, "前段"),
        ] {
            let owned = c.record(node)["document_changes"].clone();
            let info = &owned;
            assert_eq!(info["row_count"], 1, "{node} {info}");
            let key = field(info, "key");
            assert!(key.starts_with("document_changes"));
            assert!(c.stored(key).is_err(), "no default output");
            let e = c.session.execute(TraceEvidence, &trace(key), |_| {})?.value;
            let row = &e["rows"][0];
            assert_eq!(row["doc_id"], docs[idx], "{e}");
            assert!(field(row, "scope_reason").contains(message), "{e}");
            if node == &dedup {
                assert_eq!(row["retained_doc_id"], docs[1]);
            }
            if node == &filtered {
                assert_eq!(row["criterion"], 1);
                assert_eq!(row["field"], "year");
            }
            let e = c
                .session
                .execute(TraceEvidence, &forward(&docs[idx]), |_| {})?
                .value;
            let s = rows(&e["steps"]).iter().find(|s| s["key"] == key).unwrap();
            assert_eq!(s["selected"], 1);
            assert!(field(s, "reason").contains(message), "{s}");
        }
        assert_eq!(c.stored("filtered_documents")?[0]["year"], 2007);
        assert_eq!(c.stored("term_year_table")?[0]["year"], 2007);
        let proof = c
            .session
            .execute(TraceEvidence, &trace("term_year_table"), |_| {})?
            .value;
        assert_eq!(proof["rows"][0]["doc_id"], docs[1], "{proof}");
        let e = c
            .session
            .execute(TraceEvidence, &forward(&docs[1]), |_| {})?
            .value;
        assert_eq!(e["year"], 1999, "original preserved");
        let s = rows(&e["steps"])
            .iter()
            .find(|s| s["key"] == "term_year_table")
            .unwrap();
        assert!(rows(&s["indices"]).contains(&json!(0)), "{s}");
    }
    Ok(())
}

#[test]
fn document_fields_are_branch_specific_readable_with_no_tokens_and_keep_empty_schema() -> Result<()>
{
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let input = c.node("corpus_input", json!({}));
    let split = c.node(
        "split_corpus",
        json!({"split_strategy":"ordered","splits_text":"train:2\ntest:1"}),
    );
    c.edge(&input, "corpus", &split, "corpus_in")?;
    let tag = c.node(
        "select_partition",
        json!({"mode":"annotate","partition_field":"fold"}),
    );
    let none = c.node("select_partition", json!({"labels_text":"unassigned"}));
    for node in [&tag, &none] {
        c.edge(&split, "split_assignment_table", node, "assignment_in")?;
    }
    let full = c.node(
        "document_metadata",
        json!({"fields_text":"fold,institution,year"}),
    );
    let empty = c.node(
        "document_metadata",
        json!({"fields_text":"source_profile,year"}),
    );
    c.edge(&tag, "selected_corpus", &full, "corpus_in")?;
    c.edge(&none, "selected_corpus", &empty, "corpus_in")?;
    let sorted = c.node("sort_rows", json!({"field":"source_profile"}));
    c.wire(&empty, &sorted)?;
    let list = c.node("select_columns", json!({"columns":"doc_id,fold"}));
    c.wire(&full, &list)?;
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    let from = |id: &str| {
        rows(&c.last()["artifacts"])
            .iter()
            .find(|a| a["kind"] == "table" && a["node_id"] == id)
            .unwrap()
    };
    let empty_a = from(&empty);
    let full_a = from(&full);
    assert_eq!(empty_a["row_count"], 0);
    assert_eq!(from(&sorted)["row_count"], 0);
    assert_eq!(
        c.ws.artifact_columns(field(empty_a, "artifact_id")),
        ["doc_id", "source_profile", "year"]
    );
    assert_eq!(
        c.ws.artifact_columns(field(full_a, "artifact_id")),
        ["doc_id", "fold", "institution", "year"]
    );
    assert_ne!(full_a["result_key"], empty_a["result_key"]);
    let t = c.stored(field(full_a, "result_key"))?;
    assert_eq!(t.len(), 240);
    assert_eq!(t.iter().filter(|d| d["fold"] == "test").count(), 80);
    assert!(
        c.ws.corpus
            .iter()
            .all(|d| d.get("fold").is_none() && d["extra_metadata"].get("fold").is_none())
    );
    assert_eq!(from(&list)["row_count"], 240);
    assert!(
        !rows(&c.last()["node_runs"])
            .iter()
            .any(|n| n["node_type"] == "tokenize")
    );
    let trace = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":from(&list)["result_key"],"index":0});
    let proof = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
    assert_eq!(proof["rows"][0]["doc_id"], t[0]["doc_id"], "{proof}");
    Ok(())
}

#[test]
fn ntrs_fixed_institutions_use_the_archived_members_and_warn_before_an_intersection() -> Result<()>
{
    let mut c = Case::new()?;
    c.pid = "project-open-patents-02".into();
    c.open()?;
    c.g = c.ws.workflow().unwrap().clone();
    let node = |kind: &str| {
        c.g.nodes
            .iter()
            .find(|n| n.node_type == kind)
            .unwrap()
            .node_id
            .clone()
    };
    let sample = node("sample_corpus");
    let cluster = node("document_clustering");
    let metadata = c.node(
        "document_metadata",
        json!({"fields_text":"institution,year"}),
    );
    c.edge(&sample, "sampled_corpus", &metadata, "corpus_in")?;
    let members = c.node("map_members", json!({}));
    c.edge(&cluster, "document_cluster_table", &members, "table_in")?;
    let summary = c.node("group_institutions", json!({}));
    c.edge(&members, "provided_members", &summary, "left_table_in")?;
    c.edge(&metadata, "document_fields", &summary, "right_table_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "partial", "{:?}", c.last()["errors"]);
    let docs = c.stored("document_fields")?;
    assert_eq!(docs.len(), 180);
    let labels = c.stored("provided_members")?;
    assert_eq!(labels.len(), 179);
    assert!(docs.iter().any(|d| d["doc_id"] == "NTRS-19780005931"));
    assert!(labels.iter().all(|d| d["object_id"] != "NTRS-19780005931"));
    assert!(c.stored("institution_members").is_err());
    c.g.node_mut(&summary).unwrap().config["match_policy"] = "intersection".into();
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    let trace = &c.last()["execution_plan"]["operations"][format!("@{summary}")]["details"];
    assert_eq!(trace["unused_metadata"], 1, "{trace}");
    assert_eq!(trace["eligible"], 179);
    assert_eq!(trace["model_fits"], 0);
    assert_eq!(c.stored("provided_members")?, labels);
    let stats = c.stored("institution_members")?;
    let mut credits = std::collections::BTreeMap::<String, f64>::new();
    let mut totals = 0;
    for v in &stats {
        let org = field(v, "institution");
        let key = field(v, "group_id");
        let mut ids = std::collections::HashSet::new();
        for d in &docs {
            if field(d, "institution") == org
                && labels
                    .iter()
                    .any(|r| r["object_id"] == d["doc_id"] && r["group_id"] == key)
            {
                ids.insert(field(d, "doc_id"));
            }
        }
        assert_eq!(v["document_count"], ids.len());
        assert_eq!(v["credited_documents"], ids.len() as f64);
        *credits.entry(org.into()).or_default() += v["institution_share"].as_f64().unwrap();
        totals += ids.len();
    }
    assert_eq!(totals, 179);
    assert!(credits.values().all(|s| (s - 1.).abs() < 1e-12));
    let p = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"institution_members","index":0,"limit":50});
    let trace = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(trace["documents"], stats[0]["document_count"]);
    assert_eq!(
        trace["row_count"],
        stats[0]["document_count"].as_u64().unwrap() * 2
    );
    let first = field(&stats[0], "institution");
    let observed = rows(&trace["rows"])
        .iter()
        .map(|r| field(r, "doc_id"))
        .collect::<std::collections::HashSet<_>>();
    assert!(observed.iter().all(|id| {
        docs.iter()
            .any(|d| field(d, "doc_id") == *id && field(d, "institution") == first)
    }));
    assert_eq!(stats[0]["document_count"], observed.len());
    eprintln!(
        "{} fixed group cells from {} institutions",
        stats.len(),
        credits.len()
    );
    Ok(())
}

fn owning_key(c: &Case, id: &str, base: &str) -> String {
    let a = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["node_id"] == id && field(a, "result_key").starts_with(base))
        .unwrap_or_else(|| panic!("no {base} for {id}: {:?}", c.last()["errors"]));
    field(a, "result_key").into()
}

#[test]
fn explicit_sets_precede_the_frozen_request_and_follow_the_right_token_path() -> Result<()> {
    let mut c = Case::new()?;
    for (title, raw) in [
        ("first", "solar thermal wind solar"),
        ("second", "wind wind solar"),
    ] {
        c.session.execute(
            UpdateCorpusDocument,
            &json!({"project_id":c.pid,"document":{"title":title,"raw_text":raw,"year":2000}}),
            |_| {},
        )?;
    }
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let mut routes = Vec::new();
    for value in ["SOLAR", "wind"] {
        let src = c.node(
            "table_input",
            json!({"table_text":format!("label\nsolar_thermal\n{value}\n{value}")}),
        );
        let dict = c.node("term_set", json!({"case_sensitive":false,"field":"label"}));
        c.wire(&src, &dict)?;
        let token = c.node("tokenize", json!({}));
        c.edge(&root, "corpus", &token, "corpus_in")?;
        let focus = c.node(
            "focus_terms",
            json!({"term_source":"term_set","on_empty":"empty","max_terms":0}),
        );
        c.edge(&token, "token_corpus", &focus, "token_corpus_in")?;
        c.edge(&dict, "term_set_rows", &focus, "term_table_in")?;
        let freq = c.node("frequency_statistics", json!({}));
        c.edge(&focus, "focused_token_corpus", &freq, "token_corpus_in")?;
        routes.push((src, dict, focus, freq));
    }
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    let rid = c.last()["run_id"].clone();
    let mut keys = Vec::new();
    for ((_, dict, focus, freq), term) in routes.iter().zip(["solar", "wind"]) {
        let key = owning_key(&c, freq, "frequency_table");
        let set = owning_key(&c, dict, "term_set_rows");
        let counted = c.stored(&key)?;
        assert_eq!(counted.len(), 1, "{counted:?}");
        assert_eq!(counted[0]["term"], term);
        assert_eq!(counted[0]["tf"], 3);
        assert_eq!(c.stored(&set)?[1]["source_count"], 2);
        assert_eq!(
            c.last()["execution_plan"]["count_inputs"][&key]["candidates"],
            set
        );
        let summary = c.stored(&owning_key(&c, focus, "focus_term_summary"))?;
        assert_eq!(summary[0]["tokens_after"], 3);
        keys.push(key);
    }
    assert_ne!(keys[0], keys[1]);
    c.g.node_mut(&routes[0].0).unwrap().config["table_text"] = "label\nthermal".into();
    c.run()?;
    assert_eq!(c.stored(&keys[0])?[0]["term"], "thermal");
    assert_eq!(c.stored(&keys[1])?[0]["term"], "wind");
    let replay = c.replay_request(rid.as_str().unwrap())?;
    for (key, expected) in keys.iter().zip(["solar", "wind"]) {
        assert_eq!(replay.view(key, 1)?.1[0]["term"], expected);
    }
    for key in keys {
        let p = json!({"project_id":c.pid,"run_id":rid,"result_key":key,"index":0});
        let got = c.session.execute(TraceEvidence, &p, |_| {})?.value;
        assert_eq!(got["documents"], 2, "{got}");
        assert_eq!(got["occurrences"], 3);
    }
    Ok(())
}

#[test]
fn history_keys_select_documents_even_when_the_history_source_is_reordered() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let metadata = c.node("document_metadata", json!({"fields_text":"year"}));
    c.edge(&root, "corpus", &metadata, "corpus_in")?;
    c.run()?;
    let a = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "document_fields")
        .unwrap();
    let selected = json!({"artifact_id":a["artifact_id"],"history_rows":format!("{}|8,2,1",field(a,"artifact_id"))});
    let docs = c.stored("document_fields")?;
    c.g = Workflow::default();
    let root = c.node("corpus_input", json!({}));
    let src = c.node("table_input", selected);
    let rename = c.node("select_columns", json!({"columns":"doc_id=key"}));
    c.wire(&src, &rename)?;
    let take = c.node("select_documents", json!({"id_field":"key"}));
    c.edge(&root, "corpus", &take, "corpus_in")?;
    c.edge(&rename, "selected_rows", &take, "table_in")?;
    let fields = c.node("document_metadata", json!({"fields_text":"year"}));
    c.edge(&take, "selected_documents", &fields, "corpus_in")?;
    let token = c.node("tokenize", json!({}));
    c.edge(&take, "selected_documents", &token, "corpus_in")?;
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&token, "token_corpus", &freq, "token_corpus_in")?;
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    let kept = c.stored("document_fields")?;
    assert_eq!(
        kept,
        vec![docs[0].clone(), docs[1].clone(), docs[7].clone()]
    );
    assert_eq!(c.stored("filtered_documents")?.len(), 3);
    assert_eq!(c.record(&take)["document_changes"]["row_count"], 237);
    assert_eq!(c.stored("selected_rows")?[0]["key"], docs[7]["doc_id"]);
    let replay = c.replay_request(field(c.last(), "run_id"))?;
    assert_eq!(replay.view("document_fields", 3)?.1, kept);
    c.g.node_mut(&take).unwrap().config["selection_mode"] = "exclude".into();
    c.run()?;
    let kept = c.stored("document_fields")?;
    assert_eq!(kept.len(), 237);
    assert!(!kept.contains(&docs[0]));
    let dest = textflow_core::workflow::Target::new(c.g.node(&take).unwrap(), "selected_documents");
    let p = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[dest]});
    c.ws = c
        .session
        .execute(RunWorkflow, &p, |_| {})?
        .workspace
        .unwrap();
    assert_eq!(
        c.last()["target_scope"]["outputs"][0]["result_key"],
        "text_documents"
    );
    assert_eq!(c.stored("text_documents")?.len(), 237);
    assert!(
        !rows(&c.last()["node_runs"])
            .iter()
            .any(|n| n["node_type"] == "tokenize")
    );
    Ok(())
}

#[test]
fn explicit_keyword_projections_are_respected_even_with_conflicting_saved_switches() -> Result<()> {
    let mut c = Case::new()?;
    for text in [
        "solar solar earth",
        "thermal wind",
        "heat exchange",
        "wind solar",
    ] {
        c.session.execute(
            UpdateCorpusDocument,
            &json!({"project_id":c.pid,"document":{"title":text,"raw_text":text}}),
            |_| {},
        )?;
    }
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let token = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &token, "corpus_in")?;
    let kw = c.node(
        "keyword_extraction",
        json!({"keyword_method":"tfidf","top_k_per_doc":2,"top_k_project":1}),
    );
    c.edge(&token, "token_corpus", &kw, "token_corpus_in")?;
    let mut cases = vec![];
    for port in ["document_keyword_rows", "project_keyword_rows"] {
        let focus = c.node(
            "focus_terms",
            json!({"project_keywords_only":port=="document_keyword_rows","max_terms":0}),
        );
        c.edge(&token, "token_corpus", &focus, "token_corpus_in")?;
        c.edge(&kw, port, &focus, "term_table_in")?;
        let freq = c.node("frequency_statistics", json!({}));
        c.edge(&focus, "focused_token_corpus", &freq, "token_corpus_in")?;
        cases.push((port, focus, freq));
    }
    c.ws.inspect_workflow(&c.g)
        .map_err(|e| anyhow::anyhow!(e.message))?;
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    for (port, focus, freq) in cases {
        let table = c.stored(port)?;
        let s = &c.stored(&owning_key(&c, &focus, "focus_term_summary"))?[0];
        assert_eq!(s["candidate_row_count"], table.len());
        let counts = owning_key(&c, &freq, "frequency_table");
        assert_eq!(
            c.last()["execution_plan"]["count_inputs"][&counts]["candidates"],
            port
        );
        let f = c.stored(&counts)?;
        if port == "document_keyword_rows" {
            assert!(f.len() > 1);
        } else {
            assert_eq!(f.len(), 1);
        }
        let p =
            json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":counts,"index":0});
        let trace = c.session.execute(TraceEvidence, &p, |_| {})?.value;
        assert_eq!(trace["documents"], f[0]["df"]);
        assert_eq!(trace["occurrences"], f[0]["tf"]);
    }
    Ok(())
}

#[test]
fn explicit_empty_term_set_is_closed_unless_pass_through_was_requested() -> Result<()> {
    let mut c = Case::new()?;
    c.session.execute(
        UpdateCorpusDocument,
        &json!({"project_id":c.pid,"document":{"title":"energy","raw_text":"solar wind"}}),
        |_| {},
    )?;
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let token = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &token, "corpus_in")?;
    let src = c.node("table_input", json!({"table_text":"word,n\n,1\n,2"}));
    let terms = c.node("term_set", json!({"field":"word"}));
    c.wire(&src, &terms)?;
    let focus = c.node("focus_terms", json!({}));
    c.edge(&terms, "term_set_rows", &focus, "term_table_in")?;
    c.edge(&token, "token_corpus", &focus, "token_corpus_in")?;
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&focus, "focused_token_corpus", &freq, "token_corpus_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "completed");
    assert!(c.stored("frequency_table")?.is_empty());
    c.g.node_mut(&focus).unwrap().config["on_empty"] = "pass_through".into();
    c.run()?;
    assert_eq!(c.stored("frequency_table")?.len(), 2);
    let invalid = c.node("table_input", json!({"table_text":"id\nunknown"}));
    let select = c.node("select_documents", json!({"id_field":"id"}));
    c.edge(&root, "corpus", &select, "corpus_in")?;
    c.edge(&invalid, "source_rows", &select, "table_in")?;
    let meta = c.node("document_metadata", json!({}));
    c.edge(&select, "selected_documents", &meta, "corpus_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "partial", "{:?}", c.last()["errors"]);
    assert_eq!(c.record(&select)["status"], "failed");
    assert_eq!(c.record(&meta)["status"], "blocked");
    assert_eq!(c.stored("frequency_table")?.len(), 2);
    Ok(())
}

#[test]
fn promote_reuses_only_selected_keys_and_terms_and_leaves_ambiguous_inputs_open() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let token = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &token, "corpus_in")?;
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&token, "token_corpus", &freq, "token_corpus_in")?;
    let fields = c.node("document_metadata", json!({"fields_text":"year"}));
    c.edge(&root, "corpus", &fields, "corpus_in")?;
    c.run()?;
    let source = |key: &str| -> String {
        let a = rows(&c.last()["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key)
            .unwrap();
        field(a, "artifact_id").into()
    };
    let document_id = source("document_fields");
    let terms_id = source("frequency_table");
    let original = c.stored("frequency_table")?;
    let docs = c.stored("document_fields")?;
    let draft = Workflow::default();
    let single = draft.branch_from_artifact(
        &c.ws,
        &document_id,
        Some(&[5]),
        "table_input",
        Default::default(),
    )?;
    assert_eq!(single.mapping, single.source);
    assert_eq!(single.output, single.source);
    assert_eq!(single.draft.nodes.len(), 1);
    assert!(
        draft
            .branch_from_artifact(
                &c.ws,
                &terms_id,
                Some(&[6, 6]),
                "term_set",
                Default::default()
            )
            .is_err()
    );
    assert!(
        draft
            .branch_from_artifact(&c.ws, &terms_id, None, "save_html", Default::default())
            .is_err()
    );
    c.g = draft;
    let root = c.node("corpus_input", json!({}));
    let edit = c.g.branch_from_artifact(
        &c.ws,
        &document_id,
        Some(&[5]),
        "select_documents",
        Default::default(),
    )?;
    assert!(
        edit.draft
            .edges
            .iter()
            .any(|e| e.from_node == root && e.to_node == edit.output && e.reason().is_some())
    );
    c.g = edit.draft;
    let fields = c.node("document_metadata", json!({"fields_text":"year"}));
    c.edge(&edit.output, "selected_documents", &fields, "corpus_in")?;
    c.run()?;
    assert_eq!(c.stored("document_fields")?, [docs[5].clone()]);
    c.g = Workflow::default();
    let root = c.node("corpus_input", json!({}));
    let tokens = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &tokens, "corpus_in")?;
    let unique = c.g.branch_from_artifact(
        &c.ws,
        &terms_id,
        Some(&[6, 2]),
        "term_set",
        Default::default(),
    )?;
    assert!(
        unique
            .draft
            .edges
            .iter()
            .any(|e| e.from_node == tokens && e.to_node == unique.output && e.reason().is_some())
    );
    let second = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &second, "corpus_in")?;
    let unresolved = c.g.branch_from_artifact(
        &c.ws,
        &terms_id,
        Some(&[6, 2]),
        "term_set",
        Default::default(),
    )?;
    assert!(
        !unresolved
            .draft
            .edges
            .iter()
            .any(|e| e.to_node == unresolved.output && e.to_port == "token_corpus_in")
    );
    assert!(unresolved.guidance.contains("Ctrl+K"));
    c.g = unique.draft;
    c.g.node_mut(&unique.mapping).unwrap().config["field"] = "term".into();
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(
        &unique.output,
        "focused_token_corpus",
        &freq,
        "token_corpus_in",
    )?;
    c.run()?;
    c.open()?;
    let filtered = c.stored("frequency_table")?;
    assert_eq!(filtered.len(), 2);
    let count = original[2]["tf"].as_u64().unwrap() + original[6]["tf"].as_u64().unwrap();
    for (row, i) in filtered.iter().zip([2, 6]) {
        for key in ["term", "tf", "df", "documents_in_scope", "coverage_ratio"] {
            assert_eq!(row[key], original[i][key], "{key}");
        }
        // Recomputing after focus changes this denominator; taking a subset
        // for a figure or a CSV alone would keep the original share.
        assert_eq!(row["retained_tokens"], count);
        assert!(row["ratio"].as_f64() > original[i]["ratio"].as_f64());
    }
    assert!(
        (filtered
            .iter()
            .map(|r| r["ratio"].as_f64().unwrap())
            .sum::<f64>()
            - 1.)
            .abs()
            < 1e-12
    );
    assert_eq!(c.stored("term_set_rows")?[0]["term"], original[6]["term"]);
    Ok(())
}

#[test]
fn ntrs_three_weights_two_group_counts_share_each_matrix_and_publish_its_neighbors() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let input = c.node("corpus_input", json!({}));
    let tok = c.node("tokenize", json!({}));
    c.edge(&input, "corpus", &tok, "corpus_in")?;
    let filter = c.node("filter_terms", json!({"min_token_length":2}));
    c.edge(&tok, "token_corpus", &filter, "token_corpus_in")?;
    let td = c.node("term_document_analysis", json!({}));
    c.edge(&filter, "filtered_token_corpus", &td, "token_corpus_in")?;
    let control = c.node(
        "document_clustering",
        json!({"document_cluster_k":3,"document_weight":"tfidf","document_iterations":30}),
    );
    c.edge(
        &filter,
        "filtered_token_corpus",
        &control,
        "token_corpus_in",
    )?;
    let eval=c.node("cluster_evaluation",json!({"stability_runs":2,"evaluation_seed":42,"evaluation_distance":"euclidean","evaluation_space":"tfidf","silhouette_samples":0}));
    c.edge(
        &control,
        "document_cluster_table",
        &eval,
        "document_cluster_table_in",
    )?;
    let mut objects = Vec::new();
    for weight in ["tfidf", "binary", "sqrt"] {
        let matrix = c.node(
            "term_matrix",
            json!({"weighting":weight,"order_field":"document_order"}),
        );
        c.wire(&td, &matrix)?;
        let mut variants = Vec::new();
        for (method, k) in ["spherical_kmeans", "cosine_kmedoids"]
            .into_iter()
            .flat_map(|m| [3, 5].map(|k| (m, k)))
        {
            let group = c.node(
                "matrix_clusters",
                json!({"groups":k,"document_iterations":30,"cluster_method":method}),
            );
            c.wire(&matrix, &group)?;
            let stats = c.node(
                "matrix_evaluation",
                json!({"evaluation_distance":"euclidean"}),
            );
            c.edge(&matrix, "term_space", &stats, "left_table_in")?;
            c.edge(&group, "matrix_members", &stats, "right_table_in")?;
            let trial = c.node(
                "matrix_stability",
                json!({"evaluation_seed":42,"stability_runs":2}),
            );
            c.edge(&matrix, "term_space", &trial, "left_table_in")?;
            c.edge(&group, "matrix_members", &trial, "right_table_in")?;
            variants.push((group, stats, k, trial, method));
        }
        let neighbors = c.node(
            "matrix_neighbors",
            json!({"neighbor_mode":"mutual","neighbors":3,"min_cosine":0.01}),
        );
        c.wire(&matrix, &neighbors)?;
        let edges = c.node(
            "edge_graph",
            json!({"direction":"undirected","weight_field":"similarity"}),
        );
        c.wire(&neighbors, &edges)?;
        objects.push((weight, matrix, variants, neighbors, edges));
    }
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    let direct = c.stored("clustering_result")?;
    let stored = c.stored("cluster_evaluation_table")?;
    assert_eq!(direct.len(), 240);
    assert_eq!(stored[0]["silhouette_score"], 0.005212);
    assert_eq!(stored[0]["stability_ari"], 0.043410);
    let mut unique = std::collections::BTreeSet::<String>::new();
    for (weight, matrix, variants, neighbors, edges) in &objects {
        let matrix_key = owning_key(&c, matrix, "term_space");
        let table = c.stored(&matrix_key)?;
        assert_eq!(table.len(), 240);
        let first = &table[0];
        assert!(
            direct
                .iter()
                .zip(&table)
                .all(|(x, y)| x["doc_id"] == y["object_id"])
        );
        assert_eq!(first["weighting"], *weight);
        assert_eq!(first["dimensions"], 838);
        assert!(unique.insert(field(first, "space_id").into()));
        for (group, stats, k, trial, method) in variants {
            let members = c.stored(&owning_key(&c, group, "matrix_members"))?;
            let values = c.stored(&owning_key(&c, stats, "matrix_metrics"))?;
            assert_eq!(members.len(), table.len());
            assert!(
                members.iter().zip(&table).all(
                    |(m, v)| m["object_id"] == v["object_id"] && m["space_id"] == v["space_id"]
                )
            );
            assert_eq!(values[0]["cluster_count"], *k);
            assert_eq!(values[0]["evaluation_dimensions"], first["dimensions"]);
            assert_eq!(values[0]["space_id"], first["space_id"]);
            let trials = c.stored(&owning_key(&c, trial, "partition_trials"))?;
            assert_eq!(trials.len(), 2);
            assert_eq!(trials[0]["seed"], 42);
            assert_eq!(trials[1]["seed"], 43);
            assert!(trials.iter().all(|r| r["algorithm"] == *method
                && r["requested_k"] == *k
                && r["space_id"] == first["space_id"]));
            for row in &trials {
                let first = row["first_row"].as_u64().context("seeded starting row")? as usize;
                assert_eq!(row["first_object"], table[first - 1]["object_id"]);
            }
            let ari=c.last()["execution_plan"]["operations"][format!("@{trial}")]["details"]["stability_ari"].as_f64().context("mean of the two trials")?;
            let silhouette = values[0]["silhouette_score"].as_f64().unwrap();
            if *method == "spherical_kmeans" {
                let (s, a) = match (*weight, *k) {
                    ("tfidf", 3) => (0.005212, 0.043410),
                    ("tfidf", 5) => (0.006168, 0.098599),
                    ("binary", 3) => (0.040356, 0.799576),
                    ("binary", 5) => (0.029030, 0.520633),
                    ("sqrt", 3) => (0.006354, 0.011017),
                    ("sqrt", 5) => (0.012583, 0.302056),
                    _ => unreachable!(),
                };
                assert!((silhouette - s).abs() <= 1e-6);
                assert!((ari - a).abs() <= 1e-6, "{weight} k={k} {ari} vs {a}");
                if *weight == "tfidf" && *k == 3 {
                    for (i, x) in direct.iter().enumerate() {
                        for (j, y) in direct.iter().enumerate() {
                            assert_eq!(
                                x["cluster_id"] == y["cluster_id"],
                                members[i]["group_id"] == members[j]["group_id"]
                            );
                        }
                    }
                }
            } else {
                for item in &members {
                    let rep = members
                        .iter()
                        .find(|other| other["object_id"] == item["medoid_id"])
                        .context("representative must be an input object")?;
                    assert_eq!(item["group_id"], rep["group_id"]);
                    assert!(item["distance_to_centroid"].is_null());
                }
            }
        }
        let pairs_key = owning_key(&c, neighbors, "neighbor_pairs");
        let pairs = c.stored(&pairs_key)?;
        let net = c.stored(&owning_key(&c, edges, "relation_edges"))?;
        assert_eq!(
            pairs.len(),
            match *weight {
                "tfidf" => 202,
                "binary" => 174,
                "sqrt" => 190,
                _ => unreachable!(),
            }
        );
        assert_eq!(pairs.len(), net.len());
        let mut found = std::collections::BTreeSet::new();
        for row in &pairs {
            let a = field(row, "source");
            let b = field(row, "target");
            assert!(a < b && found.insert((a, b)));
            assert_eq!(row["space_id"], first["space_id"]);
            for key in ["neighbor_rank", "reverse_rank"] {
                assert!((1..=3).contains(&row[key].as_u64().unwrap()));
            }
            assert!(net.iter().any(|r| r["source"] == a
                && r["target"] == b
                && r["weight"] == row["similarity"]
                && r["directed"] == false));
        }
        let trace=c.session.execute(TraceEvidence,&json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":pairs_key,"index":0}),|_|{})?.value;
        let step = rows(&trace["steps"])
            .iter()
            .find(|s| s["key"] == matrix_key)
            .context("both matrix rows")?;
        assert_eq!(rows(&step["examples"]).len(), 2);
    }
    let previous = c.last()["run_id"].clone();
    let (_, matrix, _, nn, edges) = &objects[0];
    let n = c.g.node_mut(edges).unwrap();
    n.config["direction"] = "directed".into();
    assert!(c.ws.inspect_workflow(&c.g).is_err());
    c.g.node_mut(edges).unwrap().config["direction"] = "undirected".into();
    c.g.node_mut(nn).unwrap().config["neighbors"] = 4.into();
    c.run()?;
    assert_eq!(c.record(matrix)["reuse_source"], previous);
    assert_ne!(c.record(nn)["reuse_source"], previous);
    assert_eq!(c.record(&objects[1].3)["reuse_source"], previous);
    Ok(())
}

#[test]
fn ntrs_correlation_recipe_reuses_observations_and_keeps_paired_evidence() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let recipe = textflow_core::workflow::RECIPES
        .iter()
        .find(|r| r.key == "correlations")
        .unwrap();
    let (g, component) = Workflow::default().insert_recipe(&c.ws, recipe, Default::default())?;
    c.g = g;
    let heat =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "heatmap_chart")
            .unwrap()
            .node_id
            .clone();
    let pairs =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "correlate_columns")
            .unwrap()
            .node_id
            .clone();
    let svg = c.node("save_svg", json!({}));
    c.edge(&heat, "heatmap_plot", &svg, "render_in")?;
    c.run()?;
    assert_eq!(
        c.last()["status"],
        "completed",
        "{:?}",
        c.last()["node_runs"]
    );
    let first = c.last()["run_id"].clone();
    let size = c.ws.current_project.as_ref().unwrap().result_counts["frequency_table"];
    // Independent validation by the sum-of-products formula on integer
    // counts and doubled ranks. No sorting or production helpers here.
    let counts = c.stored("frequency_table")?;
    let reference = |rank: bool| {
        let column = |name: &str| {
            let xs = counts
                .iter()
                .map(|r| r[name].as_i64().unwrap())
                .collect::<Vec<_>>();
            xs.iter()
                .map(|value| {
                    if rank {
                        xs.iter()
                            .map(|x| i64::from(x < value) + i64::from(x <= value))
                            .sum::<i64>()
                            + 1
                    } else {
                        *value
                    }
                })
                .map(i128::from)
                .collect::<Vec<_>>()
        };
        let x = column("tf");
        let y = column("df");
        let cross = |u: &[i128], v: &[i128]| {
            (u.len() as i128 * u.iter().zip(v).map(|(a, b)| a * b).sum::<i128>()
                - u.iter().sum::<i128>() * v.iter().sum::<i128>()) as f64
        };
        cross(&x, &y) / (cross(&x, &x) * cross(&y, &y)).sqrt()
    };
    let stats = c.stored("correlation_table")?;
    let figure = c.stored("heatmap_plot")?;
    assert!(size > 100);
    assert_eq!(stats.len(), 16);
    assert!(
        stats
            .iter()
            .all(|r| r["paired_n"] == size && r["pair_status"] == "已计算")
    );
    assert_eq!(figure.len(), 16);
    let index = figure
        .iter()
        .position(|r| r["series"] == "tf" && r["label"] == "df")
        .unwrap();
    let cell = &figure[index];
    assert_eq!(cell["weight"], size as f64);
    assert_eq!(cell["y"], stats[1]["coefficient"]);
    let spearman = cell["y"].as_f64().unwrap();
    assert!((0.5..=1.).contains(&spearman));
    assert!((spearman - reference(true)).abs() < 1e-13);
    let r=c.session.execute(TraceEvidence,&json!({"project_id":c.pid,"run_id":first,"result_key":"heatmap_plot","mode":"upstream","index":index}),|_|{})?.value;
    let steps = rows(&r["steps"]);
    assert!(
        steps
            .iter()
            .any(|s| s["key"] == "correlation_table" && s["selected"] == 1),
        "{steps:?}"
    );
    assert_eq!(steps.len(), 1);
    let evidence_start = std::time::Instant::now();
    let proof = c
        .session
        .execute(
            TraceEvidence,
            &json!({"project_id":c.pid,"run_id":first,"result_key":"heatmap_plot","index":index}),
            |_| {},
        )?
        .value;
    eprintln!(
        "NTRS evidence for {size} terms, {} contributions/{} hits in {:?}",
        proof["row_count"],
        proof["occurrences"],
        evidence_start.elapsed()
    );
    assert_eq!(
        proof["occurrences"],
        counts
            .iter()
            .map(|r| r["tf"].as_u64().unwrap())
            .sum::<u64>()
    );
    assert_eq!(
        proof["row_count"],
        counts
            .iter()
            .map(|r| r["df"].as_u64().unwrap())
            .sum::<u64>()
    );
    let steps = rows(&proof["steps"]);
    assert!(
        steps
            .iter()
            .any(|s| s["key"] == "correlation_table" && s["selected"] == 1),
        "{steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|s| s["key"] == "frequency_table" && s["selected"] == size),
        "{steps:?}"
    );
    let dir = &c
        .ws
        .recent_projects
        .iter()
        .find(|pr| pr.id == c.pid)
        .unwrap()
        .path;
    let p = c.ws.current_project.as_ref().unwrap();
    let vector = std::fs::read_to_string(dir.join(p.results["report_files"][0].as_str().unwrap()))?;
    assert!(
        vector.contains(&format!("(n={size})"))
            && vector.contains("−1 至 1")
            && vector.contains("Spearman")
    );
    assert!(vector.contains(&format!("16 项 · n={size}")));
    let a = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "correlation_table")
        .unwrap();
    let promoted = Workflow::default().branch_from_artifact(
        &c.ws,
        field(a, "artifact_id"),
        None,
        "heatmap_chart",
        Default::default(),
    )?;
    let chart = promoted.draft.node(&promoted.output).unwrap();
    assert_eq!(chart.config["pair_count_field"], "paired_n");
    assert_eq!(chart.config["plot_mode"], "correlation");
    assert!(promoted.guidance.contains("配对数"));
    c.g.ungroup(&component.id)?;
    c.g.node_mut(&pairs).unwrap().config["correlation_method"] = "pearson".into();
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["execution_plan"]["analysis_reuse_source"], first);
    let pearson = c.stored("correlation_table")?[1]["coefficient"]
        .as_f64()
        .unwrap();
    eprintln!("NTRS term tf vs df over {size} terms: Spearman {spearman:.9} Pearson {pearson:.9}");
    assert!((pearson - reference(false)).abs() < 1e-13);
    assert!((pearson - spearman).abs() > 0.001 && pearson.abs() <= 1.);
    let second = c.last()["run_id"].clone();
    // Reopening the project discards the in-process analysis cache. A style
    // edit must still be able to reuse the intact on-disk coefficient table.
    let before = c.stored("correlation_table")?;
    c.g.node_mut(&heat).unwrap().config["palette"] = json!("ink");
    c.run()?;
    assert_eq!(
        c.record(&pairs)["reuse_source"],
        second,
        "{:?}",
        c.record(&pairs)
    );
    assert_eq!(c.record(&heat)["reuse_source"], second);
    let op = &c.last()["execution_plan"]["operations"][format!("@{heat}")]["details"];
    assert_eq!(op["checkpoint_decision"], "restyled");
    let after = c.stored("heatmap_plot")?;
    let spec: Value = serde_json::from_str(after[0]["view_spec"].as_str().unwrap())?;
    assert_eq!(spec["palette"], "ink");
    assert_eq!(after[index]["y"].as_f64(), Some(pearson));
    assert_eq!(before, c.stored("correlation_table")?);
    Ok(())
}
