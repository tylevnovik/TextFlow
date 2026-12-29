//! A negative-space input mask. There is no click handler over the target.
//! Its own hitbox, focus, press/release and callback are the ordinary ones.
use super::*;
use gpui_liquid_glass::ProgressView;
use overview::tutorial::probe;

/// Insert blockers in the current prepaint after the document, before the orb.
/// Never carry hole coordinates across scroll, resize or modal transitions.
pub(in crate::coach) fn shield(
    view: Size<Pixels>,
    hit: Option<Bounds<Pixels>>,
    w: &mut Window,
) -> Option<Hitbox> {
    let area = Bounds::new(point(px(0.), px(0.)), view);
    let Some(hole) = hit
        .map(|b| b.intersect(&area))
        .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
    else {
        w.insert_hitbox(area, HitboxBehavior::BlockMouse);
        return None;
    };
    for band in bands(area, hole) {
        if band.size.width > px(0.) && band.size.height > px(0.) {
            w.insert_hitbox(band, HitboxBehavior::BlockMouse);
        }
    }
    // A non-occluding hitbox observes the release only. If the user moves the
    // orb over the hole, GPUI automatically excludes the covered portion.
    Some(w.insert_hitbox(hole, HitboxBehavior::Normal))
}

fn bands(a: Bounds<Pixels>, h: Bounds<Pixels>) -> [Bounds<Pixels>; 4] {
    [
        Bounds::new(a.origin, size(a.size.width, h.top() - a.top())),
        Bounds::new(
            point(a.left(), h.bottom()),
            size(a.size.width, a.bottom() - h.bottom()),
        ),
        Bounds::new(
            point(a.left(), h.top()),
            size(h.left() - a.left(), h.size.height),
        ),
        Bounds::new(h.top_right(), size(a.right() - h.right(), h.size.height)),
    ]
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
    w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        down.set(None);
        if !hit.as_ref().is_some_and(|h| h.is_hovered(w)) {
            return;
        }
        if e.button != MouseButton::Left
            || e.modifiers.alt
            || e.modifiers.control
            || e.modifiers.platform
            || e.modifiers.shift
        {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        down.set(Some(serial));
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
                if Rc::ptr_eq(&session, &s.coach.practice.pressed) {
                    s.practice_observed(observed, w, cx);
                }
            });
        });
    });
    // A wheel event over a button must not move its parent and expose a
    // different command in the same place.
    w.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            cx.stop_propagation()
        }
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
        let graph = if let Stage::Graph(step) = prompt.stage {
            path::progress(self, prompt.course, step)
        } else {
            None
        };
        let left = self
            .coach
            .practice
            .actions_left(prompt.course, current - 1, graph);
        col()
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
                    .child(text(
                        if creating {
                            "新建项目".into()
                        } else {
                            format!("{current}/{total} 阶段 · 约余 {left} 次")
                        },
                        12.,
                        muted(p),
                    ))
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

#[cfg(test)]
mod tests {
    use super::{Bounds, bands, point, px, size};
    #[test]
    fn every_pixel_except_the_exact_target_is_blocked_once() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(81.), px(55.)));
        for (x, y, width, height) in [(0., 0., 12., 18.), (67., 39., 14., 16.), (7., 31., 45., 8.)]
        {
            let hole = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            let mask = bands(area, hole);
            for x in 0..81 {
                for y in 0..55 {
                    let p = point(px(x as f32 + 0.5), px(y as f32 + 0.5));
                    assert_eq!(
                        mask.iter().filter(|b| b.contains(&p)).count(),
                        usize::from(!hole.contains(&p))
                    );
                }
            }
        }
    }
}
