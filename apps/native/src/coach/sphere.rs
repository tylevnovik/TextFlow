//! A live liquid-glass lens, a translucent, seamless flow inside it and a
//! pointer-dependent reflection. Only the lens and glints sample live input.
use super::{placement::ORB, *};
use gpui_liquid_glass::{
    motion::{Slide, now},
    surfaces::elevated_lens,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, LazyLock, OnceLock},
    time::Duration,
    time::Instant,
};

include!(concat!(env!("OUT_DIR"), "/aurora.rs"));

type Texture = OnceLock<Option<Arc<RenderImage>>>;
static CACHE: LazyLock<Vec<Texture>> =
    LazyLock::new(|| (0..LAYERS.len()).map(|_| OnceLock::new()).collect());
const PERIOD_MS: u128 = 6_000;

fn frame(elapsed: Duration, reduced: bool) -> usize {
    if reduced {
        return 0;
    }
    ((elapsed.as_millis() % PERIOD_MS) * LAYERS.len() as u128 / PERIOD_MS) as usize
}

#[derive(Default)]
pub(super) struct Optics {
    pressure: Slide,
    hover: Slide,
    start: Option<Instant>,
    tick: Rc<Cell<bool>>,
    pub hot: bool,
}

impl Optics {
    /// Leave a single wake-up pending. A hidden, inactive or reduced-motion
    /// window never maintains a repaint loop. The atlas is shared by windows.
    fn schedule(&self, w: &Window, cx: &App) {
        if cx.reduce_motion() || !w.is_window_active() || self.tick.replace(true) {
            return;
        }
        let flag = self.tick.clone();
        w.spawn(cx, async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(36))
                .await;
            flag.set(false);
            let _ = cx.update(|w, cx| {
                if w.is_window_active() && !cx.reduce_motion() {
                    w.refresh();
                }
            });
        })
        .detach();
    }
    pub fn lens(&mut self, pressed: bool, p: Palette, w: &Window, cx: &App) -> Div {
        self.schedule(w, cx);
        let now = now();
        let elapsed = now.saturating_duration_since(*self.start.get_or_insert(now));
        let index = frame(elapsed, cx.reduce_motion());
        let layer = CACHE[index].get_or_init(|| {
            Image::from_bytes(ImageFormat::Png, LAYERS[index].to_vec())
                .to_image_data(cx.svg_renderer())
                .ok()
        });
        let hover = self.hover.level(self.hot, w, cx);
        let pressure = self.pressure.pressure(pressed, w, cx);
        let lift = (1. + hover * 2. - pressure).max(0.);
        let side = ORB - 0.5 + hover * 2. - pressure * 3.;
        let at = px((ORB - side) / 2.);
        let hue = if p.dark { 0x36d8ff } else { 0x477cfe };
        let shadows = vec![
            BoxShadow {
                color: tint(hue, (53. + hover * 29.) as u8).into(),
                offset: point(px(-2.), px(1.)),
                blur_radius: px(12. + hover * 3.),
                spread_radius: px(0.2),
                inset: false,
            },
            BoxShadow {
                color: tint(0xb371ee, 38).into(),
                offset: point(px(3.), px(3.)),
                blur_radius: px(9.),
                spread_radius: px(0.),
                inset: false,
            },
        ];
        div()
            .absolute()
            .left(at)
            .top(at)
            .size(px(side))
            .rounded_full()
            .shadow(shadows)
            .child(elevated_lens(p, 1., 0.045, 1.75 + lift * 0.48))
            .when_some(layer.as_ref(), |d, image| {
                d.child(img(image.clone()).absolute().inset_0().size_full())
            })
            .when(layer.is_none(), |d| {
                d.bg(gradient(0x00d6ec, 0x9056fb, 135.))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let r = b.size.width / 2.;
                        let mouse = w.mouse_position() - b.center();
                        let x = (mouse.x / r).clamp(-1., 1.) * 0.13 * hover - 0.48;
                        let y = (mouse.y / r).clamp(-1., 1.) * 0.085 * hover - 0.63;
                        let origin = b.center() + point(r * x, r * y);
                        for (radius, alpha) in [(4.3, 35), (2.45, 89), (1.24, 240)] {
                            let q = px(radius * (1. + hover * 0.14));
                            let distance = point(q, q);
                            w.paint_quad(
                                fill(
                                    Bounds::from_corners(origin - distance, origin + distance),
                                    tint(0xffffff, alpha),
                                )
                                .corner_radii(q),
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{CACHE, Duration, LAYERS, frame};
    #[test]
    fn transparent_layers_loop_without_a_still_logo_or_unbounded_texture_cache() {
        assert_eq!(CACHE.len(), LAYERS.len());
        assert_eq!(
            frame(Duration::ZERO, false),
            frame(Duration::from_secs(6), false)
        );
        assert!(LAYERS.len() >= 120);
        for data in LAYERS {
            assert!(data.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(data[25], 6); // true colour with alpha
        }
        assert!(LAYERS.windows(2).all(|a| a[0] != a[1]));
        assert!(LAYERS.iter().map(|d| d.len()).sum::<usize>() < 8 * 1024 * 1024);
    }
    #[test]
    fn motion_follows_the_system_preference_and_clock() {
        assert_eq!(frame(Duration::from_secs(3), false), LAYERS.len() / 2);
        for ms in [0, 130, 3131, 5999, 6000, 60_000, 1_000_001] {
            assert_eq!(frame(Duration::from_millis(ms), true), 0);
            assert!(frame(Duration::from_millis(ms), false) < LAYERS.len());
        }
    }
}
