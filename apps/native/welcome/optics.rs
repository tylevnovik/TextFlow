//! A continuous field shared by the background and the displaced rays in
//! the lettering. Colours are in display space, before the final clamp.
pub(super) type Color = [f32; 3];

pub(super) fn add(c: &mut Color, tint: Color, strength: f32) {
    for i in 0..3 {
        c[i] += tint[i] * strength;
    }
}
pub(super) fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0., 1.);
    std::array::from_fn(|i| a[i] * (1. - t) + b[i] * t)
}

pub(super) fn glow(x: f32) -> f32 {
    (-x * x).exp()
}

fn mist(x: f32, y: f32) -> f32 {
    (-(x * x + y * y)).exp()
}

fn ramp(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn sky(x: f32, y: f32) -> Color {
    let mut c = mix([0.049, 0.161, 0.365], [0.084, 0.29, 0.547], y);
    // Space for the type stays dark and calm. The moving folds are confined
    // to the periphery, where light can refract through a navigation lens.
    add(
        &mut c,
        [0., 0.49, 0.46],
        mist((x + 0.09) / 0.44, (y + 0.04) / 0.74),
    );
    add(
        &mut c,
        [0.21, 0.23, 0.58],
        mist((x - 0.47) / 0.35, (y + 0.20) / 0.39),
    );
    add(
        &mut c,
        [0.49, 0.19, 0.41],
        mist((x - 1.04) / 0.52, (y - 0.13) / 0.61),
    );
    add(
        &mut c,
        [0.13, 0.026, 0.32],
        mist((x - 0.81) / 0.30, (y - 0.91) / 0.42),
    );
    // The upper fold curves from the top edge to the right.
    let t = x - 0.67;
    let d = y - (1.52 * t + 0.048 - 0.44 * t * t);
    let f = ramp(0.5 - d / 0.068);
    c = mix(
        c,
        [0.88, 0.69, 0.91],
        f * (0.45 + 0.5 * glow((x - 0.72) / 0.18)),
    );
    add(&mut c, [0.32, 0.18, 0.09], glow((d + 0.075) / 0.108));
    add(
        &mut c,
        [0.22, 0.31, 0.34],
        glow((d + 0.01) / (0.006 + 0.026 * (x - 0.90).abs())),
    );
    add(&mut c, [0.1, 0.12, 0.31], glow((d - 0.08) / 0.12));
    let d2 = d + 0.12 + 2.3 * (x - 0.85) * (x - 0.85);
    c = mix(c, [0.39, 0.47, 1.], ramp(0.5 - d2 / 0.15) * 0.9);
    add(
        &mut c,
        [0.24, 0.17, 0.26],
        glow(d2 / 0.024) * ramp(5. * x - 3.2),
    );
    // A second train of translucent, offset arcs catches cool daylight.
    let d = y - (0.288 + 1.92 * x - 1.46 * x * x + 0.041 * (7.9 * x).sin());
    let a = ramp((0.78 - x) * 2.2);
    c = mix(c, [0.055, 0.27, 0.70], a * ramp(0.5 + d / 0.047) * 0.73);
    add(&mut c, [0.0, 0.20, 0.22], a * glow((d + 0.05) / 0.19));
    add(
        &mut c,
        [0.30, 0.38, 0.37],
        a * glow((d + 0.008) / (0.009 + 0.046 * x)),
    );
    add(&mut c, [0.095, 0.17, 0.33], a * glow((d - 0.046) / 0.07));
    let d = y - (0.595 + 0.74 * x - 0.46 * x * x + 0.035 * (10.1 * x).sin());
    c = mix(
        c,
        [0.019, 0.62, 0.75],
        ramp(d / 0.05 + 0.5) * (1. - ramp(x * 1.6)),
    );
    add(&mut c, [0.10, 0.31, 0.25], glow(d / 0.028) * glow(x / 0.41));
    add(
        &mut c,
        [0.08, 0.17, 0.16],
        glow((d - 0.059) / 0.065) * glow(x / 0.5),
    );
    // The lower sheet curls towards a narrow luminous rim.
    let k = x - 0.50;
    let d = y - (0.943 - 0.19 * k - 0.82 * k * k + 0.013 * (9.0 * x + 0.38).cos());
    let a = ramp(0.5 + d / (0.008 + 0.027 * x));
    let bottom = mix([0.115, 0.33, 0.89], [0.46, 0.33, 0.83], ramp(x * 1.26));
    c = mix(c, bottom, a * 0.89);
    add(&mut c, [0.18, 0.14, 0.25], glow((d + 0.03) / 0.036));
    add(
        &mut c,
        [0.34, 0.53, 0.66],
        glow((d + 0.0025) / (0.0023 + 0.017 * (x - 0.32).abs()))
            * (0.45 + 0.72 * glow((x - 0.68) / 0.22)),
    );
    add(&mut c, [0.14, 0.14, 0.15], glow((d - 0.033) / 0.033));
    let ridge = d - 0.049 + 0.30 * k + 0.045 * (7. * x).sin();
    c = mix(c, [0.13, 0.50, 0.98], ramp(0.51 + ridge / 0.065) * 0.83);
    add(
        &mut c,
        [0.47, 0.33, 0.28],
        glow((ridge - 0.006) / (0.013 + 0.023 * (x - 0.58).abs())),
    );
    add(
        &mut c,
        [0.37, 0.28, 0.25],
        mist((x - 0.90) / 0.22, (y - 0.86) / 0.24),
    );
    // Keep the reading area below the lettering out of the bright ribbons,
    // including the longer lines at compact widths.
    let shade = mist(((x - 0.5) / 0.367).powi(2), (y - 0.662) / 0.156);
    mix(c, [0.024, 0.100, 0.263], 0.57 * shade)
}

// Light on a rounded ridge. nx and ny are the projected surface normal.
// Include a soft white strip light, internal reflection at the silhouette,
// dispersed highlights at opposing angles and a thin downstream caustic.
pub(super) fn lens(x: f32, y: f32, nx: f32, ny: f32) -> Color {
    let edge = (nx * nx + ny * ny).clamp(0., 1.);
    let z = (1. - edge).sqrt();
    let bend = 0.12 + 0.20 * edge;
    let u = x - nx * bend;
    let v = y - ny * bend * 1.25;
    let mut c = sky(u, v);
    let roll = (u * 11.2 - v * 8.9 + 1.2 * (6.9 * u).sin()).sin();
    let strip = 0.36 + 0.53 * glow((ny + 0.28 + roll * 0.17) / 0.55);
    c = mix(c, [0.76, 0.94, 1.], strip * (0.94 - edge * 0.50));
    add(
        &mut c,
        [0.09, 0.22, 0.19],
        glow((ny - 0.34 + 0.15 * roll) / 0.27),
    );
    let key = -0.40 * nx - 0.81 * ny + 0.44 * z;
    let fill = 0.42 * nx + 0.74 * ny + 0.49 * z;
    add(&mut c, [0.64, 0.71, 0.75], ramp((key - 0.68) * 5.3));
    add(&mut c, [0.36, 0.38, 0.61], ramp((fill - 0.78) * 5.8));
    add(
        &mut c,
        [0.46, 0.22, 0.24],
        glow((ny - 0.69 + 0.22 * nx + 0.12 * roll) / 0.125),
    );
    add(
        &mut c,
        [0.43, 0.30, 0.28],
        glow((ny + 0.72 - 0.2 * nx) / 0.11),
    );
    let rim = ramp((edge - 0.69) * 3.8);
    mix(c, [0.995, 1., 1.], rim * 0.91)
}
