//! Verify the saved run and actual exported files before advancing a lesson.
//! The UI draft alone cannot prove that a parameter was used by a run.
use super::*;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use textflow_core::workflow::Workflow;

const FORMATS: [&str; 4] = ["csv", "xlsx", "png", "html"];
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Formats {
    run: String,
    written: [bool; 4],
}
impl Formats {
    pub(super) fn observe(&mut self, receipt: &Value, run: &str) -> bool {
        if run.is_empty() || receipt["run_id"] != run {
            return false;
        }
        if self.run != run {
            self.run = run.to_owned();
            self.written.fill(false);
        }
        for (flag, format) in self.written.iter_mut().zip(FORMATS) {
            if rows(&receipt["files"])
                .iter()
                .any(|file| file["format"] == format && !field(file, "path").is_empty())
                && !rows(&receipt["missing_formats"])
                    .iter()
                    .any(|f| f == format)
            {
                *flag = true;
            }
        }
        self.written.iter().all(|v| *v)
    }
    pub(super) fn missing(&self, run: &str) -> String {
        FORMATS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.run != run || !self.written[*i])
            .map(|(_, fmt)| fmt.to_uppercase())
            .collect::<Vec<_>>()
            .join("、")
    }
}

fn from_graph(record: &Value, project: &str, graph: &Workflow, documents: usize) -> bool {
    !field(record, "run_id").is_empty()
        && record["project_id"] == project
        && record["workflow_id"] == graph.workflow_id
        && record["status"] == "completed"
        && field(record, "experiment_id").is_empty()
        && record["processed_document_count"] == documents
        && graph
            .snapshot_hash()
            .is_ok_and(|hash| record["workflow_hash"] == hash)
}

fn same_dictionary(first: &Value, current: &Value) -> bool {
    let hash = field(&first["execution_plan"], "dictionary_hash");
    !hash.is_empty()
        && first["dictionary_version"] == current["dictionary_version"]
        && hash == field(&current["execution_plan"], "dictionary_hash")
}

impl Bookmark {
    pub(super) fn check_parameters(&self, s: &Studio, trial: bool) -> Result<()> {
        let graph = &s.graph.draft;
        let (kind, key) = plan::tune_target(self.course);
        let node = graph
            .nodes
            .iter()
            .find(|n| n.node_type == kind)
            .context("请先添加练习中的分析节点")?;
        let param =
            s.ws.definition(kind)
                .and_then(|d| d.parameter(key))
                .context("请检查练习参数")?;
        if !trial {
            ensure!(
                node.config[key] == param.default_value,
                "第一次运行请把「{}」设为 {}。完成后再调整这个值。",
                param.label,
                param.default_value
            );
            return Ok(());
        }
        ensure!(
            plan::status(s, self.course, Step::Tune)?,
            "请先按上一步的提示设置「{}」。",
            param.label
        );
        let baseline = self.baseline(s).context("请先完成「第一次运行」")?;
        let mut original = graph.clone();
        original
            .node_mut(&node.node_id)
            .context("请检查练习工作流")?
            .config[key] = param.default_value.clone();
        ensure!(
            from_graph(baseline, s.pid(), &original, s.ws.corpus.len()),
            "除目标参数外，流程或节点位置也变了。请撤销多余修改，或回到「第一次运行」重新建立对照。"
        );
        Ok(())
    }
    pub(super) fn baseline<'a>(&self, s: &'a Studio) -> Option<&'a Value> {
        if self.first.is_empty() {
            return None;
        }
        s.project()?
            .run_history
            .iter()
            .find(|record| record["run_id"] == self.first)
    }
    pub(super) fn matches_run(&self, s: &Studio, trial: bool) -> bool {
        if self.track != Track::Example
            || s.graph.dirty
            || !lesson::on_file(s, self.course)
            || !s.coach_imported(self.course)
            || plan::example_graph(s, self.course, &self.workflow).is_err()
            || self.check_parameters(s, trial).is_err()
        {
            return false;
        }
        let Some(current) = s.project().and_then(Project::latest) else {
            return false;
        };
        if !from_graph(current, s.pid(), &s.graph.draft, s.ws.corpus.len()) {
            return false;
        }
        if !trial {
            return true;
        }
        self.baseline(s).is_some_and(|first| {
            current["run_id"] != first["run_id"] && same_dictionary(first, current)
        })
    }
    pub(super) fn run_feedback(&self, s: &Studio, trial: bool) -> String {
        if self.matches_run(s, trial) {
            return String::new();
        }
        if let Err(e) = plan::example_graph(s, self.course, &self.workflow)
            .and_then(|_| self.check_parameters(s, trial))
        {
            return e.to_string();
        }
        if trial
            && let (Some(first), Some(current)) =
                (self.baseline(s), s.project().and_then(Project::latest))
            && !same_dictionary(first, current)
        {
            return "两次运行用的词表不同。请从步骤菜单回到「第一次运行」，恢复参数默认值后重新建立对照。".into();
        }
        "已收到运行结果，但无法核对练习数据。请检查导入的 18 篇文档、工作流和结果表。".into()
    }
}
#[cfg(test)]
mod tests {
    use super::{Formats, Result, Workflow, from_graph, json, same_dictionary};
    use textflow_core::workflow::Node;
    #[test]
    fn comparing_runs_requires_the_same_recorded_dictionary() {
        let first = json!({"dictionary_version":"2","execution_plan":{"dictionary_hash":"a"}});
        let mut second = first.clone();
        assert!(same_dictionary(&first, &second));
        second["execution_plan"]["dictionary_hash"] = json!("b");
        assert!(!same_dictionary(&first, &second));
        assert!(!same_dictionary(&json!({}), &json!({})));
    }
    #[test]
    fn another_projects_run_and_a_saved_but_unrun_edit_do_not_count() -> Result<()> {
        let mut graph = Workflow {
            workflow_id: "initial".into(),
            nodes: vec![Node {
                config: json!({"threshold":1}),
                ..Default::default()
            }],
            ..Default::default()
        };
        let run = json!({"run_id":"alpha","project_id":"study","workflow_id":"initial","workflow_hash":graph.snapshot_hash()?,
            "processed_document_count":18,"status":"completed"});
        assert!(from_graph(&run, "study", &graph, 18));
        assert!(!from_graph(&run, "other", &graph, 18));
        assert!(!from_graph(&run, "study", &graph, 17));
        graph.nodes[0].config["threshold"] = json!(3);
        assert!(!from_graph(&run, "study", &graph, 18));
        Ok(())
    }
    #[test]
    fn four_formats_can_be_exported_separately_but_must_belong_to_one_run() {
        let mut written = Formats::default();
        let mut out = json!({"run_id":"a","files":[{"format":"csv","path":"a.csv"},{"format":"html","path":"a.html"}]});
        assert!(!written.observe(&out, "a"));
        out["files"] = json!([{"format":"xlsx","path":"a.xlsx"},{"format":"png","path":"a.png"}]);
        out["missing_formats"] = json!(["png"]);
        assert!(!written.observe(&out, "a"));
        assert_eq!(written.missing("a"), "PNG");
        out["missing_formats"] = json!([]);
        assert!(!written.observe(&out, "b"));
        assert!(written.observe(&out, "a"));
        out["run_id"] = json!("b");
        assert!(!written.observe(&out, "b"));
        assert_eq!(written.missing("b"), "CSV、HTML");
    }
}
