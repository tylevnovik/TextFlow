//! Read-only guidance for the three bundled projects. Observe the same
//! controls and receipts as someone working with the assistant closed.
use super::{orb::Card, *};
use overview::tutorial::{self, Focus, Lesson};
use std::sync::{Arc, Weak};

mod results;

#[derive(Default)]
pub(super) struct Session {
    project: String,
    read: String,
    checked: String,
    compared: String,
    // Only the actual table rows selected while the orb was open. Keep the
    // last two in memory so moving below the five-row history preview does
    // not turn a value into an apparent zero. Nothing is written to a project.
    observations: [Option<Observed>; 2],
    // Hash the saved workflow only on workspace changes, never on every
    // render. A saved edit (Ctrl+S) also needs a new run.
    workspace: Weak<Workspace>,
    changed: bool,
}

struct Observed {
    run: String,
    node: String,
    row: Value,
}

impl Session {
    fn observed(&self, run: &str, node: &str) -> Option<&Value> {
        self.observations
            .iter()
            .flatten()
            .find(|entry| entry.run == run && entry.node == node)
            .map(|entry| &entry.row)
    }
}

struct Advice {
    title: String,
    body: String,
    target: Subject,
    row: Option<usize>,
}

fn hint(title: impl Into<String>, body: impl Into<String>, target: Subject) -> Advice {
    Advice {
        title: title.into(),
        body: body.into(),
        target,
        row: None,
    }
}

fn control(key: &'static str) -> Subject {
    Subject::Control(key.into())
}

fn sample_hint(flow: &Workflow, total: usize) -> String {
    let mut samples = flow
        .nodes
        .iter()
        .filter(|node| node.node_type == "sample_corpus" && !node.bypassed());
    if let Some(node) = samples.next()
        && samples.next().is_none()
        && node.config["sample_ratio"].is_null()
        && let Some(n) = node.config["sample_size"].as_u64().filter(|&n| n > 0)
    {
        return format!("语料库有 {total} 篇，「{}」最多选 {n} 篇。", node.label);
    }
    format!("语料库有 {total} 篇，处理篇数以运行记录为准。")
}

fn ntrs_source(extra: &str, id: &str) -> bool {
    let Some(number) = id.strip_prefix("NTRS-") else {
        return false;
    };
    !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && extra.len() < 32 * 1024
        && serde_json::from_str::<Value>(extra)
            .is_ok_and(|v| v["source_url"] == format!("https://ntrs.nasa.gov/citations/{number}"))
}

fn original_note(
    lesson: &Lesson,
    id: &str,
    text: &str,
    institution: &str,
    year: &str,
    extra: &str,
) -> String {
    let words = lesson.focus.title_words();
    let source = if ntrs_source(extra, id) {
        "原始出处见「补充信息」里的 source_url。"
    } else {
        ""
    };
    let prompt = if !lesson.focus.in_title(text) {
        format!("这个标题中没找到「{words}」。请核对文档编号和标题。")
    } else {
        match lesson.focus {
            Focus::Term(term) => format!(
                "标题里有 {} 处 {term}。词频看出现几次，文档频次看多少篇含有它。",
                Focus::title_count(text, term)
            ),
            Focus::Pair(a, b) => format!(
                "在标题里找 {a} 和 {b}。窗口是一组连续的保留词。窗口逐词后移，这两个词可能同时落入多个窗口。"
            ),
            Focus::Institution { keyword, .. } if !institution.is_empty() && !year.is_empty() => {
                let byline = if source.is_empty() {
                    ""
                } else {
                    "本项目取首位作者或发明人的署名机构。"
                };
                format!(
                    "标题中有 {keyword}。记下 {}、{} 年。{byline}",
                    clip(institution, 48),
                    clip(year, 8)
                )
            }
            Focus::Institution { keyword, .. } => {
                format!("标题中有 {keyword}。这条记录缺少机构或年份，无法核对机构表。")
            }
        }
    };
    format!("{} · {prompt}{source}按 Esc 返回。", clip(id, 24))
}

impl Studio {
    // Interpretations belong to the orb and expire with this specific editor.
    // Reopening a dialog with identical field labels must not revive a note.
    pub(crate) fn attach_reference_note(&mut self, text: String) -> Option<FocusHandle> {
        let id = self.editor.as_ref()?.identity().clone();
        self.coach.reference_note = Some((id.clone(), text));
        Some(id)
    }

    pub(crate) fn reference_note(&self) -> Option<&str> {
        let (id, text) = self.coach.reference_note.as_ref()?;
        (self.editor.as_ref()?.identity() == id).then_some(text.as_str())
    }

    pub(super) fn reference_active(&self) -> bool {
        self.coach.orb.expanded
            && !self.prefs.orb_hidden
            && !self.coach.welcome
            && !self.coach.visible()
            && !self.import.active
            && matches!(
                self.page,
                Page::Overview | Page::Corpus | Page::Workflow | Page::Results | Page::History
            )
            && (self.page != Page::Results
                || (self.analysis.quick.is_none() && self.analysis.comparison.is_none()))
            && tutorial::active(self).is_some()
    }

    /// Register the ordinary form row so the orb is placed outside the
    /// text being read. Do not scroll or focus a control in the user's form.
    pub(crate) fn reference_marks_field(&self, index: usize) -> bool {
        if !self.reference_active() || !matches!(self.coach.orb.card, Some(Card::Home) | None) {
            return false;
        }
        let Some(form) = self.editor.as_ref().map(|e| &e.form) else {
            return false;
        };
        let Some(item) = form.fields.get(index) else {
            return false;
        };
        match form.role() {
            FormRole::DocumentDetails => {
                self.reference_note().is_some()
                    && item.label == crate::results::column_name("raw_text")
            }
            FormRole::RunComparison => {
                self.reference_note().is_some() && item.label.starts_with("节点与输入变化")
            }
            _ => tutorial::active(self).is_some_and(|lesson| {
                form.node_kind() == Some(lesson.node) && item.key == lesson.parameter
            }),
        }
    }

    fn selected_observation(&self, lesson: &Lesson) -> Option<Observed> {
        let project = self.project()?;
        let run = project.latest()?;
        let run_id = field(run, "run_id");
        let key = lesson.key(project)?;
        if run_id.is_empty()
            || run["status"] != "completed"
            || run["workflow_id"] != self.graph.draft.workflow_id
            || key != self.analysis.key
            || self.analysis.loading.is_some()
        {
            return None;
        }
        let selected = self.grid.items.selected?;
        if !lesson.matches(|name| self.cell(selected, name)) {
            return None;
        }
        let table = rows(&run["artifacts"]).iter().find(|item| {
            item["kind"] == "table"
                && item["result_key"] == key
                && item["run_id"] == run_id
                && item["row_count"].as_u64().is_some_and(|n| n > 0)
        })?;
        let node = field(table, "node_id");
        if node.is_empty() || self.coach.reference.observed(run_id, node).is_some() {
            return None;
        }
        Some(Observed {
            run: run_id.to_owned(),
            node: node.to_owned(),
            row: self.selected()?.into_owned(),
        })
    }

    pub(crate) fn reference_observation(&self, run: &Value, node: &str) -> Option<&Value> {
        let session = &self.coach.reference;
        if session.project != self.pid() {
            return None;
        }
        session.observed(field(run, "run_id"), node)
    }

    pub(super) fn reference_observe(&mut self) {
        if self.pid() != self.coach.reference.project {
            self.coach.reference = Session {
                project: self.pid().to_owned(),
                ..Default::default()
            };
        }
        if !self.reference_active() {
            return;
        }
        let Some(lesson) = tutorial::active(self) else {
            return;
        };
        if self.coach.reference.workspace.as_ptr() != Arc::as_ptr(&self.ws) {
            self.coach.reference.changed =
                self.project().and_then(Project::latest).is_some_and(|run| {
                    run["workflow_id"] == self.graph.draft.workflow_id
                        && run["workflow_hash"].is_string()
                        && self.ws.workflow().is_some_and(|flow| {
                            flow.snapshot_hash()
                                .is_ok_and(|hash| run["workflow_hash"] != hash)
                        })
                });
            self.coach.reference.workspace = Arc::downgrade(&self.ws);
        }
        if let Some(editor) = &self.editor {
            if editor.form.has_role(FormRole::DocumentDetails) {
                let value = |key| {
                    editor
                        .form
                        .fields
                        .iter()
                        .find(|item| item.label == crate::results::column_name(key))
                        .map(|item| item.value.as_str())
                };
                if let Some(id) = value("doc_id").filter(|id| !id.is_empty()) {
                    if self.coach.reference.read != id {
                        self.coach.reference.read = id.to_owned();
                    }
                    // F2 can open this same form directly with its own excerpt.
                    if self.reference_note().is_none()
                        && let Some(text) = value("raw_text")
                    {
                        let note = original_note(
                            lesson,
                            id,
                            text,
                            value("institution").unwrap_or_default(),
                            value("year").unwrap_or_default(),
                            value("extra_metadata").unwrap_or_default(),
                        );
                        self.attach_reference_note(note);
                    }
                }
            } else if editor.form.has_role(FormRole::RunComparison)
                && self.reference_note().is_some()
                && let Some(run) = self.project().and_then(Project::latest)
            {
                self.coach.reference.compared = field(run, "run_id").to_owned();
            }
            return;
        }
        if self.page == Page::Results
            && self.analysis.evidence.is_none()
            && let Some(row) = self.selected_observation(lesson)
        {
            let observations = &mut self.coach.reference.observations;
            observations.rotate_left(1);
            observations[1] = Some(row);
        }
        if self.page == Page::Results
            && let Some(data) = self.analysis.evidence.as_ref().map(|r| &r.data)
            && self.reference_evidence_matches(lesson)
            && let Some(id) = &data.run_id
            && self.coach.reference.checked != *id
        {
            self.coach.reference.checked.clone_from(id);
        }
    }

    fn reference_reading(&self, lesson: &Lesson) -> Advice {
        let scope = sample_hint(&self.graph.draft, self.ws.corpus.len());
        let doc = lesson.anchor_index(&self.ws.corpus);
        if self.page != Page::Corpus {
            let read = if doc.is_some() {
                format!(
                    "只分析标题。先到「语料库」找 {}。",
                    lesson.focus.title_words()
                )
            } else {
                "先到「语料库」选读一个标题。".into()
            };
            return hint(
                lesson.question,
                format!("{read}{scope}"),
                Subject::Page(Page::Corpus),
            );
        }
        let Some(index) = doc else {
            return hint(
                "先核对标题",
                "原来的记录已变更或不在列表中。选一条记录，点「全部字段」查看标题和来源。",
                control("view-document"),
            );
        };
        let id = clip(field(&self.ws.corpus[index], "doc_id"), 24);
        if self.grid.items.selected == Some(index) {
            return hint(
                format!("已选 {id}"),
                format!(
                    "点「全部字段」，核对来源，在标题里找 {}。{scope}",
                    lesson.focus.title_words()
                ),
                control("view-document"),
            );
        }
        if let Some(slot) = self.grid.items.position(index) {
            return hint(
                format!("找 {}", lesson.focus.title_words()),
                format!(
                    "选第 {} 行 {id}，再点「全部字段」。也可按 Ctrl+F 搜编号。",
                    slot + 1
                ),
                Subject::Region("corpus-table"),
            );
        }
        hint(
            "这篇文档不在当前列表",
            format!("清空搜索或取消筛选，再找 {id}。也可选读当前列表中的其他文档。"),
            control("grid-search"),
        )
    }

    fn reference_run(&self, has_run: bool) -> Advice {
        let action = if self.graph.dirty {
            "保存并运行"
        } else {
            "运行流程"
        };
        let (copy, target) = if matches!(self.page, Page::Overview | Page::Workflow) {
            (format!("点「{action}」或按 F5。"), control("run"))
        } else {
            (
                format!("按 F5 {action}，也可到「工作流」操作。"),
                Subject::Page(Page::Workflow),
            )
        };
        if has_run {
            return hint(
                "流程已改，结果仍是上次的",
                format!("{copy}再核对同一行，比较前后次数。"),
                target,
            );
        }
        let read = &self.coach.reference.read;
        let title = if read.is_empty() {
            "先用当前设置运行".to_owned()
        } else {
            format!("已读 {}", clip(read, 24))
        };
        hint(
            title,
            format!(
                "{copy}{}",
                sample_hint(&self.graph.draft, self.ws.corpus.len())
            ),
            target,
        )
    }

    fn reference_change(&self, lesson: &Lesson, comparable: bool) -> Advice {
        if comparable {
            if self.page == Page::History {
                return hint(
                    "比较最近两次运行",
                    "选最新一条，点「对比」。确认基准和对照的时间顺序后再提交。",
                    control("compare"),
                );
            }
            return hint(
                "对照两次运行里的同一行",
                format!(
                    "到「运行记录」选最新一条，点「对比」。核对 {} 和表格总行数。",
                    lesson.observation()
                ),
                Subject::Page(Page::History),
            );
        }
        if lesson.window_disabled(&self.graph.draft) {
            return hint(
                "当前没有按窗口计数",
                "共现窗口只在「共现单位」为「滑动窗口」时生效。要比较窗口宽度，先到「工作流」核对这个设置。",
                Subject::Page(Page::Workflow),
            );
        }
        let Some((id, label, value, trial)) = lesson.target(self) else {
            return hint(
                "核对工作流连接",
                "未找到唯一的参数节点。请检查结果表的上游连接和跳过状态。",
                Subject::Page(Page::Workflow),
            );
        };
        let nodes = &self.graph.draft.nodes;
        let Some((index, node)) = nodes
            .iter()
            .enumerate()
            .find(|(_, node)| node.node_id == id)
        else {
            return hint(
                "检查工作流",
                "请先核对节点是否仍在当前流程中。",
                Subject::Page(Page::Workflow),
            );
        };
        let name = &node.label;
        let (where_to, target) = if self.page != Page::Workflow {
            (
                format!("到「工作流」双击「{name}」。"),
                Subject::Page(Page::Workflow),
            )
        } else if self.graph.selected == id {
            (
                format!("已选「{name}」，按 Enter 打开参数。"),
                control("edit-node"),
            )
        } else if self.graph.tree_hidden {
            (
                "点「切换节点列表」展开节点。".to_owned(),
                control("workflow-objects"),
            )
        } else {
            (
                format!("双击列表第 {} 个节点「{name}」。", index + 1),
                Subject::Control(format!("tree-{id}").into()),
            )
        };
        hint(
            "只改一个参数",
            format!("{where_to}把「{label}」从 {value} 改为 {trial}，点「应用修改」。"),
            target,
        )
    }

    pub(super) fn has_reference_advice(&self) -> bool {
        self.reference_advice().is_some()
    }

    fn reference_advice(&self) -> Option<Advice> {
        if !self.reference_active()
            || (self.page == Page::Results
                && self.editor.is_none()
                && crate::results::charts::mapped(&self.analysis.key))
            || self.orb_blocked()
            || self.find.is_some()
            || self.orb_touring()
            || !matches!(self.coach.orb.card, Some(Card::Home) | None)
            || self.busy.is_some()
        {
            return None;
        }
        let lesson = tutorial::active(self)?;
        if let Some(editor) = &self.editor {
            if let Some(note) = self.reference_note()
                && let Some(index) =
                    (0..editor.form.fields.len()).find(|&i| self.reference_marks_field(i))
            {
                return Some(hint(
                    editor.form.title.clone(),
                    note,
                    Subject::Field(editor.form.orb_key(index)),
                ));
            }
            if editor.form.node_kind() == Some(lesson.node)
                && let Some((id, label, _, _)) = lesson.target(self)
                && id == self.graph.selected
            {
                return Some(hint(
                    if editor.coach_index().is_some() {
                        format!("核对「{label}」")
                    } else {
                        format!("按 F2 搜「{label}」")
                    },
                    lesson.change_hint(self),
                    Subject::Field(lesson.parameter.to_owned()),
                ));
            }
            // Leave unrelated fields and dialogs to the standard form help.
            return None;
        }
        let project = self.project()?;
        if self.ws.corpus.is_empty() {
            return Some(hint(
                "这里还没有文档",
                "先到「语料库」导入语料。",
                Subject::Page(Page::Corpus),
            ));
        }
        if self.graph.draft.nodes.is_empty() {
            return Some(hint(
                "当前画布为空",
                "先到「工作流」选择或创建流程。",
                Subject::Page(Page::Workflow),
            ));
        }
        let run = project
            .latest()
            .filter(|r| r["workflow_id"] == self.graph.draft.workflow_id);
        if self.graph.dirty || self.coach.reference.changed {
            return Some(self.reference_run(run.is_some()));
        }
        let Some(run) = run else {
            return Some(if self.coach.reference.read.is_empty() {
                self.reference_reading(lesson)
            } else {
                self.reference_run(false)
            });
        };
        if run["status"] != "completed" {
            return Some(hint(
                "本次运行未完成",
                "到「运行记录」查看日志，排查后再按 F5。",
                Subject::Page(Page::History),
            ));
        }
        let id = field(run, "run_id");
        let comparable = lesson.can_compare(project);
        let session = &self.coach.reference;
        if self.page == Page::Results && self.analysis.evidence.is_some() {
            return self.reference_evidence(lesson);
        }
        if !id.is_empty() && session.compared == id {
            let Some(key) = lesson.key(project) else {
                return Some(hint(
                    "当前没有可导出的目标行",
                    "请到「工作流」核对筛选条件和上游连接。",
                    Subject::Page(Page::Workflow),
                ));
            };
            let title = self.result_title(key);
            if self.page != Page::Results {
                return Some(hint(
                    "已完成对比",
                    format!("可到「分析结果」导出「{title}」，或收起精灵继续分析。"),
                    Subject::Page(Page::Results),
                ));
            }
            if self.analysis.key != key {
                return Some(hint(
                    "先选要保存的表",
                    format!("在顶部「结果表」切换到「{title}」，再点「导出结果」。"),
                    control("result-picker"),
                ));
            }
            return Some(hint(
                "已完成对比",
                format!("要保存「{title}」，点「导出结果」，选择「仅当前表」并核对格式。"),
                control("export"),
            ));
        }
        if !id.is_empty() && session.checked == id
            || self.page == Page::History && comparable
            || self.page == Page::Workflow
        {
            return Some(self.reference_change(lesson, comparable));
        }
        let Some(key) = lesson.key(project) else {
            return Some(hint(
                "本次没有目标结果",
                format!(
                    "「{}」没有可读的行。到「工作流」核对筛选条件和连接。",
                    crate::results::result_name(lesson.result)
                ),
                Subject::Page(Page::Workflow),
            ));
        };
        Some(self.reference_results(lesson, run, key))
    }

    pub(super) fn reference_target(&self) -> Option<Subject> {
        self.reference_advice().map(|advice| advice.target)
    }

    pub(super) fn reference_result_row(&self) -> Option<usize> {
        (self.page == Page::Results)
            .then(|| self.reference_advice()?.row)
            .flatten()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn reference_target_bounds(&self) -> Option<Bounds<Pixels>> {
        self.coach
            .orb
            .targets
            .bounds_of(&self.reference_target()?, None)
    }

    #[cfg(feature = "capture")]
    pub(crate) fn orb_reference_hint(&self) -> Option<String> {
        self.reference_advice()
            .map(|advice| format!("{} {}", advice.title, advice.body))
    }

    pub(crate) fn orb_reference(&self, p: Palette, _cx: &Context<Self>) -> Option<Div> {
        let advice = self.reference_advice()?;
        Some(self.orb_copy(advice.title, advice.body, false, p))
    }
}

#[cfg(test)]
mod tests {
    use super::{Observed, Session, ntrs_source, sample_hint};
    use serde_json::json;
    use textflow_core::workflow::{Node, Workflow};

    #[test]
    fn observations_do_not_cross_runs_or_producing_nodes() {
        let mut session = Session::default();
        session.observations[0] = Some(Observed {
            run: "left".into(),
            node: "branch-a".into(),
            row: json!({"tf":7}),
        });
        assert_eq!(session.observed("left", "branch-a").unwrap()["tf"], 7);
        assert!(session.observed("right", "branch-a").is_none());
        assert!(session.observed("left", "branch-b").is_none());
    }

    #[test]
    fn show_a_source_hint_only_for_an_existing_matching_citation() {
        let id = "NTRS-19930018521";
        let metadata =
            json!({"source_url":"https://ntrs.nasa.gov/citations/19930018521"}).to_string();
        assert!(ntrs_source(&metadata, id));
        assert!(!ntrs_source(&metadata, "NTRS-19830021409"));
        assert!(!ntrs_source(&metadata, "19930018521"));
        assert!(!ntrs_source("{}", id));
        assert!(!ntrs_source("incomplete", id));
    }

    #[test]
    fn sample_bound_uses_only_the_unique_enabled_sampler() {
        let mut graph = Workflow::default();
        let node = Node {
            node_type: "sample_corpus".to_owned(),
            label: "抽样".to_owned(),
            config: json!({"sample_size":120}),
            ..Default::default()
        };
        graph.nodes.push(node.clone());
        assert!(sample_hint(&graph, 240).contains("最多选 120 篇"));
        graph.nodes.push(node);
        assert!(!sample_hint(&graph, 240).contains("120"));
        graph.nodes[1].ui_state = json!({"bypassed":true});
        assert!(sample_hint(&graph, 240).contains("最多选 120 篇"));
        graph.nodes[0].config["sample_ratio"] = json!(0.75);
        assert!(!sample_hint(&graph, 240).contains("120"));
        graph.nodes[0].config = json!({"sample_size":0});
        assert!(!sample_hint(&graph, 240).contains("最多选 0 篇"));
        graph.nodes[0].config = json!({"sample_size":120});
        graph.nodes[0].ui_state = json!({"bypassed":true});
        assert!(!sample_hint(&graph, 240).contains("120"));
    }
}
