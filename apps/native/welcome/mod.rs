//! Bake optical data, never a sequence of video frames. A glyph stores only
//! covered texels, their appearance time and their final straight BGRA colour.
//! The native window supplies the playback clock and can jump to any time.
mod optics;
mod writing;
use std::{fs, path::Path};
use writing::{Knot, Stroke};

pub const SCALE: usize = 4;
pub const W: usize = 112 * SCALE;
pub const H: usize = 120 * SCALE;
pub const SKY_W: usize = 1680;
pub const SKY_H: usize = 1050;

// Each ink stroke has a centre, a radius and a direction along the centreline.
#[derive(Clone, Copy)]
struct Sample {
    at: Knot,
    length: f32,
}

fn points(strokes: &[Stroke]) -> Vec<Sample> {
    let mut samples = Vec::new();
    let mut length = 0.;
    for stroke in strokes {
        assert_eq!((stroke.len() - 1) % 3, 0);
        let mut prev = stroke[0];
        for part in (0..stroke.len() - 1).step_by(3) {
            let p = &stroke[part..=part + 3];
            let approx: f32 = p
                .windows(2)
                .map(|v| (v[0][0] - v[1][0]).hypot(v[0][1] - v[1][1]))
                .sum();
            let n = (approx * 4.5).ceil() as usize;
            for i in 0..=n {
                let t = i as f32 / n as f32;
                let q = 1. - t;
                let at: Knot = std::array::from_fn(|j| {
                    q * q * q * p[0][j]
                        + 3. * q * q * t * p[1][j]
                        + 3. * q * t * t * p[2][j]
                        + t * t * t * p[3][j]
                });
                length += (at[0] - prev[0]).hypot(at[1] - prev[1]);
                samples.push(Sample { at, length });
                prev = at;
            }
        }
        // Lift the pen before the next stroke, even if the strokes intersect.
        length += 10.;
    }
    samples
}
#[derive(Clone, Copy)]
struct Pixel {
    depth: f32,
    nx: f32,
    ny: f32,
    distance: f32,
    first: f32,
}
impl Pixel {
    const EMPTY: Self = Self {
        depth: -1.,
        nx: 0.,
        ny: 0.,
        distance: f32::INFINITY,
        first: f32::INFINITY,
    };
}

fn unit(t: f32) -> u8 {
    (t.clamp(0., 1.) * 255. + 0.5) as u8
}

fn cell(strokes: &[Stroke], id: usize) -> Vec<u8> {
    let mut pix = vec![Pixel::EMPTY; W * H];
    let pen = points(strokes);
    let len = pen.last().unwrap().length;
    let scale = SCALE as f32;
    for Sample {
        at: [x, y, r],
        length,
    } in pen
    {
        let x = (x * 0.95 + 6.) * scale;
        let y = (y + 8. + [1., 0., -0.4, 0.5][id]) * scale;
        let r = r * scale;
        let pad = r + 1.;
        let time = length / len;
        for iy in ((y - pad) as usize)..(((y + pad).ceil() as usize).min(H)) {
            for ix in ((x - pad) as usize)..(((x + pad).ceil() as usize).min(W)) {
                let dx = (ix as f32 + 0.5 - x) / r;
                let dy = (iy as f32 + 0.5 - y) / r;
                let d2 = dx * dx + dy * dy;
                let depth = 1. - d2;
                let p = &mut pix[iy * W + ix];
                if depth > p.depth {
                    p.depth = depth;
                    p.nx = dx;
                    p.ny = dy;
                    p.distance = r * (d2.sqrt() - 1.);
                }
                if d2 <= 1. + 1.55 / r {
                    p.first = p.first.min(time);
                }
            }
        }
    }
    let mut events = Vec::with_capacity(W * H / 4);
    for (index, p) in pix.iter().copied().enumerate() {
        let x = index % W;
        let y = index / W;
        let q = pix[index.saturating_sub(SCALE * W * 3 + SCALE)];
        let face = (0.5 - p.distance).clamp(0., 1.);
        let shadow = (0.6 - q.distance / (4. * scale)).clamp(0., 1.) * 0.52;
        if face == 0. && shadow == 0. {
            continue;
        }
        let alpha = face + shadow * (1. - face);
        let rgb = if face > 0. {
            let u = (id as f32 + x as f32 / W as f32) / 4.;
            let v = y as f32 / H as f32;
            let glass = optics::lens(0.224 + 0.552 * u, 0.172 + 0.236 * v, p.nx, p.ny);
            optics::mix([0.021, 0.099, 0.245], glass, face / alpha)
        } else {
            [0.021, 0.099, 0.245]
        };
        let first = if face > 0. { p.first } else { q.first };
        // Four-byte tag: 24-bit cell index and an 8-bit local stroke clock.
        let a = unit(first * 0.95);
        let tag = (index as u32) | (u32::from(a) << 24);
        let rgba = u32::from_le_bytes([unit(rgb[2]), unit(rgb[1]), unit(rgb[0]), unit(alpha)]);
        events.push((tag, rgba));
    }
    events.sort_unstable_by_key(|(tag, _)| *tag);
    let mut bytes = Vec::with_capacity(8 * events.len());
    for (tag, color) in events {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(color.to_le_bytes());
    }
    bytes
}

pub fn bake(out: &Path, save_sky: impl FnOnce(&Path, u32, u32, Vec<u8>)) {
    let mut bg = Vec::with_capacity(SKY_W * SKY_H * 4);
    for y in 0..SKY_H {
        for x in 0..SKY_W {
            let c = optics::sky(x as f32 / SKY_W as f32, y as f32 / SKY_H as f32);
            bg.extend([unit(c[0]), unit(c[1]), unit(c[2]), 255]);
        }
    }
    save_sky(out, SKY_W as u32, SKY_H as u32, bg);
    for (n, strokes) in writing::WORD.iter().enumerate() {
        let data = cell(strokes, n);
        assert!(!data.is_empty() && data.len() < W * H * 4);
        fs::write(out.join(format!("welcome-{n}.ink")), data).unwrap();
    }
    fs::write(
        out.join("welcome-size.rs"),
        format!("const W:u32={W}; const H:u32={H};"),
    )
    .unwrap();
}
