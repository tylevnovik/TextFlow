//! Practice observes the ordinary controls. It never submits a form, performs
//! an edit, creates a project, selects a row, or supplies an import path.
use super::*;
use anyhow::{Context as _, Result, ensure};
use graph::coach::practice as path;
use std::{cell::Cell, rc::Rc};

mod prompts;
mod surface;
pub(super) use surface::{observe_target, watch};

#[derive(Clone, Debug, PartialEq, Eq)]
enum PracticeOp {
    // A click whose outcome is visible in the next regular UI state.
    Control,
    // The session also needs a receipt for actions where a default value
    // might otherwise look just like an explicit user choice.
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

impl Prompt {
    // A hint can change between layout and a deferred scroll, for example
    // when the previous frame could not show the requested node. Only a
    // different action should supersede the reveal or the user's gesture.
    fn same_action(&self, next: &Self) -> bool {
        self.project == next.project
            && self.course == next.course
            && self.stage == next.stage
            && self.action == next.action
            && self.target == next.target
            && self.field == next.field
    }
}

#[derive(Default)]
pub(super) struct Session {
    checked: bool,
    read_document: bool,
    pub(super) finished_here: bool,
    current: Option<Prompt>,
    viewport: Option<Size<Pixels>>,
    serial: u64,
    pressed: Rc<Cell<Option<u64>>>,
}

impl Session {
    pub(super) fn advance(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Default::default()
        };
    }

    // A compact layout can clip a row that was already visible. Reveal it
    // once in the new viewport, without undoing the user's normal scrolling.
    fn update_prompt(&mut self, prompt: Option<Prompt>, viewport: Size<Pixels>) -> bool {
        let resized = self.viewport.replace(viewport) != Some(viewport);
        if !resized && self.current == prompt {
            return false;
        }
        let reveal = resized
            || !matches!((&self.current, &prompt), (Some(old), Some(new)) if old.same_action(new));
        if reveal {
            self.serial = self.serial.wrapping_add(1);
            self.pressed.set(None);
        }
        self.current = prompt;
        reveal
    }
}

impl Studio {
    /// Whether the live guide may point to controls in this layer.
    /// It must never disable a command or intercept the workbench's input.
    pub(crate) fn practice_visible(&self) -> bool {
        self.practice_active() && !self.confirm.active() && self.monitor.panel.is_none()
    }

    pub(super) fn practice_active(&self) -> bool {
        self.ready
            && !self.prefs.orb_hidden
            && !self.orb_in_index()
            && self.guide.is_none()
            && (self.coach.creating.is_some()
                || (self.coach.active_course().is_some()
                    && !self.coach.completed()
                    && self.coach.project == self.pid()))
    }
    pub(super) fn practice_prompt(&self) -> Option<Prompt> {
        self.practice_visible()
            .then(|| self.coach.practice.current.clone())
            .flatten()
    }

    pub(crate) fn practice_failed(&mut self, message: &str) {
        if self.practice_active() {
            self.coach.message = message.to_owned();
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
        if matches!(stage, Stage::Map | Stage::Import)
            && self.ws.corpus.is_empty()
            && (!self.import.active
                || (stage == Stage::Import
                    && self.coach_preview_ready(book.course)
                    && !self.coach_map_ready(book.course)))
            && let Some(mut book) = self.coach.book.take()
        {
            // Closing a preview or changing its mapping only rewinds the
            // local bookmark. Never discard or reload a user's selection.
            book.recover(self);
            self.coach.book = Some(book);
            self.coach.practice.advance();
            self.coach_store(cx);
            return;
        }
        if stage == Stage::Save
            && self
                .coach
                .practice
                .current
                .as_ref()
                .is_some_and(|p| p.action == PracticeOp::Checked)
        {
            // The validation receipt may have closed via Escape or Ctrl+Enter.
            self.coach.practice.checked = true;
        }
        // Merely opening a result table can auto-select the exercise row.
        // Count an explicit selection or a verified trip into its source.
        if (stage != Stage::Inspect || self.analysis.evidence.is_some())
            && self.coach.book.as_ref().is_some_and(|b| b.ready(self))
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
        if !self.practice_visible() {
            return;
        }
        self.practice_reconcile(w, cx);
        let prompt = self.next_prompt(cx);
        if self.coach.practice.update_prompt(prompt, w.viewport_size())
            && let Some(p) = &self.coach.practice.current
        {
            if let Some(editor) = &self.editor {
                if let Some((key, wanted)) = &p.field {
                    editor.reveal_guide_target(key, wanted);
                } else {
                    editor.reveal_guide_target("", "");
                }
            }
            if let Some(Subject::Control(id)) = &p.target {
                self.reveal_dictionary_target(id);
                if let Some(kind) = id.strip_prefix("node-option-")
                    && let Some(e) = &self.editor
                {
                    e.reveal_library_node(kind);
                } else if let Some(node) = id.strip_prefix("tree-") {
                    // The picker also scrolls to the new node at the end of
                    // this layout. Reveal the requested row once it settles.
                    let serial = self.coach.practice.serial;
                    let node = node.to_owned();
                    cx.defer_in(w, move |s, _, cx| {
                        if s.practice_visible() && s.coach.practice.serial == serial {
                            s.graph.reveal_node(&node);
                            cx.notify();
                        }
                    });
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
    }

    pub(super) fn practice_exit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.practice_active() {
            return;
        }
        if let Some(editor) = &self.editor {
            editor.reveal_guide_target("", "");
        }
        self.orb_close(w, cx);
    }

    pub(crate) fn practice_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        if k.key.as_str() != "escape"
            || e.is_held
            || k.modifiers != Modifiers::default()
            || !self.practice_visible()
            || !self.orb_on_page()
            || (self.page == Page::Workflow && self.graph.can_cancel_gesture())
        {
            return false;
        }
        self.practice_exit(w, cx);
        w.prevent_default();
        cx.stop_propagation();
        true
    }

    pub(crate) fn practice_row_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Results
            && matches!(key, "up" | "down" | "home" | "end")
            && self.focus.is_focused(w)
            && let Some(p) = self.practice_prompt()
            && matches!(p.action, PracticeOp::Row(_))
        {
            self.practice_observed(p, w, cx);
        }
    }

    // Called *after* the original GPUI control processes the user gesture.
    // Only advance a bookmark once the real control produced the expected state.
    fn practice_observed(&mut self, p: Prompt, w: &mut Window, cx: &mut Context<Self>) {
        if !self.practice_visible() || p.project != self.pid() || self.coach.creating.is_some() {
            return;
        }
        if self.coach.active_course() != Some(p.course)
            || self.coach.active_stage() != Some(p.stage)
        {
            return;
        }
        use PracticeOp::*;
        match p.action {
            Row(index) if self.grid.items.selected == Some(index) => {
                if p.stage == Stage::Evidence {
                    self.coach.practice.read_document =
                        readout::document_table(self) && readout::selected_keyword(self);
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
    pub(crate) fn practice_copy_overflow(&self) -> Pixels {
        self.coach.orb.scroll.max_offset().y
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
    use super::{PracticeOp, Prompt, Rc, Session, Stage, Subject, px, size};

    #[test]
    fn resizing_reveals_a_clipped_row_once_without_replaying_a_click_or_chasing_scroll() {
        let mut session = Session::default();
        let large = size(px(1280.), px(800.));
        let compact = size(px(724.), px(501.));
        let mut prompt = Prompt {
            project: "transport".into(),
            course: 0,
            stage: Stage::Graph(crate::graph::coach::Step::Tune),
            action: PracticeOp::Control,
            target: Some(Subject::Control("tree-node-filter_terms-1".into())),
            title: "选中「过滤词项」".into(),
            why: String::new(),
            field: None,
        };
        assert!(session.update_prompt(Some(prompt.clone()), large));
        let (serial, pressed) = session.gesture();
        pressed.set(Some(serial));
        assert!(!session.update_prompt(Some(prompt.clone()), large));
        assert_eq!(pressed.get(), Some(serial));
        assert!(session.update_prompt(Some(prompt.clone()), compact));
        assert_eq!(pressed.get(), None);
        assert_ne!(session.serial, serial);
        assert!(!session.update_prompt(Some(prompt.clone()), compact));
        let pending_scroll = session.serial;
        prompt.why = "在左侧节点列表滚动查找。".into();
        assert!(!session.update_prompt(Some(prompt.clone()), compact));
        assert_eq!(session.serial, pending_scroll);
        assert_eq!(session.current.as_ref(), Some(&prompt));
        assert!(session.update_prompt(Some(prompt.clone()), large));
        assert_ne!(session.serial, pending_scroll);
        prompt.target = Some(Subject::Control("edit-node".into()));
        assert!(session.update_prompt(Some(prompt), large));
    }

    #[test]
    fn offscreen_hint_keeps_the_pending_tree_scroll_until_the_wire_target_changes() {
        let mut session = Session::default();
        let view = size(px(724.), px(501.));
        let mut prompt = Prompt {
            project: "batteries".into(),
            course: 1,
            stage: Stage::Graph(crate::graph::coach::Step::Wire),
            action: PracticeOp::Control,
            target: Some(Subject::Port(
                "node-normalize_text-1".into(),
                true,
                "normalized_corpus".into(),
            )),
            title: "点右侧输出「标准化语料」".into(),
            why: String::new(),
            field: None,
        };
        assert!(session.update_prompt(Some(prompt.clone()), view));
        prompt.target = Some(Subject::Control("tree-node-tokenize-1".into()));
        prompt.title = "选中「切词」".into();
        assert!(session.update_prompt(Some(prompt.clone()), view));
        let reveal = session.serial;
        prompt.why = "看不到时，请滚动左侧节点列表。".into();
        assert!(!session.update_prompt(Some(prompt.clone()), view));
        assert_eq!(session.serial, reveal);
        prompt.why.clear();
        assert!(!session.update_prompt(Some(prompt.clone()), view));
        assert_eq!(session.serial, reveal);
        prompt.target = Some(Subject::Port(
            "node-tokenize-1".into(),
            false,
            "corpus_in".into(),
        ));
        assert!(session.update_prompt(Some(prompt), view));
        assert_ne!(session.serial, reveal);
    }

    #[test]
    fn advancing_or_dismissing_invalidates_queued_mouse_receipts() {
        let mut session = Session {
            checked: true,
            read_document: true,
            ..Default::default()
        };
        let (serial, old) = session.gesture();
        old.set(Some(serial));
        session.advance();
        assert_ne!(session.serial, serial);
        assert!(!Rc::ptr_eq(&old, &session.pressed));
        assert_eq!(session.pressed.get(), None);
        assert!(!session.checked && !session.read_document);
    }
}
