//! A location hint, never an input driver. Geometry comes from this frame's
//! visible control. No synthetic system event, hit box or change of focus.
use super::*;
use gpui_liquid_glass::motion::now;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

type Rect = Bounds<Pixels>;
type Pos = Point<Pixels>;

#[derive(Clone, Default)]
pub(in crate::coach) struct Guide(Rc<RefCell<Option<Trip>>>);

struct Trip {
    subject: Subject,
    from: Pos,
    start: Instant,
    paused: Option<Duration>,
    ended: bool,
}

struct Sample {
    tip: Pos,
    pulse: f32,
    alpha: f32,
    press: f32,
}

fn phase(t: f32, begin: f32, duration: f32) -> f32 {
    let x = ((t - begin) / duration).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn sample(from: Pos, to: Pos, age: f32) -> Sample {
    let delta = to - from;
    let distance = delta.magnitude() as f32;
    let travel = (distance / 530.).clamp(0.88, 1.82);
    let x = phase(age, 0.46, travel);
    let bend = point(-delta.y, delta.x) * (x * (1. - x) * 0.18);
    let contact = age - 0.46 - travel - 0.56;
    Sample {
        tip: from + delta * x + bend,
        alpha: phase(age, 0.13, 0.33) * (1. - phase(contact, 0.5, 0.32)),
        pulse: phase(contact, 0., 0.64),
        press: phase(contact, 0., 0.12) - phase(contact, 0.14, 0.21),
    }
}

fn destination(r: Rect) -> Pos {
    // Stay inside the target but leave its caption and caret legible.
    point(
        r.left() + (r.size.width * 0.28).clamp(px(6.), px(32.)),
        r.center().y,
    )
}

fn draw(s: Sample, w: &mut Window) {
    if s.alpha < 0.005 {
        return;
    }
    if s.pulse > 0. && s.pulse < 1. {
        let radius = px(6. + s.pulse * 21.);
        let b = Bounds::new(
            s.tip - point(radius, radius),
            size(radius * 2., radius * 2.),
        );
        let mut echo = PathBuilder::stroke(px(2.6));
        beacon::contour(&mut echo, b, radius);
        if let Ok(path) = echo.build() {
            w.paint_path(path, tint(0x4fe5ff, (244. * (1. - s.pulse)) as u8));
        }
    }
    // The bright pointer is distinct from the system pointer. Its tip is
    // fixed for the entire press indication, including the release.
    for (stroke, color) in [(true, 0x092947), (false, 0x93f6ff)] {
        let mut cursor = if stroke {
            PathBuilder::stroke(px(3.5))
        } else {
            PathBuilder::fill()
        };
        let unit = 1. - s.press * 0.16;
        let pt = |x: f32, y: f32| s.tip + point(px(x * unit), px(y * unit));
        cursor.move_to(s.tip);
        for (x, y) in [
            (20., 12.5),
            (11.7, 14.),
            (16.9, 23.),
            (12.8, 25.4),
            (7.8, 16.5),
            (1.8, 22.),
        ] {
            cursor.line_to(pt(x, y));
        }
        cursor.close();
        if let Ok(path) = cursor.build() {
            w.paint_path(path, tint(color, (255. * s.alpha) as u8));
        }
    }
}

pub(in crate::coach) fn actionable(subject: &Subject) -> bool {
    matches!(
        subject,
        Subject::Control(_)
            | Subject::Action
            | Subject::Page(_)
            | Subject::Field(_)
            | Subject::Node(_)
            | Subject::Port(..)
    )
}

impl Guide {
    pub(in crate::coach) fn label(&self, what: &Subject) -> &'static str {
        match self
            .0
            .borrow()
            .as_ref()
            .filter(|trip| &trip.subject == what)
        {
            Some(trip) if trip.ended => "重播指引",
            Some(trip) if trip.paused.is_some() => "继续指引",
            _ => "暂停指引",
        }
    }
    pub(in crate::coach) fn toggle(&self, what: &Subject) {
        let mut state = self.0.borrow_mut();
        if let Some(trip) = state.as_mut().filter(|trip| &trip.subject == what) {
            let time = now();
            if trip.ended {
                *state = None;
            } else if let Some(elapsed) = trip.paused.take() {
                trip.start = time.checked_sub(elapsed).unwrap_or(time);
            } else {
                trip.paused = Some(time.saturating_duration_since(trip.start));
            }
        }
    }

    pub(super) fn paint(
        &self,
        target: Option<&(Subject, Rect)>,
        orb: Pos,
        card: Option<Rect>,
        w: &mut Window,
        cx: &mut App,
    ) {
        // Preview retains geometry across draws. A previous visible pointer
        // must never count as evidence of a pointer in this frame.
        #[cfg(feature = "capture")]
        gpui_liquid_glass::capture::record("coach-pointer", &[], cx);
        let mut state = self.0.borrow_mut();
        let Some((subject, bounds)) = target.filter(|(subject, b)| {
            actionable(subject)
                && !cx.reduce_motion()
                && b.size.width >= px(14.)
                && b.size.height >= px(13.)
                && card.is_none_or(|card| !card.contains(&b.center()))
        }) else {
            *state = None;
            return;
        };
        let time = now();
        if state.as_ref().is_none_or(|trip| &trip.subject != subject) {
            *state = Some(Trip {
                subject: subject.clone(),
                from: orb,
                start: time,
                paused: None,
                ended: false,
            });
        }
        let Some(trip) = state.as_mut().filter(|t| !t.ended) else {
            return;
        };
        let age = trip
            .paused
            .unwrap_or_else(|| time.saturating_duration_since(trip.start))
            .as_secs_f32();
        let s = sample(trip.from, destination(*bounds), age);
        trip.ended = s.alpha <= 0. && age > 0.6;
        if trip.paused.is_none() {
            w.request_animation_frame();
        }
        #[cfg(feature = "capture")]
        if s.alpha > 0.01 {
            gpui_liquid_glass::capture::record(
                "coach-pointer",
                &[Bounds::new(s.tip, size(px(2.), px(2.)))],
                cx,
            );
        }
        draw(s, w);
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Subject, actionable, destination, point, px, sample, size};
    #[test]
    fn travel_precedes_the_press_and_never_moves_the_target() {
        let start = point(px(400.), px(420.));
        let end = destination(Bounds::new(point(px(42.), px(12.)), size(px(92.), px(31.))));
        let mut travelling = false;
        let mut contact = false;
        let mut arrived = None;
        for ms in 0..4300 {
            let s = sample(start, end, ms as f32 / 1000.);
            assert!((0.0..=1.).contains(&s.alpha));
            if s.tip != start && (s.tip - end).magnitude() > 0.1 && s.alpha > 0.5 {
                travelling = true;
            }
            if (s.tip - end).magnitude() <= 0.1 {
                arrived.get_or_insert(ms);
            }
            if s.press > 0.1 {
                assert!(
                    travelling && (s.tip - end).magnitude() < 0.1 && ms - arrived.unwrap() >= 500
                );
                contact = true;
            }
        }
        assert!(contact);
        assert_eq!(sample(start, end, 4.).alpha, 0.);
        assert!(!actionable(&Subject::Region("reading-docs")));
    }
}
