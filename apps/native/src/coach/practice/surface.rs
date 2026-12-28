//! The exercise lives in the floating layer. A single transparent proxy on
//! the actual clipped target routes the click through the checked command.
//! Siblings and background windows do not receive mouse or keyboard input.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, ProgressView};
use overview::tutorial::probe;

impl Studio {
    pub(in crate::coach) fn practice_shield(&self) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(|_, w, cx| {
                w.prevent_default();
                cx.stop_propagation()
            })
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    pub(in crate::coach) fn practice_hit(
        &self,
        prompt: Prompt,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(("practice-hit", self.coach.practice.serial as usize))
            .occlude()
            .cursor_pointer()
            .aria_label(prompt.label.clone())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if matches!(e, ClickEvent::Mouse(m) if m.down.click_count>1) {
                    return;
                }
                s.practice_click(&prompt, w, cx);
            }))
    }

    pub(in crate::coach) fn practice_body(
        &self,
        prompt: &Prompt,
        fallback: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let current = self.coach.step_number();
        let total = self
            .coach
            .book
            .as_ref()
            .map_or(lesson::PATH.len() - 1, Bookmark::display_count);
        let name = COURSES.get(prompt.course).map_or("示例", |c| c.name);
        let mut panel = col()
            .w_full()
            .min_w_0()
            .gap(px(9.))
            .px(px(16.))
            .pt(px(10.))
            .pb(px(15.))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(px(9.))
                    .child(bold(name, 13., teal(p)))
                    .child(text(format!("{current} / {total}"), 12., muted(p)))
                    .child(gap())
                    .child(probe(
                        "practice-exit",
                        link("practice-exit", "退出练习", p)
                            .on_click(cx.listener(|s, _, w, cx| s.practice_exit(w, cx))),
                    )),
            )
            .child(
                ProgressView::new(
                    "practice-progress",
                    "练习进度",
                    Some((current - 1) as f32 / total as f32),
                )
                .height(3.)
                .color(p.blue)
                .track(tint(p.blue, 22)),
            )
            .child(self.orb_copy(
                prompt.title.clone(),
                prompt.why.clone(),
                prompt.action == PracticeOp::Problem,
                p,
            ));
        if fallback && prompt.actionable() {
            let expected = prompt.clone();
            panel = panel.child(probe(
                "practice-hit",
                ActionButton::new(
                    ("practice-confirm", self.coach.practice.serial as usize),
                    prompt.label.clone(),
                    cx.listener(move |s, _, w, cx| s.practice_click(&expected, w, cx)),
                )
                .small()
                .style(ButtonStyle::Filled),
            ));
        }
        panel
    }
}

/// Punch a single round opening in the veil using the same contour as
/// the light. The surrounding shade never cuts a square out of a capsule.
pub(in crate::coach) fn dim(
    view: Size<Pixels>,
    hit: Option<Bounds<Pixels>>,
    p: Palette,
    w: &mut Window,
) {
    let area = Bounds::new(point(px(0.), px(0.)), view);
    let band = tint(0x05142d, if p.dark { 51 } else { 36 });
    let Some(b) = hit else {
        w.paint_quad(fill(area, band));
        return;
    };
    let wide = b.size.height > px(95.) || b.size.width > view.width * 0.56;
    let hole = b.dilate(px(if wide { 4.5 } else { 3. }));
    let outer = area.dilate(px(12.));
    let mut path = PathBuilder::fill();
    path.move_to(outer.origin);
    path.line_to(outer.bottom_left());
    path.line_to(outer.bottom_right());
    path.line_to(outer.top_right());
    path.close();
    beacon::contour(&mut path, hole, px(if wide { 16. } else { 21. }));
    if let Ok(path) = path.build() {
        w.paint_path(path, band);
    }
}
