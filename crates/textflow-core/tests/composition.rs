//! Exercise the same project commands as the native graph, including reopen.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::{Workspace, field, rows},
    workflow::Workflow,
};

struct Case {
    _temp: tempfile::TempDir,
    session: Session,
    ws: Box<Workspace>,
    g: Workflow,
    pid: String,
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
    fn run(&mut self) -> Result<()> {
        let patch = self
            .ws
            .current_project
            .as_ref()
            .unwrap()
            .workflow_patch(&self.g);
        self.session.execute(SaveProject, &patch, |_| {})?;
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
    c.run()?;
    c.open()?;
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
