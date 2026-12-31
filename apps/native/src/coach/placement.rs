//! Window-local, logical pixels. Only a completed drag changes the saved position.
use super::*;

pub(super) const ORB: f32 = 52.;
const DEFAULT: [f32; 2] = [1., 0.62];
const GAP: f32 = 10.;
const EDGE: f32 = 14.;
const TOP: f32 = 78.;
const SLOT: f32 = 64.;
pub(super) const HIGHLIGHT_PADDING: f32 = 9.;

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

/// A lesson may highlight just one thing. The user still needs the real
/// buttons, the field being edited and the values they're reading.
#[derive(Default)]
pub(super) struct Obstacles {
    pub target: Option<Bounds<Pixels>>,
    pub actions: Vec<Bounds<Pixels>>,
    pub content: Vec<Bounds<Pixels>>,
    pub numbers: Vec<Bounds<Pixels>>,
    // A collapsed launcher can fit in gaps that the full card cannot.
    // Prefer these gaps to covering a toolbar button or the navigation rail.
    pub controls: Vec<Bounds<Pixels>>,
    pub other: Vec<Bounds<Pixels>>,
}

#[derive(Default, PartialEq, PartialOrd)]
struct Covered {
    target: f32,
    actions: f32,
    content: f32,
    numbers: f32,
}

impl Obstacles {
    fn covered(&self, ball: Bounds<Pixels>, panel: Option<Bounds<Pixels>>) -> Covered {
        let area = |b: &Bounds<Pixels>| {
            if b.is_empty()
                || ![b.left(), b.top(), b.right(), b.bottom()]
                    .iter()
                    .all(|v| v.as_f32().is_finite())
            {
                return 0.;
            }
            let b = b.dilate(px(4.));
            overlap(ball, b) + panel.map_or(0., |card| overlap(card, b))
        };
        Covered {
            target: self.target.as_ref().map_or(0., area),
            actions: self.actions.iter().map(area).sum(),
            content: self.content.iter().map(area).sum(),
            numbers: self.numbers.iter().map(area).sum(),
        }
    }

    pub fn obstructed(&self, at: Point<Pixels>) -> bool {
        self.covered(Bounds::new(at, diameter()), None) != Covered::default()
    }

    /// In a dense result table a gap between numeric columns can in fact be
    /// the term column. Use the middle of the quick toolbar, clear of its
    /// title and actions. Anchor to the toolbar, never to the selected row.
    pub(super) fn table_dock(
        &self,
        viewport: Size<Pixels>,
        home: Point<Pixels>,
        table: Bounds<Pixels>,
        search: Bounds<Pixels>,
        adjust: Bounds<Pixels>,
    ) -> Option<Bounds<Pixels>> {
        let resting = Bounds::new(home, diameter());
        if !table.intersects(&resting) || !self.numbers.iter().any(|b| b.intersects(&resting)) {
            return None;
        }
        let center = point(table.center().x, adjust.center().y);
        let mut at = drag(viewport, center - point(px(ORB / 2.), px(ORB / 2.)), false);
        // At compact height the measured search field can begin just above
        // the 78 + 52 px inset. Borrow at most 3 px from the top margin.
        at.y = at.y.min(search.top() - px(ORB + 1.)).max(px(TOP - 3.));
        let ball = Bounds::new(at, diameter());
        let hit = ball.dilate(px(0.5));
        (hit.right() + px(GAP) <= adjust.left()
            && hit.bottom() <= search.top()
            && !hit.intersects(&table)
            && !self
                .actions
                .iter()
                .chain(&self.content)
                .any(|r| hit.intersects(r)))
        .then_some(ball)
    }

    fn secondary(&self, ball: Bounds<Pixels>, panel: Option<Bounds<Pixels>>) -> (usize, f32) {
        self.other
            .iter()
            .map(|b| {
                let b = b.dilate(px(4.));
                overlap(ball, b) + panel.map_or(0., |card| overlap(card, b))
            })
            .filter(|&area| area > 0.)
            .fold((0, 0.), |(n, sum), area| (n + 1, sum + area))
    }
}

/// Probe fixed nearby slots instead of tracking a scrolling rectangle pixel by
/// pixel. Never feed a temporary avoidance position back into the next frame.
pub(super) fn clear_orb(
    viewport: Size<Pixels>,
    at: Point<Pixels>,
    avoid: &Obstacles,
) -> Point<Pixels> {
    let at = drag(viewport, at, false);
    let mut best = at;
    let mut least = None;
    let slots = |span: Pixels| {
        [0., -1., 1., -2., 2., -3., 3.]
            .into_iter()
            .map(|n| px(n * SLOT))
            .chain([-span, span])
    };
    // If an entire side of the grid contains numbers, don't immediately
    // jump to the opposite edge. Look in the gaps between columns too.
    let columns = [0.25, 0.5, 0.75]
        .into_iter()
        .map(|fraction| (viewport.width - px(ORB)) * fraction - at.x);
    for dx in slots(viewport.width).chain(columns) {
        for dy in slots(viewport.height) {
            // On short windows a preview can fill the entire right edge
            // between its toolbar and footer. Include the slots diagonally
            // beside them and let distance prefer a closer position.
            let pos = drag(viewport, at + point(dx, dy), false);
            let ball = Bounds::new(pos, diameter());
            let covered = avoid.covered(ball, None);
            let travel = pos - at;
            let score = (
                covered.target > 0.,
                covered.actions,
                covered.content > 0.,
                covered.numbers > 0.,
                avoid.controls.iter().any(|b| ball.intersects(b)),
                // Only use the opposite edge to clear a real obstruction.
                // The generic document surface covers the entire work area
                // and would otherwise push the ball onto the navigation rail.
                travel.x.abs().max(travel.y.abs()) > px(3. * SLOT),
                avoid.secondary(ball, None).0,
                travel.magnitude(),
            );
            if score == (false, 0., false, false, false, false, 0, 0.) {
                return at;
            }
            if least.is_none_or(|v| score < v) {
                least = Some(score);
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
    avoid: &Obstacles,
) -> (Point<Pixels>, Point<Pixels>) {
    let at = drag(viewport, at, false);
    let panel = size(extent(panel.width), extent(panel.height));
    let tight = extent(viewport.width) < panel.width + px(ORB + GAP + 2. * EDGE)
        && extent(viewport.height) < panel.height + px(ORB + GAP + TOP + EDGE);
    let balls = limits(viewport, diameter(), tight);
    let mut cards = limits(viewport, panel, tight);
    let mut best = (at, cards.origin);
    let has_target =
        avoid.target.is_some() || !avoid.content.is_empty() || !avoid.numbers.is_empty();
    // A wide form field can leave just enough room above it at minimum
    // window height. Let the card slide there without moving the ball into
    // the title bar. Prefer the regular inset whenever the target fits.
    // The outline can be larger than the actual control. Keep the entire
    // hit rectangle clear, including half a pixel for the final snap.
    let hit = avoid.target.map(|area| {
        let actual = area.dilate(px(0.5 - HIGHLIGHT_PADDING));
        if actual.is_empty() { area } else { actual }
    });
    let inset = cards.top();
    if has_target && !tight {
        let mut end = cards.bottom_right();
        let margin = px(9.).min(inset);
        // A wrapped card can miss the space below a paired row by a
        // fraction of a pixel. Give up the decorative bottom margin
        // before giving up a whole column. Keep the orb's drag limits.
        if let Some(hit) = hit
            && hit.bottom() > end.y
        {
            let flush = extent(viewport.height) - panel.height;
            if hit.bottom() <= flush {
                end.y = (flush - margin).max(hit.bottom());
            }
        }
        cards = Bounds::from_corners(point(cards.left(), margin), end);
    }
    let mut least = None;
    let anchors = [
        at,
        clear_orb(viewport, at, avoid),
        balls.top_right(),
        balls.bottom_right(),
        balls.origin,
        balls.bottom_left(),
        // Dock just inside the opposite rail. For example, both the
        // highlighted left navigation item and the right action strip can
        // stay exposed when the chart fills the lower part of a window.
        point(cards.left() + panel.width + px(ORB + GAP * 2.), balls.top()),
        point(cards.right() - px(ORB * 2. + GAP * 2.), balls.top()),
    ];
    // In a compact chart view the space between the highlighted sidebar
    // and the first quick action can be only a pixel wider than the pair.
    // Include a flush fit on either side of the highlighted rail.
    let beside_target = avoid.target.into_iter().flat_map(|target| {
        let start = target.right() + px(1.);
        [
            point(start, balls.top()),
            point(start + panel.width + px(GAP), balls.top()),
            // Slide the card directly above or below a wide file row. On
            // the opposite edge the ball can sit beside the same row.
            point(balls.left(), target.bottom() - px(ORB + GAP)),
            point(balls.right(), target.bottom() - px(ORB + GAP)),
            point(balls.left(), target.top() + px(GAP)),
            point(balls.right(), target.top() + px(GAP)),
        ]
    });
    for anchor in anchors.into_iter().chain(beside_target) {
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
                let covered = avoid.covered(ball, Some(card));
                let (count, text) = avoid.secondary(ball, Some(card));
                // The focus outline has extra clearance. At fractional DPI,
                // two placements can differ by a fraction of a pixel there.
                // Keep the target clickable and the real buttons exposed
                // before comparing any of those padded areas.
                let target = hit
                    .map(|hit| {
                        (
                            ball.contains(&hit.center()) || card.contains(&hit.center()),
                            ball.intersects(&hit) || card.intersects(&hit),
                        )
                    })
                    .unwrap_or_default();
                let blocked = avoid
                    .actions
                    .iter()
                    .filter(|b| {
                        let b = b.dilate(px(0.5)); // allow the final pixel snap
                        ball.intersects(&b) || card.intersects(&b)
                    })
                    .count();
                let score = (
                    overlap(ball.dilate(px(GAP - 0.5)), card),
                    target,
                    blocked,
                    // Prefer a clear chart over saving a few pixels of
                    // cosmetic padding around the highlighted control.
                    avoid.content.iter().any(|r| {
                        let r = r.dilate(px(0.5));
                        ball.intersects(&r) || card.intersects(&r)
                    }),
                    covered,
                    origin.y < inset,
                    // Keep the launcher where the user left it if the card can
                    // clear the target, actions and reading area from there.
                    // A newly highlighted sidebar item alone is no reason to
                    // jump across the window to spare an unrelated control.
                    (pos - at).magnitude() > 0.5,
                    count,
                    (pos - at).magnitude(),
                    text,
                );
                if score
                    == (
                        0.,
                        (false, false),
                        0,
                        false,
                        Covered::default(),
                        false,
                        false,
                        0,
                        0.,
                        0.,
                    )
                {
                    return (pos, origin);
                }
                if least.as_ref().is_none_or(|v| score < *v) {
                    least = Some(score);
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
        Bounds, DEFAULT, Obstacles, Pixels, beside, clear_orb, diameter, drag, orb, place, point,
        px, relative, size,
    };

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn aim(target: Bounds<Pixels>) -> Obstacles {
        Obstacles {
            target: Some(target),
            ..Default::default()
        }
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
        let moved = clear_orb(window, at, &aim(target));
        assert!(!Bounds::new(moved, diameter()).intersects(&target));
        assert!((moved - at).magnitude() <= 128.);
        for y in [226.75, 228.25, 230.] {
            assert_eq!(clear_orb(window, at, &aim(rect(650., y, 64., 31.))), moved);
        }
        assert_eq!(clear_orb(window, at, &Obstacles::default()), at);
        assert_eq!(clear_orb(window, at, &aim(rect(0., 0., 724., 501.))), at);
    }

    #[test]
    fn document_surface_does_not_push_the_ball_onto_navigation() {
        let viewport = size(px(1296.), px(832.));
        let home = orb(viewport, None);
        let row = rect(242., 186., 634., 39.);
        let mut avoid = Obstacles {
            target: Some(row.dilate(px(9.))),
            content: vec![row],
            other: vec![rect(217., 76., 1068., 746.)],
            ..Default::default()
        };
        assert_eq!(clear_orb(viewport, home, &avoid), home);
        // A real action nested in the surface still warrants a nearby move.
        avoid.other.push(rect(1210., 520., 58., 30.));
        let rest = clear_orb(viewport, home, &avoid);
        assert_eq!((rest - home).magnitude(), 64.);
        assert!(!Bounds::new(rest, diameter()).intersects(&avoid.other[1]));
    }

    #[test]
    fn compact_preview_keeps_reading_options_and_confirmation_visible() {
        let window = size(px(724.), px(501.));
        let home = orb(window, None);
        let avoid = Obstacles {
            other: vec![
                rect(364., 197., 344., 252.),
                rect(602., 114., 106., 39.),
                rect(603., 452., 105., 39.),
                rect(540., 74., 168., 40.),
            ],
            ..Default::default()
        };
        let rest = clear_orb(window, home, &avoid);
        let ball = Bounds::new(rest, diameter());
        assert!(avoid.other.iter().all(|b| !ball.intersects(b)));
        assert_eq!(clear_orb(window, home, &Obstacles::default()), home);
    }

    #[test]
    fn flips_around_the_saved_position_and_prioritizes_the_button() {
        let window = size(px(1280.), px(800.));
        let panel = size(px(338.), px(160.));
        let at = point(px(580.), px(300.));
        let (ball, left) = place(window, at, panel, &Obstacles::default());
        assert_eq!(ball, at);
        assert_eq!(left, point(px(232.), px(246.)));
        let button = rect(0., 0., 570., 800.);
        let text = rect(570., 0., 710., 800.);
        let (ball, right) = place(
            window,
            at,
            panel,
            &Obstacles {
                other: vec![text],
                ..aim(button)
            },
        );
        assert_eq!(ball, at);
        assert_eq!(right, point(px(642.), px(246.)));
        let (ball, card) = place(window, at, panel, &aim(rect(578., 299., 56., 54.)));
        assert_ne!(ball, at);
        assert!(!Bounds::new(card, panel).intersects(&Bounds::new(ball, diameter())));
    }

    #[test]
    fn fractional_mapping_clearance_never_outranks_an_actual_submit_button() {
        // At 175% the two sides of a centered dialog can differ by a single
        // physical pixel. Only the focus padding extends into the panel.
        let viewport = size(px(1050.2858), px(670.2857));
        let submit = rect(714.8571, 590.8571, 93.14286, 30.857143);
        let panel = size(px(348.), px(248.57143));
        for dx in [-1. / 1.75, 0., 1. / 1.75] {
            let field = rect(244.57143 + dx, 257., 561.142_9, 149.);
            let avoid = Obstacles {
                actions: vec![submit],
                content: vec![field],
                ..aim(field.dilate(px(9.)))
            };
            for saved in [None, Some([1., 1.])] {
                let (ball, card) = place(viewport, orb(viewport, saved), panel, &avoid);
                for overlay in [Bounds::new(ball, diameter()), Bounds::new(card, panel)] {
                    assert!(!overlay.intersects(&field));
                    assert!(!overlay.intersects(&submit), "{overlay:?}");
                }
            }
        }
    }

    #[test]
    fn compact_mapping_exposes_the_entire_first_input() {
        let window = size(px(724.), px(501.));
        let field = rect(80., 216., 563., 149.);
        let panel = size(px(328.), px(192.));
        let (ball, card) = place(window, orb(window, None), panel, &aim(field.dilate(px(9.))));
        assert!(!field.intersects(&Bounds::new(card, panel)));
        assert!(!field.intersects(&Bounds::new(ball, diameter())));
        assert!(card.y >= px(8.));
    }

    #[test]
    fn live_search_cannot_push_help_over_preview_or_commit() {
        // The two search hits are on the left. A left placement may cover
        // unused options, but never the example or the actual add button.
        for (w, h, right) in [
            (720., 500., 630.),
            (724., 501., 634.),
            (768., 540., 678.),
            (800., 600., 709.),
        ] {
            let viewport = size(px(w), px(h));
            let top = (h - 410.) * 0.5;
            let search = rect(90., top + 18., right - 90., 38.);
            let preview = rect(326., top + 110., right - 326., 220.);
            let add = rect(right - 106., top + 361., 106., 31.);
            let avoid = Obstacles {
                target: Some(search.dilate(px(9.))),
                actions: vec![add],
                content: vec![search, preview],
                other: vec![rect(90., top + 110., 206., 235.)],
                ..Default::default()
            };
            for saved in [None, Some([1., 1.]), Some([0.66, 0.5])] {
                let home = orb(viewport, saved);
                let rest = clear_orb(viewport, home, &avoid);
                assert!(!avoid.obstructed(rest));
                let panel = size(px(296.), px(229.));
                let (ball, card) = place(viewport, rest, panel, &avoid);
                assert!(!avoid.obstructed(ball));
                assert!(
                    [search, preview, add]
                        .iter()
                        .all(|r| !Bounds::new(card, panel).intersects(r))
                );
                assert_eq!(orb(viewport, saved), home);
            }
        }
    }

    #[test]
    fn fractional_model_actions_stay_clickable_even_with_an_old_saved_position() {
        for (width, height) in [
            (720., 500.),
            (724., 501.),
            (760., 548.),
            (960., 540.),
            (980., 560.),
        ] {
            let viewport = size(px(width), px(height));
            let avoid = Obstacles {
                actions: (0..4)
                    .map(|i| rect(width - 123.43, 258. + 67.71 * i as f32, 87.43, 30.86))
                    .collect(),
                ..Default::default()
            };
            let button = rect(width - 85.14, 325.71, 49.14, 30.86);
            assert!(Bounds::new(orb(viewport, None), diameter()).contains(&button.center()));
            let at = button.center() - point(px(26.), px(26.));
            let home = orb(viewport, Some(super::relative(viewport, at)));
            assert!(avoid.obstructed(home));
            let rest = clear_orb(viewport, home, &avoid);
            assert!(!avoid.obstructed(rest));
            let panel = size(px(328.), px(264.));
            let (ball, card) = place(viewport, rest, panel, &avoid);
            assert!(!avoid.obstructed(ball));
            assert!(
                avoid
                    .actions
                    .iter()
                    .all(|r| !Bounds::new(card, panel).intersects(r))
            );
        }
    }

    #[test]
    fn file_row_below_the_header_stays_fully_clickable_at_fractional_scale() {
        let view = size(px(724.), px(501.14));
        let panel = size(px(328.), px(139.43));
        let row = rect(178.29, 273.71, 500.57, 31.43);
        let avoid = Obstacles {
            target: Some(row.dilate(px(super::HIGHLIGHT_PADDING))),
            actions: vec![rect(125., 74., 545., 34.), rect(510., 433., 168., 33.)],
            ..Default::default()
        };
        for at in [orb(view, None), point(px(14.), px(78.))] {
            let (ball, card) = place(view, at, panel, &avoid);
            for b in [Bounds::new(ball, diameter()), Bounds::new(card, panel)] {
                assert!(!b.intersects(&row));
                assert!(avoid.actions.iter().all(|button| !button.intersects(&b)));
            }
        }
    }
    #[test]
    fn compact_chart_and_quick_actions_fit_next_to_the_highlighted_rail() {
        let view = size(px(724.), px(501.14));
        let panel = size(px(328.), px(161.14));
        let avoid = Obstacles {
            target: Some(rect(15., 120., 45., 34.).dilate(px(9.))),
            actions: vec![
                rect(494., 26., 209., 31.),
                rect(462., 91., 237., 28.),
                rect(560., 132., 141., 32.),
            ],
            content: vec![rect(108.57, 219.43, 574.86, 219.43)],
            ..Default::default()
        };
        let (at, origin) = place(view, orb(view, None), panel, &avoid);
        for item in [Bounds::new(at, diameter()), Bounds::new(origin, panel)] {
            for r in avoid
                .target
                .iter()
                .chain(&avoid.content)
                .chain(&avoid.actions)
            {
                assert!(!item.intersects(r), "{item:?} touches {r:?}");
            }
        }
    }
    #[test]
    fn chart_can_share_a_short_window_with_a_highlighted_sidebar_and_toolbar() {
        let viewport = size(px(724.), px(501.));
        let panel = size(px(328.), px(181.));
        let avoid = Obstacles {
            target: Some(rect(15., 120., 45., 34.).dilate(px(9.))),
            actions: vec![rect(494., 26., 209., 31.), rect(584., 85., 116., 71.)],
            content: vec![rect(106., 215., 578., 224.)],
            ..Default::default()
        };
        let rest = clear_orb(viewport, orb(viewport, None), &avoid);
        let (ball, card) = place(viewport, rest, panel, &avoid);
        assert!(!avoid.obstructed(ball));
        let panel = Bounds::new(card, panel);
        assert!(
            avoid
                .target
                .iter()
                .chain(&avoid.actions)
                .chain(&avoid.content)
                .all(|b| !b.intersects(&panel))
        );
    }

    #[test]
    fn a_distant_hint_does_not_pull_the_launcher_off_its_saved_position() {
        let viewport = size(px(1280.), px(800.));
        let parked = point(px(1200.), px(610.));
        let obstacles = Obstacles {
            target: Some(rect(20., 172., 166., 40.)),
            other: vec![rect(900., 530., 260., 178.)],
            ..Default::default()
        };
        let panel = size(px(348.), px(242.));
        let (ball, origin) = place(viewport, parked, panel, &obstacles);
        assert_eq!(ball, parked);
        assert!(!Bounds::new(origin, panel).intersects(&obstacles.target.unwrap()));
    }

    #[test]
    fn changing_query_length_does_not_relocate_the_orb() {
        let window = size(px(724.), px(501.));
        let at = orb(window, None);
        let avoid = Obstacles {
            other: vec![rect(408., 330., 298., 155.)],
            ..Default::default()
        };
        for height in [168., 214., 355.] {
            let (ball, card) = place(window, at, size(px(328.), px(height)), &avoid);
            assert_eq!(ball, at);
            assert!(card.x < ball.x);
        }
        let window = size(px(1280.), px(800.));
        let rank = rect(800., 362., 445., 249.);
        let ball = clear_orb(
            window,
            orb(window, None),
            &Obstacles {
                content: vec![rank],
                ..Default::default()
            },
        );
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
                let (ball, card) = place(window, at, panel, &Obstacles::default());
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
        assert_eq!(
            place(tiny, at, size(px(338.), px(160.)), &Obstacles::default()),
            (at, at)
        );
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
