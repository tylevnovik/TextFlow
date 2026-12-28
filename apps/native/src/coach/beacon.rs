//! Non-interactive light on the *real* clipped target. The target remains
//! readable and clickable. A light never interpolates across unrelated controls.
use super::*;
use gpui_liquid_glass::motion::now;
use std::{cell::RefCell, rc::Rc, time::Instant};

#[derive(Default, Clone)]
pub(super) struct Light(Rc<RefCell<Option<(Subject, Instant)>>>);

fn edge(w: &mut Window, b: Bounds<Pixels>, radius: Pixels, width: f32, ink: Background) {
    if b.size.width < px(3.) || b.size.height < px(3.) {
        return;
    }
    let mut path = PathBuilder::stroke(px(width));
    contour(&mut path, b, radius);
    if let Ok(path) = path.build() {
        w.paint_path(path, ink);
    }
}

pub(super) fn contour(path: &mut PathBuilder, b: Bounds<Pixels>, radius: Pixels) {
    let r = radius.min(b.size.width * 0.5).min(b.size.height * 0.5);
    let x = point(r, px(0.));
    let y = point(px(0.), r);
    path.move_to(b.origin + x);
    path.line_to(b.top_right() - x);
    path.curve_to(b.top_right() + y, b.top_right());
    path.line_to(b.bottom_right() - y);
    path.curve_to(b.bottom_right() - x, b.bottom_right());
    path.line_to(b.bottom_left() + x);
    path.curve_to(b.bottom_left() - y, b.bottom_left());
    path.line_to(b.origin + y);
    path.curve_to(b.origin + x, b.origin);
    path.close();
}
fn frost(angle: f32, a: u32, b: u32, opacity: u8) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(tint(a, opacity), 0.),
        linear_color_stop(tint(b, opacity), 1.),
    )
}
// Draw light around a large pane with four short, rounded reflections.
// Fade along both axes, leaving text, editing focus rings and long
// stretches of the original frame alone.
fn reflections(w: &mut Window, b: Bounds<Pixels>, r: Pixels, palette: [u32; 2], phase: f32) {
    let [a, z] = palette;
    for (at, dx, dy, hue, angle) in [
        (b.origin, 1., 1., a, 135.),
        (b.top_right(), -1., 1., z, 225.),
        (b.bottom_right(), -1., -1., z, 315.),
        (b.bottom_left(), 1., -1., a, 45.),
    ] {
        let extent = px(45. + 6. * (phase * 0.66 + dx * dy).sin());
        let arm_x = extent.min(b.size.width * 0.49).max(r);
        let arm_y = extent.min(b.size.height * 0.49).max(r);
        let x = |d: Pixels| at + point(d * dx, px(0.));
        let y = |d: Pixels| at + point(px(0.), d * dy);
        for (width, alpha) in [(13., 15), (7., 30), (3.6, 57), (1.9, 245)] {
            let mut line = PathBuilder::stroke(px(width));
            line.move_to(x(arm_x));
            line.line_to(x(r));
            line.curve_to(y(r), at);
            line.line_to(y(arm_y));
            if let Ok(path) = line.build() {
                w.paint_path(
                    path,
                    linear_gradient(
                        angle,
                        linear_color_stop(tint(hue, alpha), 0.06),
                        linear_color_stop(tint(hue, 0), 0.63),
                    ),
                );
            }
        }
    }
}

fn expansion(age: f32) -> f32 {
    4.5 * (1. - (age / 0.32).clamp(0., 1.)).powi(3)
}

impl Light {
    pub fn paint(
        &self,
        target: Option<(Subject, Bounds<Pixels>)>,
        p: Palette,
        w: &mut Window,
        cx: &App,
    ) {
        let Some((subject, bounds)) = target else {
            self.0.borrow_mut().take();
            return;
        };
        if bounds.size.width < px(4.) || bounds.size.height < px(4.) {
            return;
        }
        let now = now();
        let start = {
            let mut last = self.0.borrow_mut();
            if last.as_ref().is_none_or(|(id, _)| id != &subject) {
                *last = Some((subject, now));
            }
            last.as_ref().unwrap().1
        };
        let moving = !cx.reduce_motion() && w.is_window_active();
        let age = if moving {
            now.saturating_duration_since(start).as_secs_f32()
        } else {
            0.5
        };
        if moving && age < 0.35 {
            w.request_animation_frame();
        }
        let t = if moving { age * 1.65 } else { 0. };
        let breath = t.sin();
        let wide =
            bounds.size.height > px(95.) || bounds.size.width > w.viewport_size().width * 0.56;
        let reach = if wide { 4.5 } else { 3. };
        let extra = px(reach + expansion(age) + 0.42 * breath);
        let b = bounds.dilate(extra);
        let r = (b.size.height * 0.49)
            .min(px(if wide { 16. } else { 21. }))
            .min(b.size.width * 0.49);
        let (a, z) = if p.dark {
            (0x4cf6ff, 0xba9cff)
        } else {
            (0x009ed8, 0x8361fb)
        };
        let angle = 110. + t.cos() * 34.;
        // Several low-alpha strokes give the luminous shell a soft edge
        // without casting a shadow *through* a label or a sheet of text.
        w.paint_quad(fill(b, frost(angle, a, z, if wide { 4 } else { 12 })).corner_radii(r));
        if wide {
            edge(w, b, r, 7., frost(angle, a, z, 8));
            edge(w, b, r, 1.1, frost(angle, a, z, 65));
            edge(
                w,
                b.dilate(px(1.)),
                r + px(1.),
                0.8,
                frost(angle, 0xffffff, 0xcef6ff, 116),
            );
            reflections(w, b, r, [a, z], t);
            return;
        }
        for (width, opacity) in [(14., 7), (9., 12), (5., 22)] {
            edge(w, b, r, width, frost(angle, a, z, opacity));
        }
        edge(w, b, r, 1.7, frost(angle, a, z, 216));
        edge(
            w,
            b.dilate(px(1.3)),
            r + px(1.3),
            0.95,
            frost(angle, 0xffffff, 0xbeefff, 171),
        );
        // Short specular streaks skim opposite sides of the glass. No
        // bounding div, zig-zag arrow, dimming mask or input interception.
        let track = (b.size.width - r * 2.).as_f32();
        if track > 10. {
            let d = (track * 0.31).clamp(9., 68.);
            let x = (track - d) * (0.46 + 0.41 * (t * 0.67).sin());
            for (left, top) in [
                (b.left() + r + px(x), b.top()),
                (b.right() - r - px(x + d), b.bottom()),
            ] {
                let start = point(left, top - px(0.76));
                for (i, c1, c2) in [(0, 0x70ffff, 0xffffff), (1, 0xffffff, 0xffbafc)] {
                    let offset = px(i as f32 * d * 0.5);
                    w.paint_quad(
                        fill(
                            Bounds::new(start + point(offset, px(0.)), size(px(d * 0.5), px(1.52))),
                            frost(90., c1, c2, 220),
                        )
                        .corner_radii(px(1.)),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::expansion;
    #[test]
    fn a_new_target_settles_without_pulsing_over_prior_controls() {
        assert_eq!(expansion(0.), 4.5);
        assert!(expansion(0.1) > expansion(0.2));
        assert_eq!(expansion(0.4), 0.);
        assert_eq!(expansion(7000.), 0.);
    }
}
