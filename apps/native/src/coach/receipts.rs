//! Verify the saved run and actual exported files before advancing a lesson.
//! The UI draft alone cannot prove that a parameter was used by a run.
use super::*;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use textflow_core::workflow::Workflow;

/// The visible receipt is transient. A saved bookmark can remember a valid
/// comparison even when the user subsequently opens a different pair.
pub(super) struct Comparison {
    project: String,
    first: String,
    latest: String,
    pub(super) example_term: Option<String>,
}

impl Bookmark {
    fn matches_pair(&self, project: &str, run: &str, data: &Value) -> bool {
        self.track == Track::Example
            && !project.is_empty()
            && data["project_id"] == project
            && !self.first.is_empty()
            && !run.is_empty()
            && self.first != run
            && data["left_run_id"] == self.first
            && data["right_run_id"] == run
    }

    pub(super) fn comparison_probe(
        &self,
        project: &str,
        run: &str,
        request: &Value,
    ) -> Option<textflow_core::engine::RowMatch<'static>> {
        (self.course == 2
            && request.get("match_rows").is_none()
            && self.matches_pair(project, run, request))
        .then(readout::keyword_query)
    }

    pub(super) fn observe_comparison(
        &mut self,
        project: &str,
        run: &str,
        receipt: &Value,
    ) -> Option<Comparison> {
        if !self.matches_pair(project, run, receipt) {
            return None;
        }
        self.compared = run.to_owned();
        if let Some(example) = &mut self.keyword_example {
            example.counts = readout::keyword_query().counts(receipt);
        }
        Some(Comparison {
            project: project.to_owned(),
            first: self.first.clone(),
            latest: run.to_owned(),
            example_term: receipt["frequency_comparison"]["example"]["term"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        })
    }

    pub(super) fn compared_run(
        &self,
        project: &str,
        run: &str,
        form: Option<&Form>,
        receipt: Option<&Comparison>,
    ) -> bool {
        !run.is_empty()
            && self.compared == run
            && (!form.is_some_and(|f| f.has_role(FormRole::RunComparison))
                || receipt.is_some_and(|c| {
                    c.project == project && c.first == self.first && c.latest == run
                }))
    }
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Formats {
    run: String,
    table: String,
    format: String,
    row_count: u64,
}
impl Formats {
    // A rebuilt export describes all its tables in 'tables'. A copy of the
    // original output has a separate list per format under 'published'.
    // Never infer table coverage from the active tab, file count or extension.
    pub(super) fn observe(&mut self, receipt: &Value, run: &str, course: usize) -> bool {
        *self = Self::default();
        let target = readout::key(course);
        if run.is_empty()
            || target.is_empty()
            || receipt["run_id"] != run
            || receipt["chart_export"] == true
            || receipt["review_export"] == true
            || (receipt["scope"] == "current" && receipt["current_table"] != target)
        {
            return false;
        }
        for format in ["csv", "xlsx"] {
            let tables = if receipt["from_snapshot"] == true {
                &receipt["tables"]
            } else {
                &receipt["published"][format]
            };
            if let Some(count) = rows(tables)
                .iter()
                .find(|t| t["key"] == target)
                .and_then(|t| t["rows"].as_u64())
                && count > 0
                && rows(&receipt["files"])
                    .iter()
                    .any(|file| file["format"] == format && !field(file, "path").is_empty())
                && !rows(&receipt["missing_formats"])
                    .iter()
                    .any(|f| f == format)
            {
                self.run = run.to_owned();
                self.table = target.to_owned();
                self.format = format.to_uppercase();
                self.row_count = count;
                return true;
            }
        }
        false
    }
    pub(super) fn matches(&self, run: &str, course: usize, row_count: u64) -> bool {
        self.run == run
            && !run.is_empty()
            && self.table == readout::key(course)
            && matches!(self.format.as_str(), "CSV" | "XLSX")
            && row_count > 0
            && self.row_count == row_count
    }
    pub(super) fn summary(&self, run: &str, course: usize) -> Option<String> {
        self.matches(run, course, self.row_count).then(|| {
            format!(
                "「{}」的 {} 行已导出为 {}。",
                results::result_name(&self.table),
                self.row_count,
                self.format
            )
        })
    }
    // Use the open receipt only. A local bookmark never stores the directory,
    // file names or contents of an export.
    pub(super) fn receipt(&self, export: &Value, course: usize) -> Option<String> {
        let mut note = self.summary(field(export, "run_id"), course)?;
        let files = rows(&export["files"]);
        let formats = files
            .iter()
            .map(|f| field(f, "format"))
            .filter(|fmt| !fmt.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        let names = files
            .iter()
            .filter(|f| field(f, "format").eq_ignore_ascii_case(&self.format))
            .filter_map(|f| field(f, "path").rsplit(['/', '\\']).next())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>();
        if files.len() > 1 {
            note.push_str(&format!(
                "本次 {} 种格式，共 {} 个文件。",
                formats.len(),
                files.len()
            ));
        }
        if let Some(name) = names.iter().find(|name| {
            names.len() == 1
                || (self.format == "CSV" && name.ends_with(&format!("{}.csv", self.table)))
        }) {
            note.push_str(&format!("核对 {name}。"));
        } else {
            note.push_str("请核对文件名和保存位置。");
        }
        Some(note)
    }
    pub(super) fn missing(&self, run: &str, course: usize) -> String {
        if self.summary(run, course).is_some() {
            return String::new();
        }
        format!(
            "本次未核实「{}」的完整数据。请关闭回执，切到这张表，选「仅当前表」导出 CSV 或 Excel。",
            results::result_name(readout::key(course))
        )
    }
}

fn from_graph(record: &Value, project: &str, graph: &Workflow, documents: usize) -> bool {
    !field(record, "run_id").is_empty()
        && record["project_id"] == project
        && record["workflow_id"] == graph.workflow_id
        && record["status"] == "completed"
        && record["target_scope"].is_null()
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
            "其他节点或连线也有变化。请在「工作流」核对改动。只改这一个参数，才能判断它的影响。"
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
        if let Some(r) = s.project().and_then(Project::latest) {
            if r["status"] == "partial" {
                return "有些分支没有完成。先在运行记录核对原因，再回到工作流按 F5。".into();
            }
            if !r["target_scope"].is_null() {
                return "这次只运行到了所选节点。可以先看结果，再回到工作流按 F5 运行整个流程。"
                    .into();
            }
        }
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
            return "两次运行用的词表不同。请在「词表中心」核对规则。恢复第一次的词表再运行，才能只比较参数的影响。".into();
        }
        "已收到运行结果，但无法核对练习数据。请检查导入的 18 条原文、工作流和结果表。".into()
    }
}
#[cfg(test)]
mod tests {
    use super::{
        Bookmark, Form, FormRole, Formats, Result, Value, Workflow, from_graph, json, readout,
        same_dictionary,
    };
    use textflow_core::workflow::Node;
    #[test]
    fn comparison_probe_leaves_explicit_queries_and_other_projects_alone() {
        let book = Bookmark {
            course: 2,
            first: "a".into(),
            ..Default::default()
        };
        let mut request = json!({
            "project_id":"p", "left_run_id":"a", "right_run_id":"b", "term":"自选词", "top_k":7
        });
        assert!(book.comparison_probe("other", "b", &request).is_none());
        assert!(book.comparison_probe("p", "newer", &request).is_none());
        let probe = book.comparison_probe("p", "b", &request).unwrap();
        assert_eq!(
            json!(probe),
            json!({
                "table":"institution_keyword_cooccurrence","column":"keyword","value":"海绵城市"
            })
        );
        probe.supply_if_absent(&mut request);
        assert_eq!(request["term"], "自选词");
        assert_eq!(request["top_k"], 7);
        assert_eq!(request["match_rows"], json!(probe));
        for choice in [
            json!({"table":"frequency_table","column":"term","value":"自选词"}),
            Value::Null,
        ] {
            request["match_rows"] = choice;
            assert!(book.comparison_probe("p", "b", &request).is_none());
        }
    }

    #[test]
    fn comparison_dialog_requires_its_own_pair_even_after_a_successful_comparison() {
        let form = Form::new("changed caption", vec![]).with_role(FormRole::RunComparison);
        let mut book = Bookmark {
            first: "first".into(),
            ..Default::default()
        };
        let mut fresh = book.clone();
        let valid = json!({"project_id":"p", "left_run_id":"first", "right_run_id":"latest",
             "frequency_comparison":{"example":{"term":"词频核对 · 高铁"}}});
        let current = book.observe_comparison("p", "latest", &valid);
        assert_eq!(
            current.as_ref().unwrap().example_term.as_deref(),
            Some("词频核对 · 高铁")
        );
        assert!(book.compared_run("p", "latest", Some(&form), current.as_ref()));
        assert!(!book.compared_run("other", "latest", Some(&form), current.as_ref()));
        assert!(!book.compared_run("p", "newer", Some(&form), current.as_ref()));
        for stale in [
            json!({"project_id":"p","left_run_id":"other","right_run_id":"latest"}),
            json!({"project_id":"p","left_run_id":"first","right_run_id":"earlier"}),
            json!({"project_id":"p","left_run_id":"latest","right_run_id":"first"}),
            json!({"left_run_id":"first","right_run_id":"latest"}),
            json!({"project_id":"other","left_run_id":"first","right_run_id":"latest"}),
        ] {
            assert!(fresh.observe_comparison("p", "latest", &stale).is_none());
            assert!(fresh.compared.is_empty());
            let current = book.observe_comparison("p", "latest", &stale);
            assert!(!book.compared_run("p", "latest", Some(&form), current.as_ref()));
            // Closing an unrelated dialog doesn't erase the completed exercise.
            assert!(book.compared_run("p", "latest", None, None));
        }
    }

    #[test]
    fn comparison_uses_only_the_current_keyword_query_and_distinguishes_zero_from_missing() {
        let mut book: Bookmark = serde_json::from_value(json!({
            "course":2, "first":"a", "keyword_example":{"rank":4}
        }))
        .unwrap();
        let mut receipt = json!({
            "project_id":"project","left_run_id":"a","right_run_id":"b",
            "matched_rows":{"query":readout::keyword_query(),"left":4,"right":0}
        });
        let observe = |book: &mut Bookmark, receipt: &Value| {
            book.observe_comparison("project", "b", receipt).unwrap();
            book.keyword_example.as_ref().unwrap().counts
        };
        assert_eq!(observe(&mut book, &receipt), Some((4, 0)));
        receipt["matched_rows"]["query"]["value"] = json!("another term");
        assert_eq!(observe(&mut book, &receipt), None);
        receipt["matched_rows"]["query"] = json!(readout::keyword_query());
        receipt["matched_rows"]["right"] = json!(3);
        assert_eq!(observe(&mut book, &receipt), Some((4, 3)));
        receipt["matched_rows"]["right"] = Value::Null;
        assert_eq!(observe(&mut book, &receipt), None);
        receipt.as_object_mut().unwrap().remove("matched_rows");
        assert_eq!(observe(&mut book, &receipt), None);
    }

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
        let mut local = run.clone();
        local["target_scope"] = json!({"included_nodes":1});
        assert!(!from_graph(&local, "study", &graph, 18));
        local["target_scope"] = serde_json::Value::Null;
        local["status"] = "partial".into();
        assert!(!from_graph(&local, "study", &graph, 18));
        assert!(!from_graph(&run, "other", &graph, 18));
        assert!(!from_graph(&run, "study", &graph, 17));
        graph.nodes[0].config["threshold"] = json!(3);
        assert!(!from_graph(&run, "study", &graph, 18));
        Ok(())
    }
    #[test]
    fn one_data_format_for_the_target_table_of_the_current_run_is_enough() {
        let mut written = Formats::default();
        let mut out = json!({"run_id":"a","scope":"current","current_table":"frequency_table",
            "from_snapshot":true,"tables":[{"key":"frequency_table","rows":20}],
            "files":[{"format":"csv","path":"a.csv"}]});
        assert!(written.observe(&out, "a", 0));
        assert!(written.matches("a", 0, 20));
        assert!(!written.matches("a", 0, 19));
        assert!(
            written
                .summary("a", 0)
                .unwrap()
                .contains("20 行已导出为 CSV")
        );
        assert!(!written.observe(&out, "b", 0));
        assert!(!written.observe(&out, "a", 2));
        assert!(written.missing("a", 2).contains("机构与关键词"));
        out["current_table"] = json!("keyword_result");
        assert!(!written.observe(&out, "a", 0));
        out["scope"] = json!("include");
        out["files"] = json!([{"format":"xlsx","path":"a.xlsx"}]);
        assert!(written.observe(&out, "a", 0));
        out["missing_formats"] = json!(["xlsx"]);
        assert!(!written.observe(&out, "a", 0));
        assert!(written.summary("a", 0).is_none());
    }
    #[test]
    fn receipt_distinguishes_formats_files_and_the_target_table() {
        let mut written = Formats::default();
        let out = json!({"run_id":"b","scope":"include","from_snapshot":true,
        "tables":[{"key":"institution_keyword_cooccurrence","rows":54},{"key":"keyword_result","rows":97}],
        "files":[
            {"format":"csv","path":"project/keyword_result.csv"},
            {"format":"csv","path":r"project\institution_keyword_cooccurrence.csv"},
            {"format":"xlsx","path":"project/tables.xlsx"},
            {"format":"html","path":"project/report.html"},
            {"format":"png","path":"project/a.png"},
            {"format":"png","path":"project/b.png"}
        ]});
        assert!(written.observe(&out, "b", 2));
        let note = written.receipt(&out, 2).unwrap();
        assert!(note.contains("4 种格式，共 6 个文件"));
        assert!(note.contains("54 行") && note.contains("institution_keyword_cooccurrence.csv"));
        assert!(!note.contains("keyword_result.csv") && !note.contains("project"));
        assert!(!serde_json::to_string(&written).unwrap().contains(".csv"));
    }
    #[test]
    fn only_the_format_that_actually_contains_the_table_can_count() {
        let mut written = Formats::default();
        let mut out = json!({"run_id":"a","scope":"original","from_snapshot":false,
            "published":{"xlsx":[{"key":"keyword_result","rows":97}],
                         "csv":[{"key":"institution_keyword_cooccurrence","rows":54}]},
            "files":[{"format":"xlsx","path":"a.xlsx"},{"format":"png","path":"a.png"}]});
        assert!(!written.observe(&out, "a", 2));
        out["files"] = json!([{"format":"csv","path":""}]);
        assert!(!written.observe(&out, "a", 2));
        out["files"][0]["path"] = json!("table.csv");
        assert!(written.observe(&out, "a", 2));
        assert!(written.summary("a", 2).unwrap().contains("54 行"));
        out["published"]["csv"][0]["rows"] = json!(0);
        assert!(!written.observe(&out, "a", 2));
        let prior: Formats =
            serde_json::from_value(json!({"run":"a","written":[true,true,true,true]})).unwrap();
        assert!(prior.summary("a", 2).is_none());
    }
}
