//! Minimap interaction is camera-only. Freeze the projection at pointer down:
//! panning must never move the coordinate system underneath the pointer.
use super::*;

const GUTTER: f32 = 6.;
pub(super) const GRIP: f32 = 13.;
const EDGE: f32 = 14.;

#[derive(Clone, Copy)]
pub(super) struct Navigator {
    pub map: Camera,
    pub lens: Bounds<Pixels>,
}

impl Graph {
    pub(super) fn navigator(&self) -> Navigator {
        let mut map = self.fit(MAP_W, MAP_H - GRIP, 8.);
        // Leave room to grab all sides of the viewport, even for a single node.
        let scale = map.z.min(
            ((MAP_W - 2. * GUTTER) / self.width.max(1.))
                .min((MAP_H - GRIP - 2. * GUTTER) / self.height.max(1.))
                * self.camera.z,
        );
        let center = (MAP_W / 2., (MAP_H - GRIP) / 2.);
        map.x = center.0 + (map.x - center.0) * scale / map.z;
        map.y = GRIP + center.1 + (map.y - center.1) * scale / map.z;
        map.z = scale;
        let ratio = map.z / self.camera.z;
        // Canvas primitives are clipped by a rectangular content mask in GPUI.
        // Intersect the lens with the inset area before drawing its round border.
        let edge = |start: f32, span: f32, lo: f32, hi: f32| {
            let a = start.clamp(lo, hi - 8.);
            let b = (start + span).clamp(a + 8., hi);
            (px(a), px(b - a))
        };
        let (x, width) = edge(
            map.x - self.camera.x * ratio,
            self.width * ratio,
            GUTTER,
            MAP_W - GUTTER,
        );
        let (y, height) = edge(
            map.y - self.camera.y * ratio,
            self.height * ratio,
            GRIP,
            MAP_H - GUTTER,
        );
        Navigator {
            map,
            lens: Bounds::new(point(x, y), size(width, height)),
        }
    }

    pub(super) fn map_offset(&self) -> (f32, f32) {
        let (right, bottom) = self.map_offset;
        (
            right.clamp(EDGE, (self.width - MAP_W - EDGE).max(EDGE)),
            bottom.clamp(EDGE, (self.height - MAP_H - EDGE).max(EDGE)),
        )
    }

    pub(super) fn grab_map(&mut self, e: &MouseDownEvent, nav: Navigator) {
        let at = e.position - self.mini_bounds.get().origin;
        if at.y < px(GRIP) {
            if e.click_count >= 2 {
                self.map_offset = (EDGE, EDGE);
                self.drag = None;
            } else {
                self.drag = Some(Drag::Panel {
                    start: e.position,
                    old: self.map_offset(),
                });
            }
            return;
        }
        let old = self.camera;
        if !nav.lens.contains(&at) {
            self.camera.x = self.width * 0.5 - (f32::from(at.x) - nav.map.x) * old.z / nav.map.z;
            self.camera.y = self.center_y() - (f32::from(at.y) - nav.map.y) * old.z / nav.map.z;
        }
        self.drag = Some(Drag::Navigator {
            start: e.position,
            old,
            anchor: self.camera,
            scale: old.z / nav.map.z,
        });
    }
    pub(super) fn scroll_map(&mut self, delta: Point<Pixels>, horizontal: bool, zoom: bool) {
        if self.drag.is_some() {
            return;
        }
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if zoom {
            self.zoom((dy * 0.003).exp().clamp(0.66, 1.52));
        } else if horizontal {
            self.camera.x += dx + dy;
        } else {
            self.camera.x += dx;
            self.camera.y += dy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Camera, GRIP, GUTTER, Graph, MAP_H, MAP_W, MouseDownEvent, Node, Position, Workflow, point,
        px,
    };
    fn graph() -> Graph {
        let mut g = Graph::default();
        let mut flow = Workflow::default();
        for i in 0..12 {
            flow.nodes.push(Node {
                node_id: i.to_string(),
                position: Position {
                    x: i as f32 * 380.,
                    y: i as f32 * 200.,
                },
                ..Default::default()
            });
        }
        g.load(Some(&flow), true);
        g.layout(1080., 650.);
        g
    }
    #[test]
    fn drag_from_a_grabbed_point_preserves_scale_and_never_edits_the_workflow() {
        let mut g = graph();
        let old = g.camera;
        let nav = g.navigator();
        let start = nav.lens.center();
        g.grab_map(
            &MouseDownEvent {
                position: start,
                ..Default::default()
            },
            nav,
        );
        assert_eq!(old.x, g.camera.x);
        g.follow(start + point(px(13.), px(2.)));
        assert!((g.camera.x - old.x + 13. * old.z / nav.map.z).abs() < 0.001);
        assert_eq!(g.camera.z, old.z);
        g.release(true);
        assert_eq!((g.camera.x, g.camera.y), (old.x, old.y));
        assert!(!g.dirty && g.undo.is_empty());
        g.scroll_map(point(px(2.), px(35.)), false, false);
        assert_eq!(
            (g.camera.x, g.camera.y, g.camera.z),
            (old.x + 2., old.y + 35., old.z)
        );
    }
    #[test]
    fn viewport_stays_inside_rounded_gutter_after_extreme_pan_and_zoom() {
        let mut g = graph();
        for z in [0.09, 0.65, 1., 1.85] {
            for x in [-90000., 0., 50000.] {
                g.camera = Camera { x, y: -x, z };
                let lens = g.navigator().lens;
                assert!(lens.origin.x >= px(GUTTER) && lens.origin.y >= px(GRIP));
                assert!(
                    lens.right() <= px(MAP_W - GUTTER + 0.001)
                        && lens.bottom() <= px(MAP_H - GUTTER + 0.001)
                );
                assert!(lens.size.width >= px(7.999) && lens.size.height >= px(7.999));
            }
        }
    }
}
