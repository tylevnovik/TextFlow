//! A deterministic layout for an explicitly requested edit. Node and port
//! ordering are runtime inputs. Never reorder either array to draw the graph.
use super::{Axis, Graph, Position, SX, SY, WIDTH, Workflow, node_height};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet, VecDeque};

const X_STEP: f32 = (WIDTH + 53.) / SX;
const ROW_GAP: f32 = 36.;

pub(super) fn place(flow: &Workflow) -> Result<Vec<Position>> {
    let n = flow.nodes.len();
    let ids: HashMap<_, _> = flow
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.node_id.as_str(), i))
        .collect();
    ensure!(ids.len() == n, "存在重复节点编号，无法自动整理");
    let mut links = HashSet::new();
    let mut before = vec![Vec::new(); n];
    let mut after = vec![Vec::new(); n];
    for edge in &flow.edges {
        let &a = ids
            .get(edge.from_node.as_str())
            .context("连接起点缺失，无法整理")?;
        let &b = ids
            .get(edge.to_node.as_str())
            .context("连接终点缺失，无法整理")?;
        // Multiple ports between the same nodes should carry one vote.
        if links.insert((a, b)) {
            before[b].push(a);
            after[a].push(b);
        }
    }
    let mut rank = vec![0usize; n];
    let mut pending = before.iter().map(Vec::len).collect::<Vec<_>>();
    let mut queue = (0..n).filter(|&i| pending[i] == 0).collect::<VecDeque<_>>();
    let mut seen = 0;
    while let Some(i) = queue.pop_front() {
        seen += 1;
        for &next in &after[i] {
            rank[next] = rank[next].max(rank[i] + 1);
            pending[next] -= 1;
            if pending[next] == 0 {
                queue.push_back(next)
            }
        }
    }
    ensure!(seen == n, "存在循环连接，请先检查工作流。原布局已保留。");
    let last = rank.iter().copied().max().unwrap_or_default();
    let mut layers = vec![vec![]; last + 1];
    let mut solo = vec![];
    for (i, node) in flow.nodes.iter().enumerate() {
        if before[i].is_empty() && after[i].is_empty() {
            solo.push(i);
            continue;
        }
        if after[i].is_empty() && node.node_type.starts_with("save_") {
            rank[i] = last;
        }
        layers[rank[i]].push(i);
    }
    let mut vertical = vec![0.; n];
    for layer in &layers {
        center(layer, &mut vertical);
    }
    // Barycenter sweeps prioritize short connections. Long export edges
    // must not pull sibling branches across one another.
    for _ in 0..4 {
        for layer in layers.iter_mut().rev() {
            sweep(layer, &after, &rank, &mut vertical);
        }
        for layer in &mut layers {
            sweep(layer, &before, &rank, &mut vertical);
        }
    }
    let span = |layer: &[usize]| {
        layer
            .iter()
            .map(|&id| node_height(&flow.nodes[id]) + ROW_GAP)
            .sum::<f32>()
    };
    let height = layers.iter().map(|l| span(l)).fold(0., f32::max);
    let mut result = vec![Position::default(); n];
    for layer in &layers {
        let mut y = (height - span(layer)) * 0.5;
        for &id in layer {
            result[id] = Position {
                x: 120. + rank[id] as f32 * X_STEP,
                y: 100. + y / SY,
            };
            y += node_height(&flow.nodes[id]) + ROW_GAP;
        }
    }
    let columns = layers.len().max(solo.len().isqrt().max(1));
    let mut y = height;
    for row in solo.chunks(columns) {
        let mut step = 0f32;
        for (i, &id) in row.iter().enumerate() {
            result[id] = Position {
                x: 120. + i as f32 * X_STEP,
                y: 100. + y / SY,
            };
            step = step.max(node_height(&flow.nodes[id]));
        }
        y += step + ROW_GAP;
    }
    Ok(result)
}
fn center(layer: &[usize], row: &mut [f32]) {
    for (order, &i) in layer.iter().enumerate() {
        row[i] = order as f32 - (layer.len() - 1) as f32 * 0.5;
    }
}
fn sweep(layer: &mut [usize], neighbors: &[Vec<usize>], rank: &[usize], row: &mut [f32]) {
    if layer.len() < 2 {
        return;
    }
    let score = |i: usize| {
        let (mut total, mut weights) = (0., 0.);
        for &j in &neighbors[i] {
            let distance = rank[i].abs_diff(rank[j]).max(1) as f32;
            let weight = 1. / (distance * distance);
            total += row[j] * weight;
            weights += weight;
        }
        if weights > 0. {
            total / weights
        } else {
            row[i]
        }
    };
    let mut order: Vec<_> = layer.iter().map(|&i| (i, score(i))).collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (dst, (i, _)) in layer.iter_mut().zip(order) {
        *dst = i;
    }
    center(layer, row);
}

impl Graph {
    pub(super) fn arrange(&mut self) -> Result<bool> {
        let layout = place(&self.draft)?;
        self.traced_from = None;
        let changed = self
            .draft
            .nodes
            .iter()
            .zip(&layout)
            .any(|(node, pos)| node.position != *pos);
        if changed {
            self.start_edit();
            for (node, pos) in self.draft.nodes.iter_mut().zip(layout) {
                node.position = pos;
            }
            self.axis = Axis::default(); // generated columns are already evenly spaced
            self.space_rows();
        }
        self.camera = self.fit_workflow();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::{Graph, SX, SY, WIDTH, Workflow, node_height, place};
    use textflow_core::workflow::{Edge, Node};
    fn flow() -> Workflow {
        Workflow {
            nodes: (0..10)
                .map(|i| Node {
                    node_id: i.to_string(),
                    node_type: if i < 2 { "save_csv" } else { "analysis" }.into(),
                    ..Default::default()
                })
                .collect(),
            edges: [
                (3, 2),
                (3, 4),
                (4, 1),
                (4, 1),
                (2, 1),
                (2, 6),
                (6, 0),
                (7, 0),
            ]
            .into_iter()
            .map(|(a, b)| Edge {
                from_node: a.to_string(),
                to_node: b.to_string(),
                ..Default::default()
            })
            .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn layout_is_repeatable_forward_only_and_preserves_saved_order() {
        let mut flow = flow();
        for (i, node) in flow.nodes.iter_mut().enumerate() {
            node.outputs.resize_with(i % 6, Default::default);
        }
        let p = place(&flow).unwrap();
        for edge in &flow.edges {
            let a = edge.from_node.parse::<usize>().unwrap();
            let b = edge.to_node.parse::<usize>().unwrap();
            assert!(p[b].x > p[a].x);
        }
        for (i, a) in p.iter().enumerate() {
            for (j, b) in p.iter().enumerate().skip(i + 1) {
                assert!(
                    (b.x - a.x).abs() * SX > WIDTH
                        || (b.y - a.y) * SY > node_height(&flow.nodes[i])
                        || (a.y - b.y) * SY > node_height(&flow.nodes[j])
                );
            }
        }
        assert_eq!(p[0].x, p[1].x);
        let mut graph = Graph::default();
        graph.load(Some(&flow), true);
        graph.layout(900., 700.);
        assert!(graph.arrange().unwrap());
        assert!(!graph.arrange().unwrap());
        assert_eq!(graph.draft.edges, flow.edges);
        assert!(
            graph
                .draft
                .nodes
                .iter()
                .zip(&flow.nodes)
                .all(|(a, b)| a.node_id == b.node_id)
        );
        let edited = graph.draft.clone();
        graph.history(false);
        assert!(!graph.dirty);
        assert_eq!(graph.draft, flow);
        graph.history(true);
        assert_eq!(graph.draft, edited);
    }
    #[test]
    fn unresolved_edges_and_cycles_cannot_partially_rearrange_a_draft() {
        for id in ["missing", "3"] {
            let mut flow = flow();
            flow.edges.push(Edge {
                from_node: "1".into(),
                to_node: id.into(),
                ..Default::default()
            });
            let mut graph = Graph::default();
            graph.load(Some(&flow), true);
            assert!(graph.arrange().is_err());
            assert!(!graph.dirty && graph.undo.is_empty());
            assert_eq!(graph.draft, flow);
        }
    }
}
