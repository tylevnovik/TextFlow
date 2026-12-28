//! Window-local, logical pixels. Only a completed drag changes the saved position.
use super::*;

pub(super) const ORB: f32 = 52.;
const DEFAULT: [f32; 2] = [1., 0.62];
const GAP: f32 = 10.;
const EDGE: f32 = 14.;
const TOP: f32 = 78.;

/// Give tall work areas (especially compact tables and canvases) a full
/// side of the window. When there is no legible side column the normal
/// placement solver can still put a full-size card above or below the target.
pub(super) fn beside(viewport: Size<Pixels>, target: Bounds<Pixels>) -> Option<f32> {
    if target.size.height < viewport.height * 0.5 {
        return None;
    }
    let free = target.left().max(viewport.width - target.right()).as_f32() - EDGE - GAP;
    (222.0..328.0).contains(&free).then(|| free.floor())
}

fn diameter() -> Size<Pixels> {
    size(px(ORB), px(ORB))
}

fn extent(v: Pixels) -> Pixels {
    if v.as_f32().is_finite() {
        v.max(px(0.))
    } else {
        px(0.)
    }
}

/// Valid top-left positions. Sacrifice the insets before clipping a control.
fn limits(viewport: Size<Pixels>, item: Size<Pixels>, tight: bool) -> Bounds<Pixels> {
    let edge = px(if tight { 0. } else { EDGE });
    let top = px(if tight { 0. } else { TOP });
    let right = (extent(viewport.width) - item.width - edge).max(px(0.));
    let bottom = (extent(viewport.height) - item.height - edge).max(px(0.));
    Bounds::from_corners(
        point(edge.min(right), top.min(bottom)),
        point(right, bottom),
    )
}

pub(super) fn orb(viewport: Size<Pixels>, saved: Option<[f32; 2]>) -> Point<Pixels> {
    let bounds = limits(viewport, diameter(), false);
    let [x, y] = saved
        .filter(|v| v.iter().all(|n| n.is_finite()))
        .unwrap_or(DEFAULT);
    bounds.origin
        + point(
            bounds.size.width * x.clamp(0., 1.),
            bounds.size.height * y.clamp(0., 1.),
        )
}

/// During a drag follow the pointer continuously. Snap only on release.
pub(super) fn drag(viewport: Size<Pixels>, proposed: Point<Pixels>, snap: bool) -> Point<Pixels> {
    let bounds = limits(viewport, diameter(), false);
    if !proposed.x.as_f32().is_finite() || !proposed.y.as_f32().is_finite() {
        return orb(viewport, None);
    }
    let axis = |v: Pixels, lo, hi| {
        let v = v.clamp(lo, hi);
        let reach = px(10.).min((hi - lo) * 0.15);
        if snap && v - lo <= reach {
            lo
        } else if snap && hi - v <= reach {
            hi
        } else {
            v
        }
    };
    point(
        axis(proposed.x, bounds.left(), bounds.right()),
        axis(proposed.y, bounds.top(), bounds.bottom()),
    )
}

pub(super) fn relative(viewport: Size<Pixels>, at: Point<Pixels>) -> [f32; 2] {
    let bounds = limits(viewport, diameter(), false);
    let offset = drag(viewport, at, false) - bounds.origin;
    let ratio = |v: Pixels, span: Pixels, fallback| {
        if span > px(0.) {
            (v / span).clamp(0., 1.)
        } else {
            fallback
        }
    };
    [
        ratio(offset.x, bounds.size.width, DEFAULT[0]),
        ratio(offset.y, bounds.size.height, DEFAULT[1]),
    ]
}

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> f32 {
    let s = a.intersect(&b).size;
    s.width.as_f32() * s.height.as_f32()
}

// The first rectangle is the live target. Other rectangles are reading areas.
fn covered(
    avoid: &[Bounds<Pixels>],
    ball: Bounds<Pixels>,
    panel: Option<Bounds<Pixels>>,
) -> (f32, f32) {
    let mut areas = avoid.iter().map(|b| {
        if b.is_empty()
            || ![b.left(), b.top(), b.right(), b.bottom()]
                .iter()
                .all(|v| v.as_f32().is_finite())
        {
            return 0.;
        }
        let b = b.dilate(px(4.));
        overlap(ball, b) + panel.map_or(0., |card| overlap(card, b))
    });
    (areas.next().unwrap_or_default(), areas.sum())
}

/// Probe fixed nearby slots instead of tracking a scrolling rectangle pixel by
/// pixel. Never feed a temporary avoidance position back into the next frame.
pub(super) fn clear_orb(
    viewport: Size<Pixels>,
    at: Point<Pixels>,
    avoid: &[Bounds<Pixels>],
) -> Point<Pixels> {
    let at = drag(viewport, at, false);
    let mut best = at;
    let mut least = (true, true, f64::INFINITY);
    for dx in [0., -1., 1., -2., 2., -3., 3.] {
        for dy in [0., -1., 1., -2., 2., -3., 3.] {
            // On short windows a preview can fill the entire right edge
            // between its toolbar and footer. Include the slots diagonally
            // beside them and let distance prefer a closer position.
            let pos = drag(viewport, at + point(px(dx * 64.), px(dy * 64.)), false);
            let (target, text) = covered(avoid, Bounds::new(pos, diameter()), None);
            let score = (target > 0., text > 0., (pos - at).magnitude());
            if score == (false, false, 0.) {
                return at;
            }
            if score < least {
                least = score;
                best = pos;
            }
        }
    }
    best
}

/// Return (temporary orb, attached panel). Try flipping and sliding the panel
/// around the saved position before moving the orb to another part of the window.
pub(super) fn place(
    viewport: Size<Pixels>,
    at: Point<Pixels>,
    panel: Size<Pixels>,
    avoid: &[Bounds<Pixels>],
) -> (Point<Pixels>, Point<Pixels>) {
    let at = drag(viewport, at, false);
    let panel = size(extent(panel.width), extent(panel.height));
    let tight = extent(viewport.width) < panel.width + px(ORB + GAP + 2. * EDGE)
        && extent(viewport.height) < panel.height + px(ORB + GAP + TOP + EDGE);
    let balls = limits(viewport, diameter(), tight);
    let mut cards = limits(viewport, panel, tight);
    let mut best = (at, cards.origin);
    let has_target = avoid.first().is_some_and(|b| !b.is_empty());
    // A wide form field can leave just enough room above it at minimum
    // window height. Let the card slide there without moving the ball into
    // the title bar. Prefer the regular inset whenever the target fits.
    let inset = cards.top();
    if has_target && viewport.height < px(620.) && !tight {
        cards = Bounds::from_corners(point(cards.left(), px(9.).min(inset)), cards.bottom_right());
    }
    let mut least = (
        f32::INFINITY,
        f32::INFINITY,
        true,
        true,
        true,
        f64::INFINITY,
        f32::INFINITY,
    );
    for anchor in [
        at,
        clear_orb(viewport, at, avoid),
        balls.top_right(),
        balls.bottom_right(),
        balls.origin,
        balls.bottom_left(),
    ] {
        for (horizontal, offset) in [
            (true, -panel.width - px(GAP)),
            (true, px(ORB + GAP)),
            (false, -panel.height - px(GAP)),
            (false, px(ORB + GAP)),
        ] {
            // Project along the attachment axis only. Sliding the card across
            // that axis must not pull the orb away from the user's position.
            let pos = if horizontal {
                point(
                    anchor
                        .x
                        .clamp(cards.left() - offset, cards.right() - offset),
                    anchor.y,
                )
            } else {
                point(
                    anchor.x,
                    anchor
                        .y
                        .clamp(cards.top() - offset, cards.bottom() - offset),
                )
            };
            let pos = pos.clamp(&balls.origin, &balls.bottom_right());
            let ball = Bounds::new(pos, diameter());
            for align in [0.5, 0., 1.] {
                let shift = if horizontal {
                    point(offset, (px(ORB) - panel.height) * align)
                } else {
                    point((px(ORB) - panel.width) * align, offset)
                };
                let origin = (pos + shift).clamp(&cards.origin, &cards.bottom_right());
                let card = Bounds::new(origin, panel);
                let (target, text) = covered(avoid, ball, Some(card));
                // Ignore subpixel rounding of the shared gap. Among positions
                // with some text obscured, keep the ball near its saved spot.
                let score = (
                    overlap(ball.dilate(px(GAP - 0.5)), card),
                    target,
                    origin.y < inset,
                    // Ordinary questions can change the card height by several
                    // lines. Only a live target justifies moving the orb.
                    !has_target && (pos - at).magnitude() > 0.5,
                    text > 0.,
                    (pos - at).magnitude(),
                    text,
                );
                if score == (0., 0., false, false, false, 0., 0.) {
                    return (pos, origin);
                }
                if score < least {
                    least = score;
                    best = (pos, origin);
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, DEFAULT, Pixels, beside, clear_orb, diameter, drag, orb, place, point, px,
        relative, size,
    };

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn only_snaps_on_release_near_an_edge() {
        let window = size(px(724.), px(501.));
        let home = orb(window, None);
        assert_eq!(home.x, px(658.));
        assert!(home.y > px(299.) && home.y < px(300.));
        let near = point(px(649.5), px(210.25));
        assert_eq!(drag(window, near, false), near);
        assert_eq!(drag(window, near, true), point(px(658.), near.y));
        let free = point(px(647.5), px(231.25));
        assert_eq!(drag(window, free, true), free);
        assert_eq!(
            drag(window, point(px(-4.), px(600.)), false),
            point(px(14.), px(435.))
        );
    }

    #[test]
    fn relative_position_round_trips_across_fractional_resize() {
        let window = size(px(724.5), px(501.25));
        let at = point(px(175.125), px(345.9375));
        let saved = relative(window, at);
        assert_eq!(orb(window, Some(saved)), at);
        assert_eq!(
            orb(size(px(1280.), px(800.)), Some(saved)),
            point(px(314.), px(570.))
        );
    }

    #[test]
    fn collapsed_avoidance_is_local_and_stable() {
        let window = size(px(724.), px(501.));
        let at = point(px(658.), px(224.25));
        let target = rect(650., 228., 64., 31.);
        let moved = clear_orb(window, at, &[target]);
        assert!(!Bounds::new(moved, diameter()).intersects(&target));
        assert!((moved - at).magnitude() <= 128.);
        for y in [226.75, 228.25, 230.] {
            assert_eq!(clear_orb(window, at, &[rect(650., y, 64., 31.)]), moved);
        }
        assert_eq!(clear_orb(window, at, &[]), at);
        assert_eq!(clear_orb(window, at, &[rect(0., 0., 724., 501.)]), at);
    }

    #[test]
    fn compact_preview_keeps_reading_options_and_confirmation_visible() {
        let window = size(px(724.), px(501.));
        let home = orb(window, None);
        let avoid = [
            Bounds::default(),
            rect(364., 197., 344., 252.),
            rect(602., 114., 106., 39.),
            rect(603., 452., 105., 39.),
            rect(540., 74., 168., 40.),
        ];
        let rest = clear_orb(window, home, &avoid);
        let ball = Bounds::new(rest, diameter());
        assert!(avoid[1..].iter().all(|b| !ball.intersects(b)));
        assert_eq!(clear_orb(window, home, &[]), home);
    }

    #[test]
    fn flips_around_the_saved_position_and_prioritizes_the_button() {
        let window = size(px(1280.), px(800.));
        let panel = size(px(338.), px(160.));
        let at = point(px(580.), px(300.));
        let (ball, left) = place(window, at, panel, &[]);
        assert_eq!(ball, at);
        assert_eq!(left, point(px(232.), px(246.)));
        let button = rect(0., 0., 570., 800.);
        let text = rect(570., 0., 710., 800.);
        let (ball, right) = place(window, at, panel, &[button, text]);
        assert_eq!(ball, at);
        assert_eq!(right, point(px(642.), px(246.)));
        let (ball, card) = place(window, at, panel, &[rect(578., 299., 56., 54.)]);
        assert_ne!(ball, at);
        assert!(!Bounds::new(card, panel).intersects(&Bounds::new(ball, diameter())));
    }

    #[test]
    fn compact_mapping_exposes_the_entire_first_input() {
        let window = size(px(724.), px(501.));
        let field = rect(80., 216., 563., 149.);
        let panel = size(px(328.), px(192.));
        let (ball, card) = place(window, orb(window, None), panel, &[field.dilate(px(9.))]);
        assert!(!field.intersects(&Bounds::new(card, panel)));
        assert!(!field.intersects(&Bounds::new(ball, diameter())));
        assert!(card.y >= px(8.));
    }

    #[test]
    fn changing_query_length_does_not_relocate_the_orb() {
        let window = size(px(724.), px(501.));
        let at = orb(window, None);
        let avoid = [Bounds::default(), rect(408., 330., 298., 155.)];
        for height in [168., 214., 355.] {
            let (ball, card) = place(window, at, size(px(328.), px(height)), &avoid);
            assert_eq!(ball, at);
            assert!(card.x < ball.x);
        }
        let window = size(px(1280.), px(800.));
        let rank = rect(800., 362., 445., 249.);
        let ball = clear_orb(window, orb(window, None), &[Bounds::default(), rank]);
        assert!(!Bounds::new(ball, diameter()).intersects(&rank));
    }

    #[test]
    fn attached_pair_stays_in_bounds_on_compact_and_tight_windows() {
        for (w, h, width, height) in [
            (724., 501., 338., 160.),
            (724.25, 501.75, 354.5, 299.25),
            (390., 230., 331., 190.),
            (324., 550., 310., 288.),
        ] {
            let window = size(px(w), px(h));
            let panel = size(px(width), px(height));
            for saved in [[0., 0.], [1., 1.], [0.5, 0.5], DEFAULT] {
                let at = orb(window, Some(saved));
                let (ball, card) = place(window, at, panel, &[]);
                let ball = Bounds::new(ball, diameter());
                let card = Bounds::new(card, panel);
                assert!(!ball.intersects(&card));
                for b in [ball, card] {
                    assert!(b.left() >= px(0.) && b.top() >= px(0.));
                    assert!(b.right() <= px(w) && b.bottom() <= px(h));
                }
            }
        }
    }

    #[test]
    fn degenerate_inputs_do_not_corrupt_saved_coordinates() {
        let tiny = size(px(31.), px(42.));
        let at = orb(tiny, Some([f32::NAN, f32::INFINITY]));
        assert_eq!(at, point(px(0.), px(0.)));
        assert_eq!(relative(tiny, at), DEFAULT);
        assert_eq!(place(tiny, at, size(px(338.), px(160.)), &[]), (at, at));
        let window = size(px(724.), px(501.));
        let invalid = point(px(f32::NAN), px(f32::INFINITY));
        assert_eq!(drag(window, invalid, true), orb(window, None));
        assert_eq!(orb(window, Some([f32::NAN, 1.])), orb(window, None));
    }

    #[test]
    fn tall_regions_leave_a_readable_side_column_or_keep_the_regular_card() {
        let v = size(px(724.), px(501.));
        assert_eq!(beside(v, rect(249., 73., 466., 419.)), Some(225.));
        assert_eq!(beside(v, rect(91., 132., 329., 304.)), Some(280.));
        assert_eq!(beside(v, rect(249., 73., 466., 35.)), None);
        assert_eq!(beside(v, rect(20., 85., 690., 370.)), None);
        assert_eq!(beside(v, rect(500., 85., 200., 370.)), None);
    }
}
