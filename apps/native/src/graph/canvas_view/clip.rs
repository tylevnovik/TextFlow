//! Bound tessellation and rasterization by what the user can actually see.
//! A socket cubic is the endpoint segment at s=t²(3−2t), plus
//! (3t(1−t)·((1−2t)·arm + shift), 0). Clip that segment conservatively, then extract
//! the corresponding *exact* piece of the original curve by subdivision.
type Pair = (f32, f32);
type Curve = [Pair; 4];
const PAD: f32 = 10.;

fn range(a: f32, b: f32, limit: f32, extra: f32, lo: &mut f32, hi: &mut f32) -> bool {
    let min = -PAD - extra;
    let max = limit + PAD + extra;
    if a == b {
        return (min..=max).contains(&a);
    }
    let l = (min - a) / (b - a);
    let r = (max - a) / (b - a);
    *lo = lo.max(l.min(r));
    *hi = hi.min(l.max(r));
    *lo <= *hi
}

fn inverse(s: f32, upper: bool) -> f32 {
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..16 {
        let t = (lo + hi) * 0.5;
        if t * t * (3. - 2. * t) < s {
            lo = t;
        } else {
            hi = t;
        }
    }
    if upper { hi } else { lo }
}
fn split([a, b, c, d]: Curve, t: f32) -> (Curve, Curve) {
    let lerp = |v: Pair, w: Pair| (v.0 * (1. - t) + w.0 * t, v.1 * (1. - t) + w.1 * t);
    let (ab, bc, cd) = (lerp(a, b), lerp(b, c), lerp(c, d));
    let (p, q) = (lerp(ab, bc), lerp(bc, cd));
    let mid = lerp(p, q);
    ([a, ab, p, mid], [mid, q, cd, d])
}

pub(super) fn visible(from: Pair, to: Pair, arm: f32, shift: f32, size: Pair) -> Option<Curve> {
    let (mut lo, mut hi) = (0., 1.);
    if !range(from.1, to.1, size.1, 0., &mut lo, &mut hi)
        || !range(
            from.0,
            to.0,
            size.0,
            arm.abs() + shift.abs(),
            &mut lo,
            &mut hi,
        )
    {
        return None;
    }
    let mut curve = [
        from,
        (from.0 + arm + shift, from.1),
        (to.0 - arm + shift, to.1),
        to,
    ];
    let last = if hi < 1. {
        let t = inverse(hi, true);
        curve = split(curve, t).0;
        t
    } else {
        1.
    };
    if lo > 0. {
        curve = split(curve, inverse(lo, false) / last).1;
    }
    Some(curve)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_wires_retain_their_anchors_and_separate_in_the_middle() {
        for shift in [-11., 11.] {
            let c = visible((0., 0.), (28., 200.), 16.5, shift, (600., 400.)).unwrap();
            assert_eq!(c[0], (0., 0.));
            assert_eq!(c[3], (28., 200.));
            assert_eq!(split(c, 0.5).0[3], (14. + shift * 0.75, 100.));
        }
    }
    #[test]
    fn tall_and_reversed_curves_preserve_the_visible_ports() {
        let port = (65., 43.);
        let end = (276., 75_000.);
        let size = (600., 412.);
        let c = visible(port, end, 87., 0., size).unwrap();
        assert_eq!(c[0], port);
        assert_eq!(c[1].1, port.1);
        assert!((422.0..425.).contains(&c[3].1));
        let r = visible(end, port, 87., 0., size).unwrap();
        assert_eq!(r[3], port);
        assert_eq!(r[2].1, port.1);
        assert!((422.0..425.).contains(&r[0].1));
        assert!(visible((-100., -12.), (300., -12.), 34., 0., size).is_none());
        assert!(visible((-4_000., 12.), (-900., 400.), 100., 0., size).is_none());
        assert!(visible((-4_000., 12.), (4_000., 400.), 100., 0., size).is_some());
    }
    #[test]
    fn near_view_and_turning_wires_are_never_cut_off_inside() {
        assert!(visible((-12., 5.), (-12., 5.), 96., 0., (400., 300.)).is_some());
        let c = [(100., 27.), (155., 27.), (5., 55.), (60., 55.)];
        assert_eq!(visible(c[0], c[3], 55., 0., (400., 300.)), Some(c));
        let across = visible((700., 700.), (-700., -700.), 87., 0., (400., 300.)).unwrap();
        assert!(across[0].1 > 300. && across[3].1 < 0.);
        // t=1/2 of the original curve is in the trimmed piece too.
        let (mut a, mut b) = (0., 1.);
        for _ in 0..20 {
            let t = (a + b) * 0.5;
            if split(across, t).0[3].1 < 0. {
                b = t;
            } else {
                a = t;
            }
        }
        assert!(split(across, a).0[3].0.abs() < 0.002);
    }
}
