//! Bake the assistant's small transparent optical layer at compile time.
//! The live GPUI lens behind this texture still refracts the workbench.
//! No network assets, video codec, per-frame allocation or pixel shader needed.
use std::{env, f32::consts::TAU, fmt::Write, fs, path::PathBuf};
use tiny_skia::{ColorU8, Pixmap};

const SIDE: u32 = 120;
const PHASES: usize = 144;
type Color = [f32; 3];

fn blend(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0., 1.);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}
fn glow(c: &mut Color, b: Color, t: f32) {
    for i in 0..3 {
        c[i] += b[i] * t;
    }
}
fn bell(x: f32) -> f32 {
    (-x * x).exp()
}
fn ellipse(x: f32, y: f32, dx: f32, dy: f32) -> f32 {
    bell(x / dx) * bell(y / dy)
}
fn byte(v: f32) -> u8 {
    (v * 255. + 0.5).clamp(0., 255.) as u8
}

struct Phase {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    turn: f32,
    tilt: f32,
    t: f32,
}
impl Phase {
    fn new(index: usize) -> Self {
        let t = TAU * (index as f32 / PHASES as f32);
        let (a, b) = t.sin_cos();
        let (c, d) = (2. * t - 0.8).sin_cos();
        let (turn, tilt) = (0.24 * a + 0.11 * d).sin_cos();
        Self {
            a,
            b,
            c,
            d,
            turn,
            tilt,
            t,
        }
    }
    fn sample(&self, x: f32, y: f32) -> ColorU8 {
        let r2 = x * x + y * y;
        if r2 > 1.02 {
            return ColorU8::from_rgba(0, 0, 0, 0);
        }
        let r = r2.sqrt();
        let z = (1. - r2).max(0.).sqrt();
        let view = (1. - z).powi(2);
        // Coordinates on the inner surface of the globe. Keep the shell still
        // while the coloured folds slide through different depths beneath it.
        let u = (self.tilt * x + self.turn * y) * (1. + view * 0.85);
        let v = (self.tilt * y - self.turn * x) * (1. + view * 0.85);
        let angle = y.atan2(x);
        let sky = blend(
            [0.012, 0.13, 0.60],
            [0.30, 0.035, 0.72],
            0.35 + 0.55 * u + 0.24 * self.a,
        );
        let mut light = blend(sky, [0.008, 0.05, 0.32], 0.63 * bell((v - 0.02) / 0.49));
        glow(
            &mut light,
            [0., 0.49, 0.52],
            ellipse(u + 0.58 - 0.1 * self.c, v + 0.42, 0.45, 0.62),
        );
        glow(
            &mut light,
            [0.53, 0.032, 0.32],
            ellipse(u - 0.58, v + 0.15 + 0.38 * self.a, 0.48, 0.68),
        );
        // A pair of broad translucent sails, with a thinner moving caustic
        // following each crest. Their different speeds give depth at 52 DIP.
        let rear =
            -0.38 + 0.28 * (3.26 * u + 0.7 * self.a - 0.56).sin() + 0.22 * self.c + 0.19 * u * u;
        let middle = 0.08 - 0.36 * (2.94 * u + 0.95 * self.b + 0.73).sin() + 0.23 * self.a;
        let front = 0.21 + 0.30 * (3.61 * u - 1.17 * self.a + 0.1).sin() - 0.18 * self.d;
        let h = bell(u / 1.03);
        let rim = bell((1. - r) / 0.12);
        let cyan = blend(
            [0., 0.94, 1.],
            [0.39, 0.26, 1.],
            0.25 + 0.68 * u + 0.19 * self.b,
        );
        let pink = blend(
            [0.40, 0.12, 1.],
            [1., 0.13, 0.56],
            0.54 + 0.72 * u + 0.24 * self.a,
        );
        let pearl = blend(
            [0.085, 0.51, 1.],
            [1., 0.56, 0.20],
            0.27 + 1.04 * u - 0.16 * self.c,
        );
        let mut intensity = 0.;
        for (wave, width, colour, edge) in [
            (rear, 0.245 + 0.047 * self.d, pink, -1.),
            (middle, 0.204 + 0.058 * self.a, cyan, 1.),
            (front, 0.176 + 0.045 * self.c, pearl, -1.),
        ] {
            let f = (v - wave) / width;
            let strength = h * bell(f);
            light = blend(light, colour, 0.58 * strength);
            glow(&mut light, colour, 0.30 * strength);
            let caustic = bell((f + edge * 0.76) / 0.245) * h;
            glow(&mut light, blend(colour, [1.; 3], 0.36), 0.43 * caustic);
            intensity += strength + caustic * 0.30;
        }
        // Pearl and hot highlights travel along the folds, never as a
        // superimposed symbol. A displaced secondary glint gives dispersion.
        let flare = ellipse(u - 0.41 * self.a, v - middle, 0.24, 0.127);
        glow(&mut light, [0.75, 0.96, 1.], flare * 0.71);
        glow(
            &mut light,
            [0.12, 0.82, 0.89],
            ellipse(u + 0.45 + 0.26 * self.c, v - front, 0.29, 0.22),
        );
        glow(
            &mut light,
            [1., 0.38, 0.1],
            ellipse(u - 0.58 + 0.14 * self.b, v - front, 0.33, 0.24) * 0.85,
        );
        // Internal reflections, curved horizon, dark optical seam, white rim.
        let band = 0.86 + 0.024 * (4. * angle + self.t).cos();
        let iris = blend(
            [0.02, 0.91, 1.],
            [1., 0.38, 0.78],
            0.5 + 0.5 * (angle + 0.58 * self.b).cos(),
        );
        light = blend(light, iris, 0.49 * bell((r - band) / 0.065));
        light = blend(light, [0.07, 0.15, 0.48], 0.49 * bell((r - 0.927) / 0.022));
        let sky_arc = ellipse(x + 0.25, y + 0.66, 0.61, 0.38);
        let horizon = 0.66 - (x + 0.14).powi(2) * 0.48;
        light = blend(
            light,
            [0.72, 0.95, 1.],
            0.53 * sky_arc * (0.5 + 0.5 * ((-y - horizon) * 13.).tanh()),
        );
        let arc = bell((r - 0.805) / 0.046) * ellipse(x + 0.45, y + 0.69, 0.37, 0.30);
        let sparkle = ellipse(
            (x + 0.47) * 0.82 + (y + 0.66) * 0.57,
            (x + 0.47) * 0.57 - (y + 0.66) * 0.82,
            0.116,
            0.045,
        );
        light = blend(light, [1.; 3], arc * 0.94 + sparkle * 0.87);
        glow(
            &mut light,
            [0.86, 0.93, 1.],
            0.53 * bell((r - 0.893) / 0.027) * bell((angle - 1.22) / 0.60),
        );
        glow(&mut light, iris, rim * 0.26);
        let edge = bell((r - 0.962) / 0.021);
        light = blend(light, [0.99, 1., 1.], edge * 0.91);
        let alpha = (0.73 + 0.18 * intensity + 0.19 * rim + 0.12 * arc).clamp(0., 1.)
            * ((0.996 - r) * SIDE as f32 * 0.5 + 0.5).clamp(0., 1.);
        ColorU8::from_rgba(byte(light[0]), byte(light[1]), byte(light[2]), byte(alpha))
    }
}

pub fn bake() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut storage = Vec::new();
    let mut frames = String::from("pub(super) static LAYERS:&[&[u8]]=&[\n");
    for index in 0..PHASES {
        let phase = Phase::new(index);
        let mut bitmap = Pixmap::new(SIDE, SIDE).unwrap();
        for (i, pixel) in bitmap.pixels_mut().iter_mut().enumerate() {
            let at = |v: u32| (2. * v as f32 + 1.) / SIDE as f32 - 1.;
            *pixel = phase
                .sample(at(i as u32 % SIDE), at(i as u32 / SIDE))
                .premultiply();
        }
        let bytes = bitmap.encode_png().unwrap();
        let path = out.join(format!("orb-{index}.png"));
        // Identical outputs do not invalidate subsequent incremental compiles.
        if fs::read(&path).ok().as_ref() != Some(&bytes) {
            fs::write(&path, &bytes).unwrap();
        }
        storage.push(bytes.len());
        writeln!(
            frames,
            r#"include_bytes!(concat!(env!("OUT_DIR"),"/orb-{index}.png")),"#
        )
        .unwrap();
    }
    assert!(storage.iter().all(|&n| n > 512));
    frames.push_str("];\n");
    fs::write(out.join("aurora.rs"), frames).unwrap();
}
