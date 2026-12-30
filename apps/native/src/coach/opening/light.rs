//! Paint above the real, clipped control. The cutout and the rim share the
//! same contour. No second copy of the control, mouse region or screenshot.
use super::*;

const LIGHT: u32 = 0x79eeff;
const DARK: u32 = 0x11233a;

fn cutout(bounds: Bounds<Pixels>, focus: Option<Bounds<Pixels>>, veil: Background, w: &mut Window) {
    let Some(b) = focus else {
        w.paint_quad(fill(bounds, veil));
        return;
    };
    let r = px(16.).min(b.size.height * 0.5).min(b.size.width * 0.5);
    let mut mask = PathBuilder::fill();
    mask.move_to(bounds.origin);
    mask.line_to(bounds.top_right());
    mask.line_to(bounds.bottom_right());
    mask.line_to(bounds.bottom_left());
    mask.close();
    // GPUI's fill rule is even-odd. Both contours belong to one draw.
    beacon::contour(&mut mask, b, r);
    if let Ok(path) = mask.build() {
        w.paint_path(path, veil);
    }
    for (width, alpha) in [(16., 22), (9., 38), (5., 65), (2.5, 255)] {
        let mut path = PathBuilder::stroke(px(width));
        beacon::contour(&mut path, b, r);
        if let Ok(path) = path.build() {
            w.paint_path(path, tint(LIGHT, alpha));
        }
    }
}

fn arrow(tip: Point<Pixels>, tail: Point<Pixels>, w: &mut Window) {
    let v = tail - tip;
    let length = v.magnitude() as f32;
    if length < 21. {
        return;
    }
    let d = v * (1. / length);
    let perpendicular = point(-d.y, d.x);
    let bend = perpendicular * (length * 0.14);
    let mid = tip + v * 0.6 + bend;
    let wing = (length * 0.33).clamp(8., 15.);
    // Reuse the tangent at the tip so the two sides meet symmetrically.
    let tangent = (mid - tip) * (1. / (mid - tip).magnitude() as f32);
    let across = point(-tangent.y, tangent.x);
    for (weight, color) in [(6., tint(DARK, 190)), (3.2, rgb(LIGHT))] {
        let mut path = PathBuilder::stroke(px(weight));
        path.move_to(tail);
        path.curve_to(tip, mid);
        path.move_to(tip + tangent * wing - across * (wing * 0.68));
        path.line_to(tip);
        path.line_to(tip + tangent * wing + across * (wing * 0.68));
        if let Ok(path) = path.build() {
            w.paint_path(path, color);
        }
    }
}

fn clipped(screen: Bounds<Pixels>, target: Bounds<Pixels>) -> Bounds<Pixels> {
    target.dilate(px(4.)).intersect(&screen.dilate(px(-2.)))
}

pub(super) fn tour(
    screen: Bounds<Pixels>,
    focus: Option<Bounds<Pixels>>,
    start: Pixels,
    rail: Pixels,
    field: Option<std::sync::Arc<RenderImage>>,
    w: &mut Window,
) {
    let veil = linear_gradient(
        110.,
        linear_color_stop(tint(0x041832, 207), 0.),
        linear_color_stop(tint(0x091a36, 255), 0.52),
    );
    let hole = focus.map(|b| clipped(screen, b));
    if hole.is_none() && rail == px(0.) {
        w.paint_quad(fill(screen, rgb(0x061b39)));
    }
    cutout(screen, hole, veil, w);
    if let Some(field) = field {
        let x = hole.map_or(rail, |b| rail.max(b.right()));
        let at = Bounds::from_corners(screen.origin + point(x, px(0.)), screen.bottom_right());
        let _ = w.paint_image(at, at, Corners::default(), field, 0, false);
    }
    if let Some(b) = hole {
        let tip = point(b.right() + px(13.), b.center().y);
        let tail = point((start - px(26.)).min(tip.x + px(104.)), tip.y);
        arrow(tip, tail, w);
    }
}

/// Keep the document and the real input readable while working. Only the
/// decoration is painted here, so it cannot capture a drag, click or scroll.
pub(in super::super) fn case(
    screen: Bounds<Pixels>,
    focus: Option<Bounds<Pixels>>,
    step: usize,
    reading: bool,
    overlays: [Bounds<Pixels>; 2],
    targets: &crate::coach::inspect::Targets,
    w: &mut Window,
) {
    let hole = focus
        .filter(|b| b.size.width >= px(10.) && b.size.height >= px(10.))
        .map(|b| clipped(screen, b));
    let alpha = match step {
        // A reading stop highlights one part of the page. If the user has
        // scrolled it away, don't darken the entire page or point elsewhere.
        _ if reading => {
            if hole.is_some() {
                170
            } else {
                20
            }
        }
        2 => 122,
        3 | 5 | 6 => {
            if hole.is_some() {
                58
            } else {
                20
            }
        }
        _ => 88,
    };
    cutout(screen, hole, tint(0x081932, alpha).into(), w);
    let Some(b) = hole else { return };
    if let Some((tip, tail)) = direction(screen, b, overlays, targets) {
        arrow(tip, tail, w);
    }
}

// Reserve a corridor for both the arrowhead and the curved stem. A short
// arrow in free space is more useful than a long one over a second button.
// Never erase another control, table value or input just to add an arrow.
type Rect = Bounds<Pixels>;
type Pos = Point<Pixels>;

fn direction(
    screen: Rect,
    b: Rect,
    overlays: [Rect; 2],
    targets: &crate::coach::inspect::Targets,
) -> Option<(Pos, Pos)> {
    let center = b.center();
    let north = point(center.x, b.top() - px(13.));
    let south = point(center.x, b.bottom() + px(13.));
    let west = point(b.left() - px(13.), center.y);
    let east = point(b.right() + px(13.), center.y);
    let scale = if screen.size.width > px(900.) {
        74.
    } else {
        46.
    };
    let space = screen.dilate(px(-4.));
    for length in [scale, 30.] {
        let along = point(px(length), px(0.));
        let down = point(px(0.), px(length));
        for (tip, tail) in [
            (north, north - down),
            (south, south + down),
            (east, east + along),
            (west, west - along),
        ] {
            let span = Bounds::from_corners(
                point(tip.x.min(tail.x), tip.y.min(tail.y)),
                point(tip.x.max(tail.x), tip.y.max(tail.y)),
            )
            .dilate(px(if length > 40. { 17. } else { 12. }));
            if !(space.contains(&span.origin) && space.contains(&span.bottom_right()))
                || overlays.iter().any(|r| r.intersects(&span))
            {
                continue;
            }
            let mut blocked = false;
            targets.for_each_visible(|subject, r| {
                let protects = matches!(
                    subject,
                    Subject::Action
                        | Subject::Control(_)
                        | Subject::Field(_)
                        | Subject::Number
                        | Subject::Column(..)
                        | Subject::Page(_)
                        | Subject::Feedback
                        | Subject::Region(
                            "form-title"
                                | "reading-original"
                                | "reading-hits"
                                | "import-columns"
                                | "import-body"
                        )
                );
                if protects
                    && r.intersects(&span)
                    && !b.contains(&r.center())
                    && !r.contains(&b.center())
                {
                    blocked = true;
                }
            });
            if !blocked {
                return Some((tip, tail));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Subject, direction, point, px, size};
    use crate::coach::inspect::Targets;
    #[test]
    fn dismiss_arrow_avoids_neighboring_primary_action_or_yields_to_the_halo() {
        let b = |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let targets = Targets::default();
        let screen = b(0., 0., 724., 501.);
        let button = b(476., 425., 60., 36.);
        let overlays = [b(220., 220., 364., 186.), b(616., 274., 52., 52.)];
        targets.record(Subject::Action, false, b(547., 425., 111., 36.));
        let (_, tail) = direction(screen, button, overlays, &targets).unwrap();
        assert!(tail.x < button.left());
        targets.record(
            Subject::Control("adjacent".into()),
            false,
            b(380., 425., 83., 36.),
        );
        assert!(direction(screen, button, overlays, &targets).is_none());
    }
}
