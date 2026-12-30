//! An entrance belongs to one visible thought. Data refreshes and pointer
//! motion must never restart it. Space for the final lines is reserved up front.
use super::*;
use gpui_liquid_glass::motion::now;
use std::time::Duration;

pub(super) const PEN_MS: u64 = 4600;

pub(super) fn departure(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / 0.38).min(1.);
    (1. - t).powi(2) * (1. + 2. * t)
}

pub(super) fn elapsed(id: ElementId, w: &mut Window, cx: &mut App) -> Duration {
    let time = now();
    let start = w.use_keyed_state((id, "first-paint"), cx, |_, _| time);
    if cx.reduce_motion() {
        Duration::MAX
    } else {
        time.saturating_duration_since(*start.read(cx))
    }
}

pub(super) fn reveal(id: impl Into<ElementId>, delay_ms: u64, content: Div) -> impl IntoElement {
    ViewElement::new(Thought {
        id: id.into(),
        delay_ms,
        content,
    })
}

struct Thought {
    id: ElementId,
    delay_ms: u64,
    content: Div,
}

// Ease out once, without bouncing or repeatedly hiding a phrase after it lands.
fn sample(elapsed: Duration, delay_ms: u64) -> (f32, f32) {
    let phase = elapsed.saturating_sub(Duration::from_millis(delay_ms));
    let t = (phase.as_secs_f32() / 0.85).min(1.);
    let rest = 1. - t;
    (1. - rest * rest, rest * rest * rest * 4.)
}

impl RenderOnce for Thought {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let elapsed = elapsed(self.id.clone(), w, cx);
        let (alpha, lift) = sample(elapsed, self.delay_ms);
        // On a cold launch Windows may paint before the focus notification.
        // Always schedule the next tick until the finite entrance settles.
        if alpha < 1. {
            w.request_animation_frame();
        }
        self.content
            .id(self.id)
            .relative()
            .top(px(lift))
            .opacity(alpha)
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, departure, sample};

    #[test]
    fn the_form_emerges_once_without_a_flash() {
        let opacity = |ms| departure(Duration::from_millis(ms));
        assert_eq!(opacity(0), 1.);
        assert_eq!(opacity(190), 0.5);
        assert!((0..380).all(|i| opacity(i) >= opacity(i + 1)));
        assert_eq!(opacity(380), 0.);
        assert_eq!(departure(Duration::MAX), 0.);
    }

    #[test]
    fn delayed_lines_settle_in_order_and_never_blink() {
        let mut last = (0., 10.);
        for ms in 0..1800 {
            let at = Duration::from_millis(ms);
            let pos = sample(at, 185);
            assert!(pos.0 >= last.0 && pos.1 <= last.1);
            assert!(sample(at, 0).0 >= pos.0 && pos.0 >= sample(at, 470).0);
            last = pos;
        }
        assert_eq!(last, (1., 0.));
        assert_eq!(sample(Duration::MAX, 4000), (1., 0.));
    }
}
