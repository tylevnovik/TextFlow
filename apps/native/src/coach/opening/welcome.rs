//! Hand-drawn "欢迎使用". Each stroke advances by arc length. The material
//! and contact times are baked once. Only the moving letter needs a new tile.
use super::*;
use ::image::{Frame, RgbaImage};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

include!(concat!(env!("OUT_DIR"), "/welcome-size.rs"));
const GLYPHS: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/welcome-0.ink")),
    include_bytes!(concat!(env!("OUT_DIR"), "/welcome-1.ink")),
    include_bytes!(concat!(env!("OUT_DIR"), "/welcome-2.ink")),
    include_bytes!(concat!(env!("OUT_DIR"), "/welcome-3.ink")),
];
const SKY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/welcome-sky.png"));
const VEIL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/reading-sky.png"));
static FIELD: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
static READING: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
static FINISHED: [OnceLock<Arc<RenderImage>>; 4] = [const { OnceLock::new() }; 4];
pub(super) const RATIO: f32 = H as f32 / (4. * W as f32);
const BOUNDARIES: [u64; 5] = [0, 1048, 2297, 3557, motion::PEN_MS];

pub(super) fn field(first: bool, cx: &App) -> Option<Arc<RenderImage>> {
    let (cache, data) = if first {
        (&FIELD, SKY)
    } else {
        (&READING, VEIL)
    };
    cache
        .get_or_init(|| {
            Image::from_bytes(ImageFormat::Png, data.to_vec())
                .to_image_data(cx.svg_renderer())
                .ok()
        })
        .clone()
}

fn phase(ms: u64, index: usize) -> u8 {
    let start = BOUNDARIES[index];
    let span = BOUNDARIES[index + 1] - start;
    let t = ms.saturating_sub(start).min(span) as f32 / span as f32;
    // A short acceleration and a soft lift at the end of each character.
    let speed = t * (0.82 + 0.18 * t * (3. - 2. * t));
    (speed * 255.).round() as u8
}

fn pixels(id: usize, head: u8) -> Vec<u8> {
    let mut bgra = vec![0; (W * H * 4) as usize];
    for event in GLYPHS[id].as_chunks::<8>().0 {
        let Some(age) = head.checked_sub(event[3]) else {
            break;
        };
        let index = u32::from_le_bytes([event[0], event[1], event[2], 0]) as usize * 4;
        let pix = &mut bgra[index..index + 4];
        pix.copy_from_slice(&event[4..]);
        if age < 12 && pix[3] > 100 {
            // A compact specular reflection travels with the pressure front.
            for c in &mut pix[..3] {
                *c += ((255 - *c) as u16 * u16::from(12 - age) / 12) as u8;
            }
            if age < 3 {
                pix[3] = (u16::from(pix[3]) * u16::from(age + 1) / 4) as u8;
            }
        }
    }
    bgra
}

fn tile(id: usize, head: u8) -> Arc<RenderImage> {
    let make = || {
        let image = RgbaImage::from_raw(W, H, pixels(id, head)).expect("bounded welcome cell");
        Arc::new(RenderImage::new([Frame::new(image)]))
    };
    if head == 255 {
        FINISHED[id].get_or_init(make).clone()
    } else {
        make()
    }
}

pub(super) fn word(complete: bool) -> impl IntoElement {
    ViewElement::new(Hand { complete })
}
struct Hand {
    complete: bool,
}
impl RenderOnce for Hand {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let elapsed = if self.complete {
            Duration::from_millis(motion::PEN_MS)
        } else {
            motion::elapsed("writing".into(), w, cx).min(Duration::from_millis(motion::PEN_MS))
        };
        if elapsed.as_millis() < u128::from(motion::PEN_MS) {
            w.request_animation_frame();
        }
        let ms = elapsed.as_millis() as u64;
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let size = size(b.size.width / 4., b.size.height);
                for id in 0..4 {
                    let head = phase(ms, id);
                    if head == 0 {
                        break;
                    }
                    let at = b.origin + point(size.width * id as f32, px(0.));
                    let dest = Bounds::new(at, size);
                    let image = tile(id, head);
                    let _ = w.paint_image(dest, dest, Corners::default(), image.clone(), 0, false);
                    if head != 255 {
                        // GPUI defers disposal through the last frame using the tile.
                        let _ = w.drop_image(image);
                    }
                }
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::{BOUNDARIES, GLYPHS, H, W, motion, phase, pixels};

    #[test]
    fn handwriting_is_bounded_and_clocks_are_monotone() {
        assert!(GLYPHS.iter().map(|g| g.len()).sum::<usize>() < 3 * 1024 * 1024);
        for (id, glyph) in GLYPHS.iter().enumerate() {
            assert_eq!(glyph.len() % 8, 0);
            let mut birth = 0;
            let mut seen = vec![false; (W * H) as usize];
            for e in glyph.as_chunks::<8>().0 {
                let index = u32::from_le_bytes([e[0], e[1], e[2], 0]) as usize;
                assert!(!std::mem::replace(&mut seen[index], true));
                assert!(e[3] >= birth);
                birth = e[3];
            }
            assert_eq!(phase(BOUNDARIES[id], id), 0);
            assert_eq!(phase(BOUNDARIES[id + 1], id), 255);
            let coverage = |t| {
                pixels(id, t)
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] > 0)
                    .count()
            };
            assert!(coverage(18) < coverage(126));
            assert!(coverage(126) < coverage(255));
            assert!(coverage(255) > 20000);
        }
        for ms in 0..=motion::PEN_MS {
            assert!((0..4).filter(|i| matches!(phase(ms, *i), 1..=254)).count() <= 1);
        }
    }
}
