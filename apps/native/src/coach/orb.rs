//! One non-modal assistant for a window. Only the relative position survives
//! in preferences. Project commands always go through the normal Studio APIs.
use super::{
    answers::{self, Answer},
    inspect::Targets,
    placement::ORB,
    *,
};
use gpui_liquid_glass::gpui::component::input::InputEvent;
use std::{cell::Cell, rc::Rc};

mod case_focus;
pub(super) mod pointer;

pub(super) enum Card {
    Home,
    Pick,
    Describe(Subject),
    Reply(Answer),
    Choices(Vec<Goal>),
}
#[derive(Clone, Copy)]
struct Drag {
    origin: Point<Pixels>,
    down: Point<Pixels>,
    location: Point<Pixels>,
    moved: bool,
}
impl Drag {
    fn update(&mut self, pointer: Point<Pixels>, viewport: Size<Pixels>, release: bool) {
        let distance = pointer - self.down;
        self.moved |= distance.magnitude() >= 4.;
        if self.moved {
            self.location = placement::drag(viewport, self.origin + distance, release);
        }
    }
}

/// Keep a suggestion bound to the record or node it was explaining. The
/// workbench stays interactive while the assistant is open. No document or
/// parameter contents are retained here.
#[derive(PartialEq, Eq)]
struct SelectionContext {
    page: Page,
    row: Option<usize>,
    source: String,
    run: String,
    pane: (usize, usize),
}
impl SelectionContext {
    fn current(s: &Studio) -> Self {
        let source = match s.page {
            Page::Workflow => s.graph.selected.clone(),
            Page::Results => s.analysis.key.clone(),
            Page::Dictionary => s.dict.table.clone(),
            Page::History => s.history.artifact_id.clone(),
            _ => String::new(),
        };
        let pane = match s.page {
            Page::History => (s.history.index, s.history.tab),
            Page::Corpus => (usize::from(s.import.active), s.import.file),
            Page::Results => (
                usize::from(s.analysis.quick.is_some()),
                usize::from(s.analysis.evidence.is_some()),
            ),
            _ => (0, 0),
        };
        Self {
            page: s.page,
            source,
            row: s.grid.items.selected,
            run: latest(s).into(),
            pane,
        }
    }
}

#[derive(Default)]
pub(super) struct Orb {
    pub expanded: bool,
    pub(super) explicitly_opened: bool,
    pub card: Option<Card>,
    pub orientation: orientation::Orientation,
    pub focus: Option<FocusHandle>,
    pub menu: bool,
    pub settings: bool,
    pub light: beacon::Light,
    pub(super) pointer: pointer::Guide,
    pub input: Option<Entity<InputState>>,
    pub scroll: ScrollHandle,
    pub targets: Targets,
    // Recomputed before each document render so only the requested details
    // need extra measurements. No screen coordinates survive a page change.
    pub(super) measuring: Option<Subject>,
    pub(super) focused_field: Option<String>,
    pub(super) optics: sphere::Optics,
    anchor: Rc<Cell<Point<Pixels>>>,
    pub(super) previous: Option<FocusHandle>,
    pub scope: Option<orientation::Scene>,
    drag: Option<Drag>,
    picking_from_home: bool,
    pick_focus: Option<FocusHandle>,
    picked_at: Option<Point<Pixels>>,
    context: Option<SelectionContext>,
    repeat_origin: Rc<Cell<Option<Point<Pixels>>>>,
}

impl Orb {
    pub fn rebind(&mut self) {
        // Rebind actions, never the window's expansion, position or motion.
        // Asking for a page introduction in another project is not a request
        // to pin an empty field-help card over the new project's editors.
        self.explicitly_opened = false;
        self.card = None;
        self.previous = None;
        self.context = None;
        self.picked_at = None;
        self.menu = false;
        self.orientation.interrupt();
        self.repeat_origin.set(None);
    }
}

impl Studio {
    pub(super) fn orb_available(&self) -> bool {
        self.ready && !self.prefs.orb_hidden
    }
    pub(super) fn orb_blocked(&self) -> bool {
        self.confirm.active()
            || self.monitor.panel.is_some()
            || self.files.is_some()
            || self.guide.is_some()
            || self.find.as_ref().is_some_and(|f| !f.in_orb())
            || self.chooser_active()
    }
    pub(crate) fn orb_on_page(&self) -> bool {
        !self.orb_blocked() && self.editor.is_none() && self.find.is_none()
    }
    pub(super) fn orb_in_index(&self) -> bool {
        self.find.as_ref().is_some_and(|f| f.in_orb())
    }
    pub(crate) fn orb_enter_index(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_reveal(cx);
        let orb = &mut self.coach.orb;
        if !orb.expanded {
            orb.previous = w.focused(cx);
            orb.expanded = true;
            orb.card = Some(Card::Home);
        }
        orb.menu = false;
        orb.settings = false;
        cx.notify();
    }
    pub(super) fn orb_reveal(&mut self, cx: &mut Context<Self>) {
        if self.prefs.orb_hidden {
            self.prefs.orb_hidden = false;
            self.save_preferences(cx);
        }
    }
    pub(super) fn orb_follow(&mut self) {
        let orb = &mut self.coach.orb;
        orb.expanded = true;
        orb.card = None;
        orb.menu = false;
        orb.settings = false;
        orb.pick_focus = None;
        orb.context = None;
        orb.repeat_origin.set(None);
        orb.picked_at = None;
        reset(&orb.scroll);
    }
    pub(super) fn orb_guiding(&self) -> bool {
        self.coach.orb.expanded
            && self.orb_on_page()
            && self.coach.visible()
            && self.coach.orb.card.is_none()
            && !self.orb_touring()
    }
    pub(crate) fn orb_prepare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.measuring = None;
        if !self.ready {
            return;
        }
        let scope = orientation::Scene::current(self);
        self.reference_observe();
        if self.coach.reference_note.is_some() && self.reference_note().is_none() {
            self.coach.reference_note = None;
        }
        let changed = self.coach.orb.scope != Some(scope);
        if changed {
            // F2 is non-modal. Never leave actions from a stale form or
            // project available when the user navigates behind the card.
            if self.coach.orb.scope.is_some() && self.orb_in_index() {
                self.find = None;
            }
            let orb = &mut self.coach.orb;
            // A manual introduction belongs to its own screen. Opening
            // the next editor must not pin its generic home card.
            if scope.id == "node-params" {
                orb.explicitly_opened = false;
            }
            orb.scope = Some(scope);
            orb.previous = w.focused(cx).filter(|f| orb.focus.as_ref() != Some(f));
            orb.menu = false;
            orb.context = None;
            orb.picked_at = None;
            orb.pick_focus = None;
            if !matches!(orb.card, Some(Card::Home)) {
                orb.card = None;
            }
            reset(&orb.scroll);
        }
        if !self.orb_available() {
            self.coach.orb.drag = None;
            self.coach.orb.optics.hot = false;
            self.coach.orb.targets.reset();
            return;
        }
        self.observe_lesson_input(cx);
        let returning = self.leaving_guided_creation();
        self.short_observe();
        self.personal_update(cx);
        if self.coach.opening.is_some() {
            self.coach.orb.orientation.interrupt();
            self.opening_focus(w, cx);
        } else if self.practice_active() {
            self.practice_prepare(w, cx);
        } else if std::mem::take(&mut self.coach.practice.finished_here) || returning {
            self.coach.orb.orientation.interrupt();
        } else {
            self.orb_orient(scope, changed, w, cx);
        }
        self.measure_intro_column(w.viewport_size());
        self.coach.orb.targets.reset();
        self.coach.orb.focused_field = self
            .editor
            .as_ref()
            .and_then(|editor| editor.orb_focused_field(w, cx));
        // A placeholder about F2 must not cover the settings that someone
        // just opened. Keep real tours and field-specific help, including a
        // manually opened ball and a coach destination reached via search.
        if (scope.id == "node-params"
            || self
                .editor
                .as_ref()
                .is_some_and(|e| e.form.guide_on_request.is_some()))
            && self.passive_node_help()
        {
            self.orb_yield_to_workbench(w, cx);
        }
        // Opening field help gives the card keyboard focus. Once the user
        // returns to editing, follow the live field, not a stale highlight.
        let orb = &mut self.coach.orb;
        if orb.expanded
            && let Some(current) = &orb.focused_field
            && let Some(Card::Describe(Subject::Field(previous))) = &mut orb.card
            && current != previous
        {
            previous.clone_from(current);
            orb.picked_at = None;
            reset(&orb.scroll);
        }
        if self.coach.orb.focus.is_none() {
            self.coach.orb.focus = Some(cx.focus_handle());
        }
        if !self.coach.orb.expanded {
            return;
        }
        if self.coach.orb.card.is_none() && !self.coach.visible() && !self.coach.welcome {
            self.coach.orb.card = Some(Card::Home);
        }
        self.orb_check_selection(w, cx);
        if self.case_step().is_some() {
            self.coach.orb.measuring = self.short_target();
        }
        if self.coach.orb.input.is_none() {
            let input =
                cx.new(|cx| InputState::new(w, cx).placeholder("提问或找操作，如“设置主题”"));
            cx.subscribe_in(&input, w, |s, input, event, w, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) && s.coach.orb.input.as_ref() == Some(input)
                    && s.orb_available()
                    && s.coach.orb.expanded
                    && s.orb_on_page()
                {
                    s.orb_submit(w, cx);
                }
            })
            .detach();
            self.coach.orb.input = Some(input);
        }
    }
    fn orb_check_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(context) = &self.coach.orb.context else {
            return true;
        };
        if *context == SelectionContext::current(self) {
            return true;
        }
        self.orb_show(
            Card::Reply(Answer {
                title: "已切换查看对象".into(),
                body: "上次回答对应之前的内容。重新提问或点「指着问」，查看现在选中的内容。".into(),
                next: None,
            }),
            w,
            cx,
        );
        false
    }

    pub(super) fn orb_show(&mut self, card: Card, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_reveal(cx);
        if !self.coach.orb.expanded || matches!(card, Card::Pick) && !self.orb_keys_owned(w, cx) {
            self.coach.orb.previous = w.focused(cx);
        }
        self.coach.orb.expanded = true;
        self.coach.orb.settings = false;
        self.coach.orb.menu = false;
        self.coach.welcome = false;
        self.coach.orb.orientation.interrupt();
        if !matches!(card, Card::Describe(_)) {
            self.coach.orb.picked_at = None;
        }
        // A button in the old card may be removed by this transition. Never
        // leave keyboard focus on a detached element or a hidden query input.
        if matches!(card, Card::Describe(_)) && self.orb_on_page() {
            w.focus(&self.focus, cx);
        } else if matches!(card, Card::Pick) || !self.orb_input_focused(w, cx) {
            let focus = self
                .coach
                .orb
                .focus
                .get_or_insert_with(|| cx.focus_handle());
            w.focus(focus, cx);
        }
        self.coach.orb.context =
            matches!(card, Card::Reply(_) | Card::Choices(_) | Card::Describe(_))
                .then(|| SelectionContext::current(self));
        self.coach.orb.card = Some(card);
        reset(&self.coach.orb.scroll);
        cx.notify();
    }
    pub(super) fn orb_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_show(Card::Home, w, cx);
    }
    pub(super) fn orb_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.orb_in_index() {
            self.close_finder(w, cx);
        }
        let focused = self.orb_keys_owned(w, cx);
        let previous = self.coach.orb.previous.take();
        self.coach_hide(cx);
        if focused {
            if let Some(files) = &self.files {
                files.restore_focus(previous.as_ref(), w, cx);
            } else if let Some(previous) =
                previous.filter(|p| self.coach.orb.focus.as_ref() != Some(p))
            {
                w.focus(&previous, cx);
            } else if let Some(editor) = &self.editor {
                editor.focus(w, cx);
            } else {
                w.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn orb_keys_owned(&self, w: &Window, cx: &App) -> bool {
        self.coach.orb.expanded
            && !self.orb_in_index()
            && (self.orb_input_focused(w, cx)
                || self
                    .coach
                    .orb
                    .focus
                    .as_ref()
                    .is_some_and(|f| f.contains_focused(w, cx)))
    }
    fn passive_node_help(&self) -> bool {
        let orb = &self.coach.orb;
        orb.expanded
            && !orb.explicitly_opened
            && !orb.settings
            && !orb.menu
            && matches!(orb.card, None | Some(Card::Home))
            && self.coach.opening.is_none()
            && !self.orb_touring()
            && !self.orb_in_index()
            && !self.coach.visible()
            && !self.short_active()
            && !self.has_reference_advice()
            && self.coach.message.is_empty()
            && orb.focused_field.is_none()
            && self
                .editor
                .as_ref()
                .is_some_and(|e| e.coach_index().is_none() && e.coach_hint().is_none())
    }
    /// Let a chart or its evidence use the whole viewport. Keep a course,
    /// an explicit question or a tour visible until the reader dismisses it.
    pub(crate) fn orb_yield_to_figure(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach.visible()
            && !self.coach.welcome
            && self.coach.opening.is_none()
            && !self.orb_touring()
            && matches!(self.coach.orb.card, None | Some(Card::Home))
        {
            self.orb_yield_to_workbench(w, cx);
        }
    }
    /// Give a direct manipulation gesture the workspace. This is temporary,
    /// unlike dismissing a course: keep the welcome choices, goal and progress.
    pub(crate) fn orb_yield_to_workbench(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach.orb.expanded || self.practice_active() || self.orb_in_index() {
            return;
        }
        if self.orb_keys_owned(w, cx) {
            w.focus(&self.focus, cx);
        }
        let orb = &mut self.coach.orb;
        orb.orientation.interrupt();
        orb.expanded = false;
        orb.explicitly_opened = false;
        orb.settings = false;
        orb.menu = false;
        orb.previous = None;
        cx.notify();
    }
    pub(super) fn orb_toggle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.orb_available() {
            return;
        }
        if self.practice_active() {
            self.practice_exit(w, cx);
            return;
        }
        self.coach.orb.explicitly_opened = !self.coach.orb.expanded;
        if self.coach.orb.expanded {
            self.orb_close(w, cx);
        } else if self.orb_on_page() && (self.coach.welcome || self.coach.visible()) {
            self.coach.orb.expanded = true;
            cx.notify();
        } else if self.orb_blocked() {
            self.orb_home(w, cx);
        } else if let Some(editor) = &self.editor {
            let card = editor
                .orb_focused_field(w, cx)
                .map_or(Card::Home, |key| Card::Describe(Subject::Field(key)));
            self.orb_show(card, w, cx);
        } else if self.coach.book.as_ref().is_some_and(|b| {
            b.stage() != Stage::Complete && (b.track != Track::Example || !b.closed)
        }) {
            self.coach_resume(w, cx);
        } else {
            self.orb_home(w, cx);
        }
    }
    pub(super) fn orb_pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.picking_from_home = self.coach.orb.card.is_some() || !self.coach.visible();
        // A transient action button is not a valid focus destination once the
        // pick overlay replaces the card. Preserve fields and the query input.
        self.coach.orb.pick_focus =
            if !self.coach.orb.picking_from_home || self.orb_input_focused(w, cx) {
                w.focused(cx)
            } else {
                self.coach.orb.focus.clone()
            };
        self.orb_show(Card::Pick, w, cx);
    }
    pub(super) fn orb_cancel_pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let prior = self.coach.orb.pick_focus.take();
        if self.coach.orb.picking_from_home {
            self.orb_home(w, cx);
        } else {
            self.orb_follow();
            cx.notify();
        }
        if let Some(prior) = prior {
            w.focus(&prior, cx);
        }
    }
    pub(crate) fn orb_input_focused(&self, w: &Window, cx: &App) -> bool {
        self.coach
            .orb
            .input
            .as_ref()
            .is_some_and(|input| input.focus_handle(cx).is_focused(w))
    }
    pub(crate) fn orb_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.coach.opening.is_some() {
            self.opening_key(e, w, cx);
            return true;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if self.practice_active() {
            return false;
        }
        let pressed = key == "f1" && m.shift && !m.control && !m.platform && !m.alt;
        if pressed || key == "f2" {
            self.orb_reveal(cx);
        }
        if !self.orb_available() || self.orb_in_index() {
            return false;
        }
        let pick = matches!(self.coach.orb.card, Some(Card::Pick));
        if self.files.is_some() && key == "f2" && m == Modifiers::default() && !pick {
            if !e.is_held {
                self.orb_home(w, cx);
            }
        } else if key == "f2"
            && !m.control
            && !m.alt
            && !pick
            && self.orb_keys_owned(w, cx)
            && !self.orb_blocked()
        {
            if !e.is_held {
                if self.editor.is_some() {
                    self.find_fields(w, cx);
                } else {
                    self.coach_index(w, cx);
                }
            }
        } else if self.coach.orb.drag.is_some() && key == "escape" {
            self.coach.orb.drag = None;
        } else if pick {
            // No keyboard action can slip through the one-shot pointer shield.
            if !e.is_held && (pressed || key == "escape") {
                self.orb_cancel_pick(w, cx);
            }
        } else if pressed {
            if !e.is_held {
                if self.confirm.active()
                    || self.guide.is_some()
                    || self.find.as_ref().is_some_and(|f| !f.in_orb())
                {
                    // These layers deliberately expose no underlying hit targets.
                    self.orb_home(w, cx);
                } else if let Some(id) = self
                    .editor
                    .as_ref()
                    .and_then(|e| e.orb_focused_field(w, cx))
                {
                    self.orb_show(Card::Describe(Subject::Field(id)), w, cx);
                } else {
                    self.orb_pick(w, cx);
                }
            }
        } else if key == "escape"
            && (self.orb_keys_owned(w, cx)
                || self.orb_on_page()
                    && self.focus.is_focused(w)
                    && matches!(
                        self.coach.orb.card,
                        Some(Card::Describe(_) | Card::Reply(_) | Card::Choices(_))
                    ))
        {
            if !e.is_held {
                if self.coach.orb.settings || self.coach.orb.menu {
                    self.coach.orb.settings = false;
                    self.coach.orb.menu = false;
                } else if self.coach.visible()
                    && self.coach.orb.card.is_some()
                    && self.orb_on_page()
                {
                    self.orb_follow();
                    w.focus(&self.focus, cx);
                } else {
                    self.orb_close(w, cx);
                }
            }
        } else {
            return false;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
        true
    }
    pub(super) fn orb_submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.coach.orb.input.clone() else {
            return;
        };
        if !self.orb_on_page() {
            return;
        }
        let query = input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            input.update(cx, |t, cx| t.focus(w, cx));
            return;
        }
        // Typing or pressing Enter only produces an explanation or suggestions.
        // Explicit buttons below are the only path into normal command dispatch.
        let card = if query.len() > 768 {
            Card::Reply(Answer {
                title: "缩短问题再试".into(),
                body: "可以用简短的功能名、字段名或参数名提问。".into(),
                next: None,
            })
        } else if let Some(answer) = answers::answer(self, &query) {
            Card::Reply(answer)
        } else {
            let matches = self.orb_suggestions(&query);
            if matches.is_empty() {
                Card::Reply(Answer {
                    title: "暂时没找到对应操作".into(),
                    body: format!(
                        "{}也可点「指着问」后选一个控件。",
                        super::language::hint(self.page)
                    ),
                    next: None,
                })
            } else {
                Card::Choices(matches)
            }
        };
        self.orb_show(card, w, cx);
    }
    pub(super) fn orb_use_column(
        &mut self,
        what: &Subject,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Subject::Column(key, row) = what else {
            return;
        };
        if self.busy.is_some()
            || self.grid.job.is_some()
            || !self.orb_available()
            || !self.orb_on_page()
            || !self.orb_check_selection(w, cx)
            || self
                .coach
                .orb
                .targets
                .bounds_of(what, self.coach.orb.picked_at)
                .is_none()
        {
            return;
        }
        if let Some(at) = row {
            if !self.select_grid_row(*at, w, cx) {
                return;
            }
        } else {
            w.focus(&self.focus, cx);
            self.sort_grid_column(key, cx);
        }
        self.orb_follow();
        cx.notify();
    }

    pub(super) fn orb_start(
        &mut self,
        goal: Goal,
        execute: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.orb_available()
            || !self.orb_on_page()
            || self.busy.is_some()
            || !self.orb_check_selection(w, cx)
        {
            return;
        }
        self.coach_select(goal, w, cx);
        if execute {
            self.coach_do(w, cx)
        } else {
            self.coach_locate(w, cx)
        }
    }

    fn orb_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let origin = self.coach.orb.anchor.get();
        self.coach.orb.drag = Some(Drag {
            origin,
            down: e.position,
            location: origin,
            moved: false,
        });
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    fn orb_move(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.coach.orb.drag {
            if e.pressed_button == Some(MouseButton::Left) {
                drag.update(e.position, w.viewport_size(), false);
            } else {
                self.coach.orb.drag = None
            }
            cx.stop_propagation();
            cx.notify();
        } else {
            w.refresh();
        }
    }
    fn orb_up(&mut self, e: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.coach.orb.drag.take() else {
            return;
        };
        drag.update(e.position, w.viewport_size(), true);
        if drag.moved {
            self.prefs.orb_position = Some(placement::relative(w.viewport_size(), drag.location));
            self.save_preferences(cx);
        } else {
            self.coach_toggle(w, cx);
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
    }

    fn orb_sphere(&mut self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let held = self.coach.orb.drag.is_some();
        let open = self.coach.orb.expanded;
        let face = self.coach.orb.optics.lens(held, p, w, cx);
        tap("textflow-orb")
            .aria_label(if open {
                "收起操作精灵"
            } else {
                "打开操作精灵"
            })
            .relative()
            .rounded_full()
            .size(px(ORB))
            .occlude()
            .when(held, |d| d.cursor(CursorStyle::ClosedHand))
            .child(face)
            .when(!held && !open, |d| {
                d.tooltip(|w, cx| Tooltip::new("操作精灵 · 点击打开，拖动移位").build(w, cx))
            })
            .on_hover(cx.listener(|s, hot: &bool, _, cx| {
                if s.coach.orb.optics.hot != *hot {
                    s.coach.orb.optics.hot = *hot;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::orb_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::orb_up))
            .on_mouse_move(cx.listener(Self::orb_move))
            .on_click(cx.listener(|s, event: &ClickEvent, w, cx| {
                if !matches!(event, ClickEvent::Mouse(_)) {
                    s.coach_toggle(w, cx)
                }
            }))
    }
    fn orb_drag_shield(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor(CursorStyle::ClosedHand)
            .on_mouse_move(cx.listener(Self::orb_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::orb_up))
            .on_mouse_exit(cx.listener(|s, _, _, cx| {
                if s.coach.orb.drag.take().is_some() {
                    cx.notify()
                }
            }))
    }
    fn orb_pick_shield(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_move(|_, w, _| w.refresh())
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation()
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, w, cx| {
                    let subject = s.coach.orb.targets.hit(e.position).map(|hit| hit.what);
                    let next = subject.map_or_else(
                        || {
                            if s.editor.is_some() {
                                Card::Home
                            } else {
                                Card::Reply(Answer {
                                    title: "这里没有单独的说明".into(),
                                    body: "再点「指着问」，选择按钮、字段、表格或工作流节点。也可以直接输入想做的事。".into(),
                                    next: None,
                                })
                            }
                        },
                        Card::Describe,
                    );
                    s.coach.orb.picked_at = Some(e.position);
                    s.coach.orb.repeat_origin.set(Some(e.position));
                    s.orb_show(next, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, w, cx| {
                    s.orb_cancel_pick(w, cx);
                    w.prevent_default();
                    cx.stop_propagation()
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    pub(crate) fn orb_layer(&mut self, p: Palette, w: &Window, cx: &Context<Self>) -> Option<Div> {
        if let Some(tour) = self.coach.opening.filter(|_| self.orb_available()) {
            return Some(self.opening_layer(tour, p, w, cx));
        }
        // The whole corpus drop zone must accept the drag, including the
        // space normally covered by the card. Keep its state for drag exit.
        if !self.orb_available() || (self.accepts_files() && cx.has_active_drag()) {
            return None;
        }
        let viewport = w.viewport_size();
        let saved = self.prefs.orb_position;
        let drag = self.coach.orb.drag;
        let moving = drag.is_some_and(|d| d.moved);
        let auto_dock = !self.coach.orb.expanded && !moving && saved.is_none();
        let pick = matches!(self.coach.orb.card, Some(Card::Pick));
        let practice = self.practice_prompt();
        let case_step = self.case_step();
        let reading = case_step.is_some() && self.case_reading();
        let pointer = self.coach.orb.pointer.clone();
        let selected_record = self.grid.items.selected;
        let observing = practice.is_some();
        let demonstrate = !moving
            && !pick
            && !reading
            && !cx.reduce_motion()
            && (observing
                || case_step.is_some()
                || self.short_context()
                || self.reference_navigation()
                || self.welcome_target().is_some()
                || self.reference_active()
                || self.coach.lesson());
        let confirming = self.practice_active() && self.confirm.active();
        let tour = self.coach.orb.orientation.target();
        let explaining = tour.is_some() && self.orb_touring();
        let active = self.coach.orb.expanded
            && !self.coach.orb.settings
            && !self.coach.orb.menu
            && !self.orb_in_index();
        let description = if let Some(prompt) = &practice {
            prompt.target.clone()
        } else if !active {
            None
        } else if tour.is_some() {
            tour
        } else if case_step.is_some() {
            self.coach.orb.measuring.clone()
        } else {
            match &self.coach.orb.card {
                Some(Card::Describe(what)) => Some(what.clone()),
                Some(Card::Home) | None if self.editor.is_some() || !self.coach.welcome => {
                    self.short_target().or_else(|| self.reference_target())
                }
                _ if self.reference_navigation() => Some(Subject::Page(Page::Projects)),
                _ if self.coach.welcome => {
                    self.welcome_target().map(|id| Subject::Control(id.into()))
                }
                _ => None,
            }
        };
        let show_primary =
            active && (self.orb_guiding() && !self.coach.welcome || self.editor.is_some());
        let light = self.coach.orb.light.clone();
        let fallback = self.modal_tooltip.clone();
        let repeat_origin = self.coach.orb.repeat_origin.clone();
        let entries = self.coach.orb.targets.clone();
        let arrow_obstacles = entries.clone();
        let focused_field = self.coach.orb.focused_field.clone();
        let search =
            (self.orb_on_page() && self.search.focus_handle(cx).is_focused(w)).then(|| {
                let id = if self.page == Page::Projects {
                    "project-search"
                } else {
                    "grid-search"
                };
                Subject::Control(id.into())
            });
        let picked_at = self.coach.orb.picked_at;
        let anchor = self.coach.orb.anchor.clone();
        let mut orb = self.orb_sphere(p, w, cx).into_any_element();
        let mut panel = self
            .orb_panel(p, w, cx, practice.as_ref())
            .map(IntoElement::into_any_element);
        let gesture = self.coach.practice.gesture();
        let studio = cx.weak_entity();
        let mut layer = div().absolute().inset_0();
        if pick {
            layer = layer.child(self.orb_pick_shield(cx));
        }
        // Lay this out *after* the document/dialog in this frame. Measuring
        // the real content keeps avoidance correct at nonintegral DPI and
        // after line wrapping, without reserving any space on the page.
        layer = layer.child(
            canvas(
                move |_, w, cx| {
                    let selected = description.or_else(|| {
                        if !observing && case_step.is_none() && show_primary && !pick {
                            entries.priority()
                        } else {
                            None
                        }
                    });
                    let mut avoid = entries.obstacles(
                        selected.as_ref().or(search.as_ref()),
                        picked_at,
                        pick,
                        focused_field.as_deref(),
                    );
                    if case_step.is_some() {
                        case_focus::protect(&entries, &mut avoid);
                    }
                    // A lesson may still point elsewhere when Ctrl+F puts
                    // the caret in the search box on the underlying page.
                    if let Some(input) = search.as_ref().and_then(|s| entries.bounds_of(s, None)) {
                        avoid.actions.push(input);
                    }
                    #[cfg(feature = "capture")]
                    if !avoid.content.is_empty() {
                        gpui_liquid_glass::capture::record("orb-reading-areas", &avoid.content, cx);
                    }
                    #[cfg(feature = "capture")]
                    if !avoid.numbers.is_empty() {
                        gpui_liquid_glass::capture::record(
                            "result-number-columns",
                            &avoid.numbers,
                            cx,
                        );
                    }
                    if confirming {
                        // Match the shared 334 px confirmation sheet, including its actions.
                        let center = point(viewport.width * 0.5, viewport.height * 0.5);
                        let half = point(px(178.), px(174.));
                        avoid.target =
                            Some(Bounds::new(center - half, size(half.x * 2., half.y * 2.)));
                    }
                    if explaining {
                        // Keep Next within reach. Unrelated rows, transient notices
                        // and buttons elsewhere should not push a tour across the window.
                        avoid.other.clear();
                    }
                    let focus = if reading {
                        selected.as_ref().and_then(|target| {
                            case_focus::resolve(&entries, target, selected_record)
                        })
                    } else {
                        None
                    };
                    let hovered = if reading {
                        avoid.target = focus.as_ref().map(|f| f.padded());
                        selected.zip(focus.as_ref().map(|f| f.area()))
                    } else if pick {
                        entries
                            .hit(w.mouse_position())
                            .map(|hit| (hit.what, hit.bounds))
                    } else {
                        selected.and_then(|subject| {
                            Some((subject.clone(), entries.bounds_of(&subject, picked_at)?))
                        })
                    };
                    let mut hovered = hovered.filter(|(_, b)| {
                        !observing || b.size.width >= px(12.) && b.size.height >= px(12.)
                    });
                    if moving {
                        avoid = placement::Obstacles::default();
                    }
                    // With no active task, keep the card clear of the form's
                    // commit control even when another reading area is closer.
                    let home = drag
                        .filter(|d| d.moved)
                        .map_or_else(|| placement::orb(viewport, saved), |d| d.location);
                    // Only the unparked launcher uses the spare toolbar space.
                    // Honor a saved position until it would block a real action
                    // or the user's current selection.
                    let home =
                        if auto_dock && let Some(at) = entries.table_dock(viewport, home, &avoid) {
                            at
                        } else if !moving && (saved.is_none() || avoid.obstructed(home)) {
                            placement::clear_orb(viewport, home, &avoid)
                        } else {
                            home
                        };
                    let max = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
                    let hit = if observing {
                        let hole = hovered.as_ref().map(|(_, b)| *b);
                        #[cfg(feature = "capture")]
                        if let Some(bounds) = hole {
                            gpui_liquid_glass::capture::record("practice-hit", &[bounds], cx);
                        }
                        practice::observe_target(viewport, hole, w)
                    } else {
                        None
                    };
                    let mut card_bounds = None;
                    let at = if let Some(card) = &mut panel {
                        let measured = card.layout_as_root(max, w, cx);
                        // Aiming at a control cannot make the pick prompt chase the mouse.
                        if pick {
                            avoid.other.clear()
                        }
                        let (ball, origin) = if let (Some(focus), Some((_, area))) =
                            (focus.as_ref().filter(|_| !moving), &mut hovered)
                        {
                            let (ball, card, actual) =
                                focus.place(viewport, home, measured, &mut avoid);
                            *area = actual;
                            (ball, card)
                        } else {
                            placement::place(viewport, home, measured, &avoid)
                        };
                        let origin = w.pixel_snap_point(origin);
                        card_bounds = Some(Bounds::new(origin, measured));
                        if pick || Bounds::new(origin, measured).contains(&w.mouse_position()) {
                            w.set_tooltip(fallback.clone());
                        }
                        card.prepaint_at(origin, w, cx);
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record(
                            "coach-panel",
                            &[Bounds::new(origin, measured)],
                            cx,
                        );
                        ball
                    } else {
                        home
                    };
                    let at = w.pixel_snap_point(at);
                    if Bounds::new(at, size(px(ORB), px(ORB))).contains(&w.mouse_position()) {
                        w.set_tooltip(fallback);
                    }
                    anchor.set(at);
                    orb.prepaint_as_root(at, max, w, cx);
                    #[cfg(feature = "capture")]
                    {
                        let frames = [Bounds::new(at, size(px(ORB), px(ORB)))];
                        gpui_liquid_glass::capture::record("coach-open", &frames, cx);
                        if let Some(b) = entries.bounds_of(&Subject::Control("import".into()), None)
                        {
                            gpui_liquid_glass::capture::record("orb-file-picker", &[b], cx);
                        }
                        if let Some(b) = entries.bounds_of(&Subject::Reading, None) {
                            gpui_liquid_glass::capture::record("orb-reading", &[b], cx);
                        }
                        if let Some((_, b)) = &hovered {
                            gpui_liquid_glass::capture::record("orb-highlight", &[*b], cx);
                            if let Some(focus) = focus {
                                if let Some(row) = focus.pair {
                                    gpui_liquid_glass::capture::record(
                                        "case-preview-row",
                                        &[row],
                                        cx,
                                    );
                                }
                                gpui_liquid_glass::capture::record(
                                    "case-source",
                                    &[focus.source],
                                    cx,
                                );
                                gpui_liquid_glass::capture::record("case-focus", &[*b], cx);
                            }
                        }
                    }
                    (orb, panel, hovered, hit, card_bounds, at)
                },
                move |screen, (mut orb, panel, hovered, hit, card_bounds, at), w, cx| {
                    // The first mouse-up removes the picker. Swallow only repeats
                    // belonging to that same physical double/triple click, so a
                    // double-click on a node or row cannot open its editor.
                    if let Some(at) = repeat_origin.get() {
                        guard_repeat_click(w, at, repeat_origin);
                    }
                    let cue = hovered.clone();
                    if let (Some(step), Some(card)) = (case_step, card_bounds) {
                        let ball = Bounds::new(at, size(px(ORB), px(ORB)));
                        opening::light::case(
                            screen,
                            hovered.map(|(_, b)| b),
                            step,
                            reading,
                            [card, ball],
                            &arrow_obstacles,
                            w,
                        );
                    } else {
                        light.paint(hovered, p, w, cx);
                    }
                    pointer.paint(
                        cue.as_ref()
                            .filter(|_| demonstrate && active && !explaining),
                        at + point(px(ORB * 0.5), px(ORB * 0.5)),
                        card_bounds,
                        w,
                        cx,
                    );
                    if let Some(prompt) = practice {
                        practice::watch(w, hit, studio, prompt, gesture);
                    }
                    if let Some(mut card) = panel {
                        card.paint(w, cx)
                    }
                    orb.paint(w, cx)
                },
            )
            .absolute()
            .inset_0(),
        );
        if drag.is_some() {
            layer = layer.child(self.orb_drag_shield(cx))
        }
        Some(self.dissolve_opening(layer, case_step, w, cx))
    }
}
fn guard_repeat_click(w: &mut Window, at: Point<Pixels>, origin: Rc<Cell<Option<Point<Pixels>>>>) {
    let armed = origin.clone();
    w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
        if phase != DispatchPhase::Capture || origin.get().is_none() {
            return;
        }
        if e.button == MouseButton::Left && e.click_count > 1 && (e.position - at).magnitude() <= 8.
        {
            w.prevent_default();
            cx.stop_propagation();
        } else {
            // A fresh click, even on the same control, always works.
            origin.set(None);
        }
    });
    w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
        if phase == DispatchPhase::Capture && e.button == MouseButton::Left && armed.get().is_some()
        {
            w.prevent_default();
            cx.stop_propagation();
        }
    });
}

#[cfg(feature = "capture")]
impl Studio {
    pub(crate) fn orb_control_sample(
        &self,
        choose: impl Fn(&Subject) -> bool,
    ) -> Option<(Subject, Bounds<Pixels>)> {
        self.coach.orb.targets.example(choose)
    }
    pub(crate) fn orb_query_input(&self) -> Option<Entity<InputState>> {
        self.coach.orb.input.clone()
    }
    pub(crate) fn orb_readout(&self) -> Option<(Option<Subject>, String)> {
        match self.coach.orb.card.as_ref()? {
            Card::Describe(subject) => self
                .orb_describe(subject)
                .map(|a| (Some(subject.clone()), a.body)),
            Card::Reply(a) => Some((None, a.body.clone())),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Drag, point, px, size};
    #[test]
    fn jitter_is_a_click_but_a_drag_back_is_not() {
        let v = size(px(724.), px(501.));
        let origin = point(px(202.), px(214.));
        let down = origin + point(px(23.), px(25.));
        let mut d = Drag {
            origin,
            down,
            location: origin,
            moved: false,
        };
        d.update(down + point(px(2.), px(2.)), v, false);
        assert!(!d.moved);
        d.update(down + point(px(6.), px(0.)), v, false);
        assert!(d.moved);
        d.update(down, v, true);
        assert!(d.moved);
        assert_eq!(d.location, origin);
    }
}
