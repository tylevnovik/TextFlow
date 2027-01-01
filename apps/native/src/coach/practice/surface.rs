//! The real controls own their gestures. Observe clicks on the current
//! target without blocking the workbench, including when it scrolls away.
use super::*;
use gpui_liquid_glass::ProgressView;
use overview::tutorial::probe;

fn visible_target(view: Size<Pixels>, hit: Option<Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
    let area = Bounds::new(point(px(0.), px(0.)), view);
    hit.map(|b| b.intersect(&area))
        .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
}

/// Use this frame's geometry. GPUI excludes portions covered by the orb.
pub(in crate::coach) fn observe_target(
    view: Size<Pixels>,
    hit: Option<Bounds<Pixels>>,
    w: &mut Window,
) -> Option<Hitbox> {
    visible_target(view, hit).map(|b| w.insert_hitbox(b, HitboxBehavior::Normal))
}

impl Session {
    pub(in crate::coach) fn gesture(&self) -> (u64, Rc<Cell<Option<u64>>>) {
        (self.serial, self.pressed.clone())
    }
}

pub(in crate::coach) fn watch(
    w: &mut Window,
    target: Option<Hitbox>,
    studio: WeakEntity<Studio>,
    prompt: Prompt,
    (serial, pressed): (u64, Rc<Cell<Option<u64>>>),
) {
    let down = pressed.clone();
    let hit = target.clone();
    w.on_mouse_event(move |e: &MouseDownEvent, phase, w, _| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let on_target =
            e.button == MouseButton::Left && hit.as_ref().is_some_and(|h| h.is_hovered(w));
        down.set(on_target.then_some(serial));
    });
    w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
        if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
            return;
        }
        if pressed.take() != Some(serial) || !target.as_ref().is_some_and(|h| h.is_hovered(w)) {
            return;
        }
        let studio = studio.clone();
        let session = pressed.clone();
        let observed = prompt.clone();
        w.defer(cx, move |w, cx| {
            let _ = studio.update(cx, |s, cx| {
                if Rc::ptr_eq(&session, &s.coach.practice.pressed)
                    && serial == s.coach.practice.serial
                {
                    s.practice_observed(observed, w, cx);
                }
            });
        });
    });
}

impl Studio {
    pub(in crate::coach) fn practice_body(
        &self,
        prompt: &Prompt,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let creating = self.coach.creating.is_some();
        let current = if creating {
            1
        } else {
            self.coach.step_number().max(1)
        };
        let total = self
            .coach
            .book
            .as_ref()
            .map_or(lesson::PATH.len() - 1, Bookmark::display_count);
        let name = COURSES.get(prompt.course).map_or("示例", |c| c.name);
        // Recover a full line for the explanation on short result pages
        // and comparisons without shrinking the type or the exit control.
        let tight =
            self.height < 620. && (self.page == Page::Results || prompt.stage == Stage::Compare);
        col()
            .w_full()
            .min_w_0()
            .gap(px(if tight { 5. } else { 9. }))
            .px(px(16.))
            .pt(px(if tight { 6. } else { 10. }))
            .pb(px(if tight { 7. } else { 15. }))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(px(9.))
                    .child(bold(name, 13., teal(p)))
                    .child(text(
                        if creating {
                            "新建项目".into()
                        } else {
                            format!("阶段 {current}/{total}")
                        },
                        12.,
                        muted(p),
                    ))
                    .child(gap())
                    .child(self.narration_tools(p, cx))
                    .child(probe(
                        "practice-exit",
                        link("practice-exit", "收起引导", p)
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
            ))
            .when(prompt.action == PracticeOp::RepairMapping, |d| {
                let course = prompt.course;
                d.child(probe(
                    "practice-repair",
                    button("practice-repair", Icon::Check, "核对并修复映射", true, cx).on_click(
                        cx.listener(move |s, _, w, cx| s.confirm_coach_repair(course, w, cx)),
                    ),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, point, px, size, visible_target};

    #[test]
    fn only_visible_portions_of_the_target_receive_click_observations() {
        let view = size(px(81.), px(55.));
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        assert_eq!(visible_target(view, None), None);
        assert_eq!(visible_target(view, Some(rect(81., 6., 12., 16.))), None);
        assert_eq!(visible_target(view, Some(rect(12., 6., 0., 16.))), None);
        assert_eq!(
            visible_target(view, Some(rect(-3., 45., 14., 16.))),
            Some(rect(0., 45., 11., 10.))
        );
    }
}
