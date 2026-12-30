//! Legacy workflows spaced their nodes for fixed-height cards. Keep the
//! archived coordinates untouched while making room for every visible socket.
//! The same projection drives rendering, picking, the minimap and centering.
use super::{Axis, Graph, Node, SX, SY, WIDTH, node_height};
use std::collections::BTreeMap;

const CHANNEL: i64 = WIDTH as i64 + 20;
const CLEARANCE: f32 = 14.;

impl Graph {
    pub(super) fn refresh_projection(&mut self) {
        self.groups.refresh(&self.draft);
        self.axis = Axis::from_columns(
            self.draft
                .nodes
                .iter()
                .filter(|n| self.groups.visible(&n.node_id))
                .map(|n| n.position.x)
                .collect(),
        );
        self.space_rows();
    }

    pub(super) fn space_rows(&mut self) {
        self.row_shifts.clear();
        // Stable order resolves exact overlaps. Keep one high-water mark per
        // display column. A range query visits at most 2*CHANNEL+1 entries,
        // even in a very large graph with many nodes on the same column.
        let mut nodes = self
            .draft
            .nodes
            .iter()
            .filter(|n| self.groups.visible(&n.node_id))
            .collect::<Vec<_>>();
        nodes.sort_by(|a, b| a.position.y.total_cmp(&b.position.y));
        let mut bottoms = BTreeMap::<i64, f32>::new();
        for n in nodes {
            let x = (self.axis.map(n.position.x) * SX).round() as i64;
            let y = n.position.y * SY;
            let top = bottoms
                .range(x.saturating_sub(CHANNEL)..=x.saturating_add(CHANNEL))
                .fold(y, |high, (_, bottom)| high.max(*bottom + CLEARANCE));
            if top > y {
                self.row_shifts.insert(n.node_id.clone(), (top - y) / SY);
            }
            bottoms.insert(x, top + node_height(n));
        }
    }

    pub(super) fn visual_y(&self, node: &Node) -> f32 {
        node.position.y
            + self
                .row_shifts
                .get(&node.node_id)
                .copied()
                .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui::{point, px};
    use crate::graph::Drag;
    use crate::workflow::{Port, Position, Workflow};

    fn old_graph() -> Workflow {
        let mut flow = Workflow::default();
        for (id, x, y, ports) in [
            ("below", 0., 310., 2),
            ("router", 0., 0., 5),
            ("next", 420., 310., 1),
            ("overlap", 5., 310., 1),
            ("far", 0., 1440., 1),
        ] {
            flow.nodes.push(Node {
                node_id: id.into(),
                position: Position { x, y },
                outputs: vec![Port::default(); ports],
                ..Default::default()
            });
        }
        flow
    }

    #[test]
    fn view_separates_old_nodes_without_editing_the_workflow_or_adjacent_columns() {
        let flow = old_graph();
        let mut g = Graph::default();
        g.load(Some(&flow), true);
        g.layout(1000., 800.);
        for id in ["router", "next", "far"] {
            let n = g.draft.node(id).unwrap();
            assert_eq!(g.visual_y(n), n.position.y);
        }
        for (above, below) in [("router", "below"), ("below", "overlap")] {
            let (a, b) = (g.draft.node(above).unwrap(), g.draft.node(below).unwrap());
            assert!((g.visual_y(b) - g.visual_y(a)) * SY >= node_height(a) + CLEARANCE - 0.01);
        }
        let below = g.draft.node("below").unwrap();
        let center = g.visual_y(below) * SY + node_height(below) / 2.;
        g.center("below");
        assert!((g.camera.y + center * g.camera.z - g.center_y()).abs() < 0.001);
        assert_eq!(flow, g.draft);
        assert!(!g.dirty && g.undo.is_empty());
        g.remove("router");
        assert_eq!(g.visual_y(g.draft.node("below").unwrap()), 310.);
        g.history(false);
        assert_eq!(g.draft, flow);
        assert!(g.visual_y(g.draft.node("below").unwrap()) > 310.);
    }

    #[test]
    fn moving_a_displaced_node_commits_only_its_visible_destination() {
        let flow = old_graph();
        let mut g = Graph::default();
        g.load(Some(&flow), true);
        g.layout(1000., 800.);
        g.camera.z = 1.;
        let n = g.draft.node("below").unwrap();
        let y0 = g.visual_y(n);
        g.drag = Some(Drag::Node {
            start: point(px(0.), px(0.)),
            original: n.position,
            id: "below".into(),
        });
        g.follow(point(px(0.), px(500.)));
        g.release(false);
        let n = g.draft.node("below").unwrap();
        assert!(((g.visual_y(n) - y0) * SY - 500.).abs() < 0.5);
        assert_eq!(g.visual_y(n), n.position.y);
        g.history(false);
        assert_eq!(g.draft, flow);
        assert_eq!(g.visual_y(g.draft.node("below").unwrap()), y0);
    }
}
