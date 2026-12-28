//! A sample is the only track that takes ownership of input. Its next click
//! is derived from the current project, not a list of coordinates or a timer.
//! Never put this transient state in a workflow or a saved run.
use super::*;
use anyhow::{Context as _, Result, ensure};
use graph::coach::practice as path;
mod preview;
mod prompts;
mod surface;
pub(super) use surface::dim;

#[derive(Clone, Debug, PartialEq, Eq)]
enum PracticeOp {
    Navigate(Page),
    Perform,
    Map,
    Table,
    Phrase,
    Add(&'static str),
    Link(path::Connection),
    Check,
    SelectResult,
    SelectDocument,
    Tune,
    Compare,
    Export,
    Submit,
    Close,
    Waiting,
    Problem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Prompt {
    project: String,
    course: usize,
    stage: Stage,
    action: PracticeOp,
    pub(super) target: Option<Subject>,
    title: String,
    why: String,
    label: String,
}

#[derive(Default)]
pub(super) struct Session {
    dialog: Option<PracticeOp>,
    checked: bool,
    table_opened: bool,
    pub(super) finished_here: bool,
    // The prompt changes even when the next operation needs the same button.
    // A mouse-down in the old scene must never count as a click in the new one.
    pub(super) serial: u64,
}

impl Session {
    pub(super) fn advance(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Default::default()
        };
    }
}

impl Studio {
    pub(crate) fn practice_locked(&self) -> bool {
        self.practice_active() && !self.confirm.active() && self.monitor.panel.is_none()
    }

    // A real confirmation or the memory monitor owns its own input. Both
    // may open synchronously while executing the current exercise action.
    pub(super) fn practice_active(&self) -> bool {
        self.coach.active_course().is_some()
            && !self.coach.completed()
            && self.coach.project == self.pid()
            && self.ready
            && !self.prefs.orb_hidden
    }

    pub(crate) fn practice_failed(&mut self, message: &str) {
        if self.practice_active() {
            self.coach.message = message.to_owned();
        }
    }

    pub(crate) fn practice_starting_run(&mut self, payload: &mut Value) {
        if self.practice_active()
            && let Some(stage @ (Stage::Run | Stage::Rerun)) = self.coach.active_stage()
        {
            if stage == Stage::Rerun
                && let Some(book) = self.coach.book.as_ref()
            {
                payload["require_dictionary_from_run"] = book.first.clone().into();
            }
            self.coach.pending = Some(stage);
        }
    }

    // Do not allow a page introduction to compete with the exercise. Make the
    // window focus own keystrokes instead of a prefilled field's text handler.
    pub(super) fn practice_prepare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.orientation.interrupt();
        self.coach.orb.expanded = true;
        self.coach.orb.card = None;
        self.coach.orb.menu = false;
        self.coach.orb.settings = false;
        if self.practice_locked() && !self.focus.is_focused(w) {
            w.focus(&self.focus, cx);
        }
    }

    pub(super) fn practice_exit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.practice_locked() {
            return;
        }
        if self.editor.is_some() {
            self.dismiss(w, cx);
        }
        self.coach.practice.advance();
        self.coach.cancel();
        self.coach_hide(cx);
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn practice_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.practice_locked() {
            return false;
        }
        cx.stop_propagation();
        w.prevent_default();
        let k = &e.keystroke;
        if !e.is_held && k.modifiers == Modifiers::default() {
            match k.key.as_str() {
                "escape" => self.practice_exit(w, cx),
                "enter" => {
                    if let Some(prompt) = self.practice_prompt() {
                        self.practice_click(&prompt, w, cx);
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn practice_click(&mut self, expected: &Prompt, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(expected.action, PracticeOp::Waiting | PracticeOp::Problem)
            || self.practice_prompt().as_ref() != Some(expected)
        {
            return;
        }
        self.coach.practice.serial = self.coach.practice.serial.wrapping_add(1);
        self.coach.message.clear();
        w.focus(&self.focus, cx);
        if let Err(error) = self.practice_apply(expected, w, cx) {
            self.coach_problem(format!("{error:#}"), cx);
        }
        if self.practice_locked() && self.busy.is_none() && self.editor.is_none() {
            self.practice_select_source();
        }
        cx.notify();
    }

    pub(super) fn practice_select_source(&mut self) {
        let Some(c) = self.coach.active_course() else {
            return;
        };
        if self.page != Page::Workflow {
            return;
        }
        let next = match self.coach.active_stage() {
            Some(Stage::Graph(Step::Wire)) => path::next_link(self, c)
                .ok()
                .flatten()
                .map(|edge| edge.from),
            Some(Stage::Graph(Step::Tune)) => self
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == plan::tune_target(c).0)
                .map(|n| n.node_id.clone()),
            _ => None,
        };
        if let Some(id) = next
            && self.graph.selected != id
        {
            self.graph.center(&id);
        }
    }

    fn practice_apply(&mut self, p: &Prompt, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        use PracticeOp::*;
        let c = p.course;
        match &p.action {
            Navigate(page) => {
                if *page == Page::Dictionary {
                    if self.coach_has_table(c) {
                        self.coach_table(c, w, cx);
                    } else {
                        self.switch_dictionary("phrase_lexicon".into(), String::new(), w, cx);
                    }
                } else {
                    self.go(*page, w, cx);
                    if *page == Page::Workflow {
                        self.graph.tree_hidden = false;
                        self.graph.reveal_selected();
                    }
                    if *page == Page::Results && p.stage == Stage::Export {
                        self.choose_result(readout::key(c).into(), w, cx);
                    }
                }
            }
            Perform => self.coach_do(w, cx),
            SelectResult => {
                readout::inspect_result(self, c, w, cx)?;
                self.coach.practice.table_opened = true;
            }
            SelectDocument => readout::prepare_evidence(self, c, w, cx)?,
            Submit => {
                let opened = self
                    .coach
                    .practice
                    .dialog
                    .as_ref()
                    .context("请重新打开本步的表单。")?;
                let form = &self.editor.as_ref().context("表单已关闭。")?.form;
                ensure!(
                    matches!(form.intent, crate::forms::Intent::Edit(_)),
                    "这张表单只能查看。"
                );
                if matches!(opened, Compare | Export) {
                    ensure!(
                        self.coach
                            .book
                            .as_ref()
                            .is_some_and(|b| b.matches_run(self, true)),
                        "两次运行和练习记录不一致。"
                    );
                } else {
                    self.coach.pending = Some(p.stage);
                }
                self.commit_form(w, cx);
                if self.editor.is_some() {
                    self.coach.pending = None;
                } else {
                    self.coach.practice.dialog = None;
                    self.coach_settle(w, cx);
                }
            }
            Close => {
                ensure!(
                    self.editor
                        .as_ref()
                        .is_some_and(|e| matches!(e.form.intent, crate::forms::Intent::Read)),
                    "请先核对当前表单。"
                );
                self.commit_form(w, cx);
                self.coach.practice.dialog = None;
                if p.stage == Stage::Save {
                    self.coach.practice.checked = true;
                } else {
                    self.coach.pending = Some(p.stage);
                    self.coach_settle(w, cx);
                }
            }
            Waiting | Problem => {}
            open => {
                ensure!(
                    self.editor.is_none() && self.coach_can_act(),
                    "请等当前操作完成。"
                );
                let mut fill = None;
                match open {
                    Map => {
                        self.map_form(w, cx);
                        fill = Some(("body", "标题\n摘要".to_owned()));
                    }
                    Table => {
                        ensure!(
                            self.dict.kind == "phrase_lexicon",
                            "先在词表中心选择「短语保护」。"
                        );
                        self.new_sheet(w, cx);
                        fill = Some(("name", lexicon::table_name(c).into()));
                    }
                    Phrase => {
                        ensure!(
                            self.practice_sheet_selected(c)
                                && matches!(self.practice_phrase(c), lexicon::Phrase::Absent),
                            "词表已更改，请重新核对词条。"
                        );
                        self.edit_entry(None, w, cx);
                        fill = Some(("source", lexicon::phrase(c).into()));
                    }
                    Add(kind) => self.add_node_with_kind(kind, true, w, cx),
                    Link(_) => path::open_link(self, c, w, cx)?,
                    Check => ensure!(
                        self.check_graph(true, w, cx),
                        "工作流没有通过检查。退出练习后可以查看并修改。"
                    ),
                    Tune => {
                        let (kind, key, _, _, trial) =
                            path::trial(c).context("没有找到练习参数。")?;
                        self.coach_parameter(kind, key, w, cx)?;
                        fill = Some((key, trial.to_string()));
                    }
                    Compare => {
                        self.history.index = self
                            .project()
                            .context("请先打开项目。")?
                            .run_history
                            .len()
                            .saturating_sub(1);
                        self.compare_form(w, cx);
                        let first = &self
                            .coach
                            .book
                            .as_ref()
                            .context("没有找到练习记录。")?
                            .first;
                        let fields = &self
                            .editor
                            .as_ref()
                            .context("没有找到两次运行。")?
                            .form
                            .fields;
                        ensure!(
                            fields
                                .iter()
                                .any(|i| i.key == "left_run_id" && i.value == *first)
                                && fields
                                    .iter()
                                    .any(|i| i.key == "right_run_id" && i.value == latest(self)),
                            "这两次运行和练习记录不一致。"
                        );
                    }
                    Export => self.export_form(w, cx),
                    _ => unreachable!(),
                }
                let editor = self.editor.as_mut().context("没有打开这一步需要的表单。")?;
                if let Some((key, value)) = fill {
                    editor.fill_example(key, value, w, cx)?;
                }
                self.coach.practice.dialog = Some(open.clone());
                w.focus(&self.focus, cx);
            }
        }
        Ok(())
    }

    #[cfg(feature = "capture")]
    pub(crate) fn practice_caption(&self) -> Option<String> {
        self.practice_prompt()
            .map(|p| format!("{}。{}", p.title, p.why))
    }
    #[cfg(feature = "capture")]
    pub(crate) fn practice_target(&self) -> Option<Subject> {
        self.practice_prompt()?.target
    }
}
