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
    pub card: Option<Card>,
    pub input: Option<Entity<InputState>>,
    pub scroll: ScrollHandle,
    pub targets: Targets,
    optics: sphere::Optics,
    anchor: Rc<Cell<Point<Pixels>>>,
    previous: Option<FocusHandle>,
    scope: Option<(Page, bool)>,
    drag: Option<Drag>,
    picking_from_home: bool,
    pick_focus: Option<FocusHandle>,
    picked_at: Option<Point<Pixels>>,
    context: Option<SelectionContext>,
    repeat_origin: Rc<Cell<Option<Point<Pixels>>>>,
}

impl Studio {
    fn orb_available(&self) -> bool {
        self.ready
            && !self.coach.welcome
            && !self.confirm.active()
            && self.find.is_none()
            && self.guide.is_none()
            && self.monitor.panel.is_none()
    }
    pub(super) fn orb_follow(&mut self) {
        self.coach.orb.card = None;
        self.coach.orb.previous = None;
        self.coach.orb.pick_focus = None;
        self.coach.orb.context = None;
        self.coach.orb.repeat_origin.set(None);
        self.coach.orb.picked_at = None;
        reset(&self.coach.orb.scroll);
    }
    pub(super) fn orb_guiding(&self) -> bool {
        self.editor.is_none() && self.coach.visible() && self.coach.orb.card.is_none()
    }
    pub(crate) fn orb_prepare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let scope = (self.page, self.editor.is_some());
        self.coach.orb.targets.reset();
        if self.coach.orb.scope != Some(scope) {
            self.orb_follow();
            self.coach.orb.scope = Some(scope);
            self.coach.orb.drag = None;
            self.coach.orb.input = None;
        }
        if !self.orb_available() {
            self.coach.orb.drag = None;
            self.coach.orb.optics.hot = false;
            return;
        }
        self.orb_check_selection(w, cx);
        if self.coach.orb.input.is_none() && self.coach.orb.card.is_some() && self.editor.is_none()
        {
            let input =
                cx.new(|cx| InputState::new(w, cx).placeholder("提问或找操作，如“设置主题”"));
            cx.subscribe_in(&input, w, |s, input, event, w, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && s.coach.orb.input.as_ref() == Some(input)
                    && s.orb_available()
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
        self.coach.pause();
        if self.coach.orb.card.is_none() {
            self.coach.orb.previous = w.focused(cx);
        }
        if !matches!(card, Card::Describe(_)) {
            self.coach.orb.picked_at = None;
        }
        // A button in the old card may be removed by this transition. Never
        // leave keyboard focus on a detached element or a hidden query input.
        if matches!(card, Card::Pick) || (self.editor.is_none() && !self.orb_input_focused(w, cx)) {
            w.focus(&self.focus, cx);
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
        let previous = self.coach.orb.previous.take();
        let editing = self.editor.is_some();
        let focused = self.orb_input_focused(w, cx) || self.focus.is_focused(w) || !editing;
        self.orb_follow();
        if !editing && self.coach.visible() {
            self.coach_hide(w, cx);
        } else if focused {
            w.focus(previous.as_ref().unwrap_or(&self.focus), cx);
        }
        cx.notify();
    }
    pub(super) fn orb_toggle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.orb_available() {
            return;
        }
        if self.coach.orb.card.is_some() || self.orb_guiding() {
            self.orb_close(w, cx);
        } else if let Some(editor) = &self.editor {
            let card = editor
                .orb_focused_field(w, cx)
                .map_or(Card::Home, |key| Card::Describe(Subject::Field(key)));
            self.orb_show(card, w, cx);
        } else if self
            .coach
            .book
            .as_ref()
            .is_some_and(|b| b.stage() != Stage::Complete)
        {
            self.coach_resume(w, cx);
        } else {
            self.orb_home(w, cx);
        }
    }
    pub(super) fn orb_pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.picking_from_home = self.coach.orb.card.is_some();
        // A transient action button is not a valid focus destination once the
        // pick overlay replaces the card. Preserve fields and the query input.
        self.coach.orb.pick_focus =
            if !self.coach.orb.picking_from_home || self.orb_input_focused(w, cx) {
                w.focused(cx)
            } else {
                Some(self.focus.clone())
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
        if !self.orb_available() {
            return false;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let pick = matches!(self.coach.orb.card, Some(Card::Pick));
        let pressed = key == "f1" && m.shift && !m.control && !m.platform && !m.alt;
        if self.coach.orb.drag.is_some() && key == "escape" {
            self.coach.orb.drag = None;
        } else if pick {
            // No keyboard action can slip through the one-shot pointer shield.
            if !e.is_held && (pressed || key == "escape") {
                self.orb_cancel_pick(w, cx);
            }
        } else if pressed {
            if !e.is_held {
                if let Some(id) = self
                    .editor
                    .as_ref()
                    .and_then(|e| e.orb_focused_field(w, cx))
                {
                    self.orb_show(Card::Describe(Subject::Field(id)), w, cx);
                } else {
                    self.orb_pick(w, cx);
                }
            }
        } else if key == "escape" && self.coach.orb.card.is_some() {
            if !e.is_held {
                if self.coach.visible() && self.editor.is_none() {
                    if self.orb_input_focused(w, cx) {
                        w.focus(&self.focus, cx)
                    }
                    self.orb_follow();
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
                Card::Reply(Answer{
                    title:"暂时没找到对应操作".into(),
                    body:"试试「为什么不能运行」「设置线程数」，或点「指着问」后选一个控件。也可以在全部操作里按页面查找。".into(),next:None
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
            || self.editor.is_some()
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
        let open = self.orb_guiding() || self.coach.orb.card.is_some();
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
        if !self.orb_available() {
            return None;
        }
        let viewport = w.viewport_size();
        let saved = self.prefs.orb_position;
        let drag = self.coach.orb.drag;
        let moving = drag.is_some_and(|d| d.moved);
        let pick = matches!(self.coach.orb.card, Some(Card::Pick));
        let description = match &self.coach.orb.card {
            Some(Card::Describe(what)) => Some(what.clone()),
            _ => None,
        };
        let repeat_origin = self.coach.orb.repeat_origin.clone();
        let entries = self.coach.orb.targets.clone();
        let picked_at = self.coach.orb.picked_at;
        let anchor = self.coach.orb.anchor.clone();
        let mut orb = self.orb_sphere(p, w, cx).into_any_element();
        let mut panel = if moving {
            None
        } else {
            self.orb_panel(p, w, cx).map(IntoElement::into_any_element)
        };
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
                    let mut avoid = entries.obstacles(description.as_ref(), picked_at, pick);
                    let hovered = if pick {
                        entries.hit(w.mouse_position()).map(|hit| hit.bounds)
                    } else {
                        description
                            .as_ref()
                            .and_then(|sub| entries.bounds_of(sub, picked_at))
                    };
                    let home = drag
                        .filter(|d| d.moved)
                        .map_or_else(|| placement::orb(viewport, saved), |d| d.location);
                    // Derive a single resting spot for both the collapsed orb and
                    // its open card. User-placed positions take precedence.
                    let home = if !moving && saved.is_none() {
                        placement::clear_orb(viewport, home, &avoid)
                    } else {
                        home
                    };
                    let max = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
                    let at = if let Some(card) = &mut panel {
                        let measured = card.layout_as_root(max, w, cx);
                        // Aiming at a control cannot make the pick prompt chase the mouse.
                        if pick {
                            avoid.clear()
                        }
                        let (ball, origin) = placement::place(viewport, home, measured, &avoid);
                        let origin = w.pixel_snap_point(origin);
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
                    anchor.set(at);
                    orb.prepaint_as_root(at, max, w, cx);
                    #[cfg(feature = "capture")]
                    {
                        let frames = [Bounds::new(at, size(px(ORB), px(ORB)))];
                        gpui_liquid_glass::capture::record("coach-open", &frames, cx);
                        if let Some(b) = entries.bounds_of(&Subject::Reading, None) {
                            gpui_liquid_glass::capture::record("orb-reading", &[b], cx);
                        }
                        if let Some(b) = hovered {
                            gpui_liquid_glass::capture::record("orb-highlight", &[b], cx);
                        }
                    }
                    (orb, panel, hovered)
                },
                move |_, (mut orb, panel, hovered), w, cx| {
                    // The first mouse-up removes the picker. Swallow only repeats
                    // belonging to that same physical double/triple click, so a
                    // double-click on a node or row cannot open its editor.
                    if let Some(at) = repeat_origin.get() {
                        guard_repeat_click(w, at, repeat_origin);
                    }
                    if let Some(b) = hovered {
                        let r = px(7.).min(b.size.height * 0.35);
                        let b = b.dilate(px(1.));
                        w.paint_quad(
                            fill(b, tint(teal(p), if pick { 23 } else { 12 })).corner_radii(r),
                        );
                        w.paint_quad(
                            outline(b, rgb(teal(p)), BorderStyle::Solid)
                                .border_widths(px(1.6))
                                .corner_radii(r),
                        );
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
        Some(layer)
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
