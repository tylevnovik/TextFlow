//! Practice observes the ordinary controls. It never submits a form, performs
//! an edit, creates a project, selects a row, or supplies an import path.
use super::*;
use anyhow::{Context as _, Result, ensure};
use graph::coach::practice as path;
use std::{cell::Cell, rc::Rc};

mod prompts;
mod surface;
pub(super) use surface::{dim, shield, watch};

#[derive(Clone, Debug, PartialEq, Eq)]
enum PracticeOp {
    // A click whose outcome is visible in the next regular UI state.
    Control,
    // The session also needs a receipt for actions where a default value
    // might otherwise look just like an explicit user choice.
    ChooseNode(&'static str),
    Row(usize),
    Checked,
    Finish,
    RepairMapping,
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
    field: Option<(String, String)>,
}

#[derive(Default)]
pub(super) struct Session {
    observed: usize,
    checked: bool,
    chosen: Option<&'static str>,
    read_document: bool,
    pub(super) finished_here: bool,
    current: Option<Prompt>,
    serial: u64,
    pressed: Rc<Cell<Option<u64>>>,
}

impl Session {
    /// Approximate gestures measured on the three ordinary manual paths.
    /// For a resumed graph use the remaining nodes or edges as an upper
    /// estimate, even where the user made progress outside of practice.
    fn actions_left(&self, course: usize, stage: usize, graph: Option<(usize, usize)>) -> usize {
        const ESTIMATES: [[usize; lesson::PATH.len() - 1]; 3] = [
            [4, 14, 1, 6, 3, 8, 18, 6, 28, 1, 3, 1, 1, 1, 5, 1, 4, 7],
            [4, 14, 1, 6, 3, 8, 18, 7, 28, 1, 3, 1, 1, 1, 5, 1, 4, 7],
            [4, 14, 1, 6, 3, 8, 18, 10, 32, 1, 3, 1, 3, 4, 5, 1, 4, 7],
        ];
        let count = ESTIMATES
            .get(course)
            .and_then(|c| c.get(stage))
            .copied()
            .unwrap_or(1);
        let estimate = count.saturating_sub(self.observed);
        if let Some((next, total)) = graph.filter(|(next, total)| *next > 0 && next <= total) {
            return estimate
                .min((count * (total + 1 - next)).div_ceil(total))
                .max(1);
        }
        estimate.max(1)
    }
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

    pub(super) fn practice_active(&self) -> bool {
        self.ready
            && !self.prefs.orb_hidden
            && (self.coach.creating.is_some()
                || (self.coach.active_course().is_some()
                    && !self.coach.completed()
                    && self.coach.project == self.pid()))
    }
    pub(super) fn practice_prompt(&self) -> Option<Prompt> {
        self.practice_locked()
            .then(|| self.coach.practice.current.clone())
            .flatten()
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

    // Reconcile asynchronous updates from normal page commands. In particular
    // an accepted file is not a preview, and an accepted preview is not an import.
    fn practice_reconcile(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.coach.creating.is_some()
            || self.busy.is_some()
            || self.editor.is_some()
            || self.files.is_some()
            || self.find.is_some()
            || self.coach.pending.is_some()
        {
            return;
        }
        let Some(book) = self.coach.book.as_ref() else {
            return;
        };
        let stage = book.stage();
        if matches!(
            stage,
            Stage::Preview
                | Stage::Map
                | Stage::Import
                | Stage::Table
                | Stage::Phrase
                | Stage::Graph(
                    Step::Sources | Step::Prepare | Step::Analyze | Step::Wire | Step::Tune
                )
                | Stage::Compare
                | Stage::Export
                | Stage::Evidence
        ) && book.ready(self)
        {
            self.coach.pending = Some(stage);
            self.coach_settle(w, cx);
        }
    }

    pub(super) fn practice_prepare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.orientation.interrupt();
        self.coach.orb.expanded = true;
        self.coach.orb.card = None;
        self.coach.orb.menu = false;
        self.coach.orb.settings = false;
        if !self.practice_locked() {
            return;
        }
        self.practice_reconcile(w, cx);
        let prompt = self.next_prompt(cx);
        if let Some(p) = &prompt {
            if let Some((key, wanted)) = &p.field
                && let Some(editor) = &self.editor
            {
                editor.reveal_guide_target(key, wanted);
            }
            if let Some(Subject::Control(id)) = &p.target {
                self.reveal_dictionary_target(id);
                if let Some(kind) = id.strip_prefix("node-option-")
                    && let Some(e) = &self.editor
                {
                    e.reveal_library_node(kind);
                } else if let Some(node) = id.strip_prefix("tree-") {
                    self.graph.reveal_node(node);
                } else if let Some(key) = id.strip_prefix("find-result-") {
                    self.reveal_find_result(key);
                } else if let Some(i) = id.strip_prefix("result-row-").and_then(|i| i.parse().ok())
                {
                    self.reveal_result_row(i);
                } else if let Some(i) = id.strip_prefix("file-entry-").and_then(|i| i.parse().ok())
                    && let Some(files) = &self.files
                {
                    files.reveal(i);
                }
            }
        }
        if self.coach.practice.current != prompt {
            let state = &mut self.coach.practice;
            state.serial = state.serial.wrapping_add(1);
            state.pressed.set(None);
            state.current = prompt;
        }
    }

    pub(super) fn practice_exit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.practice_locked() {
            return;
        }
        if let Some(editor) = &self.editor {
            editor.reveal_guide_target("", "");
        }
        self.coach.practice.advance();
        self.coach.cancel();
        self.coach_hide(cx);
        if self.files.is_none() && self.editor.is_none() && self.find.is_none() {
            w.focus(&self.focus, cx);
        }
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
        let k = &e.keystroke;
        let key = k.key.as_str();
        if key == "escape" && !e.is_held && k.modifiers == Modifiers::default() {
            self.practice_exit(w, cx);
        } else if let Some(editor) = &self.editor
            && let Some(p) = &self.coach.practice.current
        {
            // Preserve GPUI's normal IME, selection, editing and clipboard
            // handling, even while finishing an arbitrary project name.
            let editable = match p.target.as_ref() {
                Some(Subject::Control(id)) => id.strip_prefix("form-input-").or_else(|| {
                    (self.coach.creating.is_some() && id == "form-commit").then_some("name")
                }),
                _ => None,
            };
            let m = k.modifiers;
            if let Some(field) = editable
                && editor.guide_text_focus(field, w, cx)
                && !m.alt
                && !matches!(key, "escape" | "tab" | "f1" | "f2" | "f5" | "f11" | "f12")
                && (!(m.control || m.platform)
                    || matches!(
                        key,
                        "a" | "x"
                            | "c"
                            | "v"
                            | "z"
                            | "y"
                            | "left"
                            | "right"
                            | "home"
                            | "end"
                            | "backspace"
                            | "delete"
                    ))
                && (key != "enter" || field == "body")
            {
                return true;
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        true
    }

    // Called *after* the original GPUI control processes the user gesture.
    // Only advance a bookmark once the real control produced the expected state.
    fn practice_observed(&mut self, p: Prompt, w: &mut Window, cx: &mut Context<Self>) {
        if !self.practice_locked() || p.project != self.pid() || self.coach.creating.is_some() {
            return;
        }
        if self.coach.active_stage() != Some(p.stage) {
            return;
        }
        self.coach.practice.observed += 1;
        use PracticeOp::*;
        match p.action {
            ChooseNode(kind)
                if self.editor.as_ref().and_then(|e| e.node_library_selected()) == Some(kind) =>
            {
                self.coach.practice.chosen = Some(kind);
            }
            Row(index) if self.grid.items.selected == Some(index) => {
                if p.stage == Stage::Evidence {
                    self.coach.practice.read_document = true;
                } else {
                    self.coach.pending = Some(p.stage);
                }
            }
            Checked if self.editor.is_none() => self.coach.practice.checked = true,
            Finish if self.editor.is_none() => self.coach.pending = Some(p.stage),
            _ => {}
        }
        self.coach_settle(w, cx);
        cx.notify();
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

#[cfg(test)]
mod tests {
    use super::Session;
    #[test]
    fn stage_estimate_resets_and_respects_resumed_connections() {
        let mut session = Session::default();
        assert_eq!(session.actions_left(0, 8, None), 28);
        session.observed = 7;
        assert_eq!(session.actions_left(0, 8, None), 21);
        assert_eq!(session.actions_left(0, 8, Some((7, 7))), 4);
        session.advance();
        assert_eq!(session.actions_left(2, 8, None), 32);
    }
}
