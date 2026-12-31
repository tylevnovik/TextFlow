use super::*;
use std::{cell::Cell, rc::Rc};
use workflow::{Lineage, Node, Position};

mod arrange;
mod canvas_view;
pub(crate) mod catalog;
pub(crate) mod coach;
mod commands;
mod components;
pub(crate) mod edit;
mod inspection;
mod labels;
mod navigator;
mod orb;
mod ports;
mod quick_draft;
mod semantic;
mod spacing;

/// Project bindings are inspectable metadata. An older workflow may carry
/// a different value, in which case keep the original editor available.
pub(crate) struct Binding {
    pub id: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
}
pub(crate) fn project_binding(kind: &str, key: &str) -> Option<Binding> {
    Some(match (kind, key) {
        ("corpus_input", "resource_mode") => Binding {
            id: "project_corpus",
            title: "当前项目的语料库",
            hint: "在「参数设置」中调整「处理范围」，可以只分析选中的文档。",
        },
        ("dictionary_input", "resource_mode") => Binding {
            id: "project_dictionary",
            title: "当前项目的词表",
            hint: "在「词表中心」编辑词条。在「参数设置」中开关各类规则。",
        },
        ("dictionary_input", "resource_id") => Binding {
            id: "project:dictionary_set",
            title: "project:dictionary_set",
            hint: "这个标识指向当前项目的全部词表。用「选择词表分表」节点指定分表。",
        },
        _ => return None,
    })
}

impl Studio {
    pub(crate) fn workflow_history(&mut self, forward: bool) {
        // A receipt about a just-inserted branch becomes misleading as
        // soon as the user undoes it. Keep outstanding errors visible.
        let stack = if forward {
            &self.graph.redo
        } else {
            &self.graph.undo
        };
        if !stack.is_empty() && self.notice.dismissible() && self.notice.failure().is_none() {
            self.notice = Default::default();
        }
        self.graph.history(forward);
    }
    /// Use the catalog's options and live help in both the graph and Quick
    /// Statistics. This keeps display labels independent of wire values.
    pub(super) fn method_picker(&self, kind: &str, key: &str) -> Option<Item> {
        let def = self.ws.definition(kind)?;
        let param = def.parameter(key)?;
        Some(commands::schema_field(param, &param.default_value, def))
    }
}

// One coordinate system for the camera, the minimap, hit testing and wires.
// Additional sockets increase height only, preserving saved top-left positions.
const WIDTH: f32 = 186.;
const HEIGHT: f32 = 82.;
const ROW: f32 = 23.;
fn card_height(inputs: usize, outputs: usize) -> f32 {
    HEIGHT + ROW * inputs.max(outputs).saturating_sub(1) as f32
}
fn node_height(n: &Node) -> f32 {
    card_height(n.inputs.len(), n.outputs.len())
}
const SX: f32 = 0.51;
const SY: f32 = 0.38;
const MAP_W: f32 = 164.;
const MAP_H: f32 = 98.;

#[derive(Default, Clone, Copy, Debug)]
struct Camera {
    x: f32,
    y: f32,
    z: f32,
}
impl Camera {
    fn project(self, pos: Position) -> (f32, f32) {
        (self.x + pos.x * SX * self.z, self.y + pos.y * SY * self.z)
    }
    fn inverse(self, x: f32, y: f32) -> Position {
        Position {
            x: (x - self.x) / self.z / SX,
            y: (y - self.y) / self.z / SY,
        }
    }
    fn zoom(&mut self, dx: f32, x: f32, y: f32) {
        let new = (self.z * dx).clamp(0.09, 1.85);
        self.x = x + (self.x - x) * new / self.z;
        self.y = y + (self.y - y) * new / self.z;
        self.z = new;
    }
}
/// Compress long horizontal gaps left by optional stages on the original canvas.
/// Store only the breakpoints in the view. The inverse map keeps drags in project units.
#[derive(Default)]
struct Axis(Vec<(f32, f32, f32)>);
impl Axis {
    fn from_columns(mut xs: Vec<f32>) -> Self {
        xs.sort_by(f32::total_cmp);
        let mut removed = 0.;
        let mut cuts = vec![];
        for pair in xs.windows(2) {
            let span = pair[1] - pair[0];
            if span > 500. {
                cuts.push((pair[0], span, removed));
                removed += span - 500.;
            }
        }
        Self(cuts)
    }
    fn map(&self, x: f32) -> f32 {
        for &(start, span, removed) in self.0.iter().rev() {
            if x >= start {
                let delta = x - start;
                return start - removed + delta.min(span) * 500. / span + (delta - span).max(0.);
            }
        }
        x
    }
    fn unmap(&self, x: f32) -> f32 {
        for &(start, span, removed) in self.0.iter().rev() {
            let delta = x - (start - removed);
            if delta >= 0. {
                return start + delta.min(500.) * span / 500. + (delta - 500.).max(0.);
            }
        }
        x
    }
}
enum Drag {
    Navigator {
        start: Point<Pixels>,
        old: Camera,
        anchor: Camera,
        scale: f32,
    },
    Panel {
        start: Point<Pixels>,
        old: (f32, f32),
    },
    Canvas {
        start: Point<Pixels>,
        old: Camera,
    },
    Node {
        start: Point<Pixels>,
        original: Position,
        id: String,
    },
}

#[cfg(feature = "capture")]
type ProbeCard = (String, Point<Pixels>);

#[derive(Default)]
struct ObjectTree(UniformListScrollHandle);

impl ObjectTree {
    fn set_offset(&self, offset: Point<Pixels>) {
        let mut state = self.0.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        state.base_handle.set_offset(offset);
    }

    fn scroll_to_item(&self, index: usize) {
        self.0.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    fn scroll_to_bottom(&self) {
        self.0.scroll_to_bottom();
    }
}

#[derive(Default)]
pub struct Graph {
    pub draft: Workflow,
    groups: components::Groups,
    saved: Workflow,
    tree_compact: bool,
    pub dirty: bool,
    pub saving: bool,
    pub selected: String,
    camera: Camera,
    axis: Axis,
    row_shifts: std::collections::HashMap<String, f32>,
    width: f32,
    height: f32,
    drag: Option<Drag>,
    wire: Option<ports::Wire>,
    pub(crate) undo: Vec<Workflow>,
    pub(crate) redo: Vec<Workflow>,
    /// Dirty drafts that preceded a quick conversion. Only the ancestry of
    /// the currently selected (possibly undone) draft is saved as copies.
    prior_drafts: std::collections::HashMap<String, Workflow>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    mini_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) map_hidden: bool,
    map_offset: (f32, f32),
    pub(crate) tree_hidden: bool,
    tree: ObjectTree,
    pending_camera: bool,
    traced_from: Option<(Camera, String)>,
    pub incremental: bool,
    latest_nodes: std::collections::HashMap<String, usize>,
    pub(crate) checking: Option<inspection::Pending>,
    pub(crate) inspections: inspection::Lane,
}
pub(crate) fn category_title(kind: &str) -> &'static str {
    match kind {
        "input" => "输入",
        "process" => "处理",
        "analysis" => "分析",
        "output" => "输出",
        _ => "辅助",
    }
}
fn category(p: Palette, kind: &str) -> (Icon, u32, &'static str) {
    let (icon, color) = match kind {
        "input" => (Icon::Database, teal(p)),
        "process" => (Icon::SlidersHorizontal, brand(p)),
        "analysis" => (Icon::ChartNoAxesCombined, p.card[3]),
        "output" => (Icon::FileDown, p.amber),
        _ => (Icon::Box, muted(p)),
    };
    (icon, color, category_title(kind))
}
impl Graph {
    #[cfg(feature = "capture")]
    pub(crate) fn probe_points(&self) -> (Point<Pixels>, ProbeCard, ProbeCard) {
        let origin = self.bounds.get().origin;
        let mut cards = self
            .draft
            .nodes
            .iter()
            .filter(|n| self.groups.visible(&n.node_id))
            .map(|n| {
                let (x, y) = self.camera.project(Position {
                    x: self.axis.map(n.position.x),
                    y: self.visual_y(n),
                });
                (
                    n.node_id.clone(),
                    origin + point(px(x + 55. * self.camera.z), px(y + 16. * self.camera.z)),
                )
            });
        (
            origin + point(px(10.), px(90.)),
            cards.next().unwrap(),
            cards.next().unwrap(),
        )
    }

    pub(crate) fn index_latest(&mut self, ws: &Workspace) {
        self.latest_nodes.clear();
        if let Some(run) = ws.current_project.as_ref().and_then(Project::latest) {
            self.latest_nodes.extend(
                rows(&run["node_runs"])
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (field(n, "node_id").to_owned(), i)),
            );
        }
    }
    pub fn load(&mut self, workflow: Option<&Workflow>, reset: bool) {
        self.checking = None;
        let reset = reset
            || workflow.map(|g| g.workflow_id.as_str()).unwrap_or_default()
                != self.draft.workflow_id;
        if reset {
            self.incremental = workflow.is_some_and(Workflow::native_profile);
            self.groups = components::Groups::default();
        }
        self.draft = workflow.cloned().unwrap_or_default();
        self.saved = self.draft.clone();
        self.dirty = false;
        self.saving = false;
        self.drag = None;
        self.wire = None;
        self.undo.clear();
        self.redo.clear();
        self.prior_drafts.clear();
        self.groups.clear();
        self.refresh_projection();
        if reset || self.draft.node(&self.selected).is_none() {
            self.selected = self
                .draft
                .nodes
                .first()
                .map(|n| n.node_id.clone())
                .unwrap_or_default();
            self.pending_camera = true;
            self.traced_from = None;
            self.tree.set_offset(point(px(0.), px(0.)));
        }
    }
    /// A replay can stage a whole draft, but its base must still be the
    /// persisted workflow that the normal editor would have loaded.
    #[cfg(feature = "capture")]
    pub(crate) fn load_draft(&mut self, draft: &Workflow, base: &Workflow) {
        self.load(Some(draft), true);
        self.saved = base.clone();
        self.dirty = true;
    }
    pub(crate) fn tree_width(&self) -> f32 {
        if self.tree_hidden {
            39.
        } else if self.tree_compact {
            173.
        } else {
            201.
        }
    }
    pub fn layout(&mut self, width: f32, height: f32) {
        let (old_height, old_width) = (self.height, self.width);
        let center = self.center_y();
        self.tree_compact = width < 775.;
        self.width = width - self.tree_width() - 1.;
        self.height = height.max(180.);
        if self.pending_camera && self.width > 180. {
            let z = ((self.width - 54.) / (WIDTH + 500. * SX)).clamp(0.72, 1.);
            let anchor = self
                .draft
                .nodes
                .first()
                .map(|n| n.position)
                .unwrap_or_default();
            // Frame the two input nodes together where space permits.
            let top = self
                .draft
                .nodes
                .first()
                .map_or(0., |n| self.visual_y(n) * SY);
            let bottom = top + self.draft.nodes.first().map_or(HEIGHT, node_height);
            let (lo, hi) = self
                .draft
                .nodes
                .iter()
                .filter(|n| {
                    self.groups.visible(&n.node_id) && (n.position.x - anchor.x).abs() < 20.
                })
                .fold((top, bottom), |(lo, hi), n| {
                    (
                        lo.min(self.visual_y(n) * SY),
                        hi.max(self.visual_y(n) * SY + node_height(n)),
                    )
                });
            let available = self.height - self.bottom_inset() - 66.;
            let span = hi - lo;
            let (center, z) = if span * 0.72 <= available {
                ((hi + lo) * 0.5, z.min(available / span))
            } else {
                ((top + bottom) * 0.5, z)
            };
            self.camera = Camera {
                x: 26. - self.axis.map(anchor.x) * SX * z,
                y: self.center_y() - center * z,
                z,
            };
            self.pending_camera = false;
        } else if old_height > 0. && (old_height != self.height || old_width != self.width) {
            // Keep the vertical focal point when switching from full-size
            // to a small desktop window. Retain the horizontal reading edge.
            if self.traced_from.is_some() {
                self.camera = self.fit_workflow();
                self.reveal_selected();
                return;
            }
            self.camera.y += self.center_y() - center;
            if let Some(n) = self.draft.node(&self.selected) {
                let z = self.camera.z;
                let x = self.camera.x + self.axis.map(n.position.x) * SX * z;
                let y = self.camera.y + self.visual_y(n) * SY * z;
                let prev = y - self.center_y() + center;
                let bottom = self.height - self.bottom_inset() - node_height(n) * z - 6.;
                if prev >= 0. && prev + node_height(n) * z <= old_height && bottom >= 52. {
                    self.camera.y += y.clamp(52., bottom) - y;
                }
                if x >= 0. && x + WIDTH * z <= old_width && x + WIDTH * z > self.width - 12. {
                    self.camera.x -= x + WIDTH * z - self.width + 12.;
                }
            }
        }
    }
    fn bottom_inset(&self) -> f32 {
        if self.map_hidden { 48. } else { MAP_H + 24. }
    }
    fn center_y(&self) -> f32 {
        (self.height + 46. - self.bottom_inset()) * 0.5
    }
    fn fit_workflow(&self) -> Camera {
        let top = 46.;
        let mut camera = self.fit(
            self.width,
            (self.height - top - self.bottom_inset()).max(60.),
            16.,
        );
        camera.y += top;
        camera
    }
    fn fit(&self, width: f32, height: f32, pad: f32) -> Camera {
        self.fit_region(width, height, pad, 1.25, |_| true)
    }
    fn fit_region(
        &self,
        width: f32,
        height: f32,
        pad: f32,
        cap: f32,
        include: impl Fn(&str) -> bool,
    ) -> Camera {
        let (mut x1, mut y1, mut x2, mut y2) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for n in self
            .draft
            .nodes
            .iter()
            .filter(|n| self.groups.visible(&n.node_id) && include(&n.node_id))
        {
            x1 = x1.min(self.axis.map(n.position.x) * SX);
            y1 = y1.min(self.visual_y(n) * SY);
            x2 = x2.max(self.axis.map(n.position.x) * SX + WIDTH);
            let card = if self.groups.folded(&n.node_id).is_some() {
                HEIGHT
            } else {
                node_height(n)
            };
            y2 = y2.max(self.visual_y(n) * SY + card);
        }
        if x1 > x2 {
            return Camera {
                x: pad,
                y: pad,
                z: 1.,
            };
        }
        let z = ((width - 2. * pad) / (x2 - x1))
            .min((height - 2. * pad) / (y2 - y1))
            .clamp(0.00001, cap);
        Camera {
            x: (width - (x1 + x2) * z) / 2.,
            y: (height - (y1 + y2) * z) / 2.,
            z,
        }
    }
    pub(crate) fn reveal_selected(&self) {
        self.reveal_node(&self.selected);
    }
    pub(crate) fn reveal_node(&self, id: &str) {
        if let Some(i) = self.draft.nodes.iter().position(|n| n.node_id == id) {
            self.tree.scroll_to_item(i);
        }
    }
    fn step(&mut self, next: bool) {
        let Some(index) = self
            .draft
            .nodes
            .iter()
            .position(|n| n.node_id == self.selected)
        else {
            return;
        };
        let target = if next {
            index + 1
        } else {
            index.saturating_sub(1)
        };
        if let Some(node) = self.draft.nodes.get(target) {
            self.center(&node.node_id.clone());
        }
    }
    fn toggle_trace(&mut self) {
        self.wire = None;
        self.reveal_selected();
        if self.drag.is_some() {
            return;
        }
        if let Some((camera, original)) = self.traced_from.take() {
            self.camera = camera;
            if self.selected != original {
                self.center(&self.selected.clone());
            }
        } else if self.draft.node(&self.selected).is_some() {
            self.traced_from = Some((self.camera, self.selected.clone()));
            self.camera = self.fit_workflow();
        }
    }
    pub(super) fn center(&mut self, id: &str) {
        self.groups.clear();
        self.expand_member(id);
        if let Some(n) = self.draft.node(id) {
            self.selected = id.to_string();
            self.reveal_selected();
            if self.traced_from.is_some() {
                self.camera = self.fit_workflow();
                return;
            }
            let z = self.camera.z.max(0.84);
            self.camera = Camera {
                x: self.width / 2. - z * (self.axis.map(n.position.x) * SX + WIDTH / 2.),
                y: self.center_y() - z * (self.visual_y(n) * SY + node_height(n) / 2.),
                z,
            };
        }
    }
    fn zoom(&mut self, factor: f32) {
        self.camera.zoom(factor, self.width / 2., self.center_y());
    }
    pub(crate) fn reset_zoom(&mut self) {
        self.zoom(1. / self.camera.z);
    }
    pub(crate) fn can_cancel_gesture(&self) -> bool {
        self.drag.is_some() || self.wire.is_some() || self.traced_from.is_some()
    }
    /// Temporary pointer state must not enter a snapshot or survive a page
    /// transition where mouse-up will go to another view.
    pub(crate) fn cancel_gesture(&mut self) {
        self.cancel_drag();
        self.wire = None;
    }
    pub(crate) fn cancel_drag(&mut self) {
        self.release(true);
    }
    pub(crate) fn start_edit(&mut self) {
        self.checking = None;
        self.cancel_gesture();
        if self.undo.len() >= 32 {
            self.undo.remove(0);
        }
        self.undo.push(self.draft.clone());
        self.redo.clear();
        self.dirty = true;
        self.draft.meta.insert("source".into(), json!("manual"));
    }
    pub(super) fn select_documents(
        &mut self,
        ws: &Workspace,
        ids: Option<Vec<String>>,
        ordered: bool,
    ) -> anyhow::Result<()> {
        let mut candidate = self.draft.clone();
        if !candidate
            .nodes
            .iter()
            .any(|n| n.node_type == "corpus_input")
        {
            let def = ws
                .definition("corpus_input")
                .ok_or_else(|| anyhow::anyhow!("语料输入节点不可用，请检查节点目录"))?;
            let pos = self.insertion_position();
            candidate.add_for_corpus(def, pos, &ws.corpus);
        }
        let (id, mut config) = candidate.corpus_scope_edit(ids)?;
        if ordered && config["mode"] == "selected_documents" {
            config["preserve_selection_order"] = true.into();
        } else if let Some(map) = config.as_object_mut() {
            map.remove("preserve_selection_order");
        }
        candidate.node_mut(&id).expect("selected input").config = config;
        if self.draft != candidate {
            self.start_edit();
            self.draft.nodes = candidate.nodes;
            self.refresh_projection();
        }
        self.tree_hidden = false;
        self.center(&id);
        Ok(())
    }
    pub fn history(&mut self, forward: bool) {
        self.checking = None;
        self.cancel_gesture();
        let fit = self.fit_workflow();
        let refit = (self.camera.z - fit.z).abs() < 0.0001
            && (self.camera.x - fit.x).abs() < 0.5
            && (self.camera.y - fit.y).abs() < 0.5;
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(last) = from.pop() {
            to.push(std::mem::replace(&mut self.draft, last));
            self.dirty = self.draft != self.saved;
            self.groups.clear();
            self.refresh_projection();
            if refit {
                self.camera = self.fit_workflow();
            }
            if self.draft.node(&self.selected).is_none() {
                self.selected = self
                    .draft
                    .nodes
                    .first()
                    .map(|n| n.node_id.clone())
                    .unwrap_or_default();
            }
        }
    }
    pub fn remove(&mut self, id: &str) {
        self.start_edit();
        self.draft.remove(id);
        self.refresh_projection();
        self.selected = self
            .draft
            .nodes
            .first()
            .map(|n| n.node_id.clone())
            .unwrap_or_default();
    }
    fn follow(&mut self, at: Point<Pixels>) {
        match &self.drag {
            Some(Drag::Navigator {
                start,
                anchor,
                scale,
                ..
            }) => {
                let d = at - *start;
                self.camera.x = anchor.x - f32::from(d.x) * scale;
                self.camera.y = anchor.y - f32::from(d.y) * scale;
            }
            Some(Drag::Panel { start, old }) => {
                let d = at - *start;
                self.map_offset = (old.0 - f32::from(d.x), old.1 - f32::from(d.y));
                self.map_offset = self.map_offset();
            }
            Some(Drag::Canvas { start, old }) => {
                let d = at - *start;
                self.camera.x = old.x + f32::from(d.x);
                self.camera.y = old.y + f32::from(d.y);
            }
            Some(Drag::Node {
                start,
                original,
                id,
            }) => {
                let d = at - *start;
                if let Some(node) = self.draft.node_mut(id) {
                    // Auto-arrange produces fractional coordinates. A simple
                    // click, even after a round trip, must leave them intact.
                    node.position = if f32::from(d.x).hypot(f32::from(d.y)) < 3. {
                        *original
                    } else {
                        Position {
                            x: self
                                .axis
                                .unmap(
                                    self.axis.map(original.x)
                                        + f32::from(d.x) / (SX * self.camera.z),
                                )
                                .round(),
                            y: (original.y + f32::from(d.y) / (SY * self.camera.z)).round(),
                        }
                    };
                    let dx = node.position.x - original.x;
                    let dy = node.position.y - original.y;
                    for (other, start) in &self.groups.moving {
                        if let Some(peer) = self.draft.node_mut(other) {
                            peer.position = Position {
                                x: start.x + dx,
                                y: start.y + dy,
                            };
                        }
                    }
                }
            }
            None => {}
        }
    }
    fn release(&mut self, cancel: bool) {
        match self.drag.take() {
            Some(Drag::Canvas { old, .. } | Drag::Navigator { old, .. }) if cancel => {
                self.camera = old
            }
            Some(Drag::Panel { old, .. }) if cancel => self.map_offset = old,
            // A click cancels, but users can pan to a remote port mid-connection.
            Some(Drag::Canvas { old, .. })
                if (old.x - self.camera.x).hypot(old.y - self.camera.y) < 3. =>
            {
                self.wire = None;
            }
            Some(Drag::Node { original, id, .. }) => {
                let moving = std::mem::take(&mut self.groups.moving);
                for (other, start) in &moving {
                    if let Some(peer) = self.draft.node_mut(other) {
                        peer.position = *start;
                    }
                }
                if let Some(n) = self.draft.node_mut(&id) {
                    let pos = std::mem::replace(&mut n.position, original);
                    if !cancel && pos != original {
                        self.start_edit();
                        // Commit where the card was actually dropped. A click or
                        // a cancelled gesture never bakes a display offset into storage.
                        let shift = self.row_shifts.get(&id).copied().unwrap_or_default();
                        self.draft.node_mut(&id).unwrap().position = Position {
                            x: pos.x,
                            y: pos.y + shift,
                        };
                        for (other, start) in moving {
                            if let Some(peer) = self.draft.node_mut(&other) {
                                peer.position = Position {
                                    x: start.x + pos.x - original.x,
                                    y: start.y + pos.y + shift - original.y,
                                };
                            }
                        }
                        self.space_rows();
                    }
                }
            }
            _ => {}
        }
    }
    fn install_connection(&mut self, candidate: Workflow, consumer: &str) {
        self.start_edit();
        let inserted = self.draft.nodes.len() != candidate.nodes.len();
        self.draft.nodes = candidate.nodes;
        self.draft.edges = candidate.edges;
        if inserted {
            self.refresh_projection();
        }
        // Leave both sockets under the pointer on consecutive direct connections.
        self.selected = consumer.to_owned();
        self.reveal_selected();
        if !self.draft.node(consumer).is_some_and(|n| {
            let x = self.camera.x + self.axis.map(n.position.x) * SX * self.camera.z;
            let y = self.camera.y + self.visual_y(n) * SY * self.camera.z;
            x > 0. && x < self.width && y > 0. && y < self.height
        }) {
            self.center(consumer);
        }
    }
    fn insertion_position(&self) -> Position {
        if self.camera.z > 0. {
            self.new_location(HEIGHT)
        } else {
            let y = self
                .draft
                .nodes
                .iter()
                .map(|n| self.visual_y(n) + (node_height(n) + 24.) / SY)
                .fold(0., f32::max);
            Position { x: 0., y }
        }
    }
    fn new_location(&self, height: f32) -> Position {
        let mut position = self.camera.inverse(
            self.width / 2. - WIDTH * self.camera.z / 2.,
            self.height * 0.4,
        );
        position.x = self.axis.unmap(position.x);
        for _ in 0..=self.draft.nodes.len() {
            let next = self
                .draft
                .nodes
                .iter()
                .filter(|n| {
                    let dy = (position.y - self.visual_y(n)) * SY;
                    (self.axis.map(n.position.x) - self.axis.map(position.x)).abs() * SX
                        < WIDTH + 22.
                        && dy < node_height(n) + 18.
                        && dy > -height - 18.
                })
                .map(|n| self.visual_y(n) + (node_height(n) + 24.) / SY)
                .max_by(f32::total_cmp);
            let Some(y) = next else { break };
            position.y = y;
        }
        position
    }
}

impl Studio {
    pub fn save_graph(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.graph.dirty || self.busy.is_some() {
            return;
        }
        self.graph.cancel_gesture();
        if let Some(project) = self.project() {
            let data = self.graph.save_patch(&project.id, None);
            self.graph.saving = true;
            self.send(Op::SaveProject, data, w, cx);
        }
    }

    fn arrange_nodes(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.graph.drag.is_some() {
            return;
        }
        match self.graph.arrange() {
            Ok(true) => self.notice.done("已整理节点，Ctrl+Z 可撤销"),
            Ok(false) => self.notice.done("节点已对齐"),
            Err(error) => self.notice.attention(format!("{error:#}")),
        }
        cx.notify();
    }
    pub fn graph_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(w) {
            return;
        }
        let g = &mut self.graph;
        match key {
            "escape" if g.drag.is_none() && g.wire.is_some() => {
                g.wire = None;
                self.notice.clear();
            }
            "escape" if g.drag.is_none() && g.traced_from.is_some() => g.toggle_trace(),
            "escape" if g.drag.is_none() && g.marked().len() > 1 => g.groups.clear(),
            "space" if g.groups.group(&g.selected).is_some() => g.toggle_group(),
            "f" => g.toggle_trace(),
            "l" => self.arrange_nodes(cx),
            "pagedown" => g.step(true),
            "pageup" => g.step(false),
            "escape" => g.release(true),
            "enter" => self.edit_node(w, cx),
            "delete" if self.busy.is_none() => self.remove_node(w, cx),
            "home" | "0" => g.camera = g.fit_workflow(),
            "=" | "+" => g.zoom(1.24),
            "-" => g.zoom(0.806),
            "left" => g.camera.x += 70.,
            "right" => g.camera.x -= 70.,
            "up" => g.camera.y += 70.,
            "down" => g.camera.y -= 70.,
            _ => return,
        }
        cx.notify()
    }
    fn node_status(&self, node: &Node) -> &str {
        let id = node.node_id.as_str();
        if matches!(self.busy, Some(Op::RunWorkflow | Op::RunExperimentMatrix)) {
            return self
                .node_progress
                .get(id)
                .map_or("pending", |v| field(v, "status"));
        }
        self.project()
            .and_then(Project::latest)
            .filter(|r| r["workflow_id"] == self.graph.draft.workflow_id)
            .and_then(|r| rows(&r["node_runs"]).get(*self.graph.latest_nodes.get(id)?))
            .filter(|item| item["node_type"] == node.node_type && item["node_id"] == id)
            .map_or("", |n| field(n, "status"))
    }
    fn class(&self, n: &Node, p: Palette) -> (Icon, u32, &'static str) {
        category(
            p,
            self.ws.definition(&n.node_type).map_or("", |d| &d.category),
        )
    }

    pub(crate) fn toggle_node_list(&mut self, cx: &mut Context<Self>) {
        self.graph.tree_hidden = !self.graph.tree_hidden;
        if !self.graph.tree_hidden {
            self.graph.reveal_selected();
        }
        cx.notify();
    }

    pub(crate) fn select_graph_node(
        &mut self,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.page == Page::Workflow && !self.graph.tree_hidden,
            "请先展开工作流左侧的节点列表"
        );
        anyhow::ensure!(
            self.graph.draft.node(id).is_some(),
            "节点已变化，请重新选择"
        );
        self.graph.center(id);
        w.focus(&self.focus, cx);
        cx.notify();
        Ok(())
    }

    // Measure the control itself, without wrapping a flex button or adding
    // extra children to the scroll list. Only visible pixels are clickable.
    fn graph_control(&self, control: Stateful<Div>, p: Palette) -> Stateful<Div> {
        let control = control.relative().guided(self, p);
        #[cfg(feature = "capture")]
        let control = Self::capture_graph_bounds(control);
        control
    }

    #[cfg(feature = "capture")]
    fn capture_graph_bounds(control: Stateful<Div>) -> Stateful<Div> {
        if let Some(ElementId::Name(id)) = Element::id(&control) {
            return control.child(
                canvas(
                    move |b, w, cx| {
                        let visible = b.intersect(&w.content_mask().bounds);
                        if visible.size.width > px(0.) && visible.size.height > px(0.) {
                            gpui_liquid_glass::capture::record(id.as_str(), &[visible], cx);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        control
    }

    fn objects(&self, p: Palette, trace: Option<&Lineage<'_>>, cx: &Context<Self>) -> Div {
        let g = &self.graph;
        let collapse = mini(
            "workflow-objects",
            if g.tree_hidden {
                Icon::PanelLeftOpen
            } else {
                Icon::PanelLeftClose
            },
            "切换节点列表",
            p,
        )
        .map(|d| self.graph_control(d, p))
        .on_click(cx.listener(|s, _, _, cx| s.toggle_node_list(cx)));
        // Register the broad region before its controls and the individual
        // node rows. The scroll handle continues to see only real nodes.
        let toolbox = self.orb_region(col().relative(), "workflow-tools");
        if g.tree_hidden {
            return toolbox
                .w(px(39.))
                .items_center()
                .pt(px(8.))
                .gap(px(8.))
                .child(collapse)
                .child(
                    mini("semantic-quick", Icon::Network, "添加语义分析", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.semantic_picker(w, cx))),
                );
        }
        // Recover space between tool rows, keeping every button full-sized.
        let short = g.height < 390.;
        let side = px(9.);
        let mut body = toolbox
            .h_full()
            .w(px(g.tree_width()))
            .flex_shrink_0()
            .py(px(if short { 5. } else { 10. }))
            .px(side)
            .gap(px(if short { 3. } else { 8. }));
        // Resolve the rows after GPUI has applied any pending reveal, so
        // keyboard navigation, the coach and pointer clicks share live bounds.
        let dimmed = trace.map(|path| {
            g.draft
                .nodes
                .iter()
                .map(|n| !path.includes(&n.node_id))
                .collect::<Vec<_>>()
        });
        let inspecting = self.orb_inspecting();
        let list = uniform_list(
            "object-tree",
            g.draft.nodes.len(),
            cx.processor(move |s, range: Range<usize>, _, cx| {
                let g = &s.graph;
                let target_kind = s.coach_node_kind();
                range
                    .filter_map(|index| {
                        let n = g.draft.nodes.get(index)?;
                        let id = n.node_id.clone();
                        let on = g.groups.selected(&id, &g.selected);
                        let (glyph, color, _) = s.class(n, p);
                        let status = s.node_status(n);
                        let tip = format!("{}  ·  {}", n.label, n.node_type);
                        Some(
                            row().w_full().h(px(33.)).pr(Scrollbar::width()).child(
                                tap(format!("tree-{id}"))
                                    .map(|d| s.graph_control(d, p))
                                    .when(target_kind == Some(n.node_type.as_str()), |d| {
                                        s.orb_reading_target(d.relative())
                                    })
                                    .h(px(31.))
                                    .flex_shrink_0()
                                    .w_full()
                                    .rounded(px(8.))
                                    .px(px(6.))
                                    .gap(px(6.))
                                    .when(dimmed.as_ref().is_some_and(|rows| rows[index]), |d| {
                                        d.opacity(0.53)
                                    })
                                    .when(on, |d| d.bg(tint(brand(p), 26)))
                                    .when(!on, |d| d.hover(move |s| s.bg(rgb(wash(p)))))
                                    .when(g.camera.z < labels::INDEX_ZOOM, |d| {
                                        d.child(
                                            bold(format!("{:02}", index + 1), 11., color)
                                                .w(px(16.)),
                                        )
                                    })
                                    .when(g.camera.z >= labels::INDEX_ZOOM, |d| {
                                        d.child(icon(
                                            glyph,
                                            14.,
                                            if n.bypassed() { p.faint } else { color },
                                        ))
                                    })
                                    .child(
                                        text(
                                            n.label.clone(),
                                            12.5,
                                            if on { brand(p) } else { ink(p) },
                                        )
                                        .flex_1()
                                        .truncate(),
                                    )
                                    .when(n.bypassed(), |d| {
                                        d.child(icon(Icon::Pause, 12., p.faint))
                                    })
                                    .when(!n.bypassed(), |d| match status {
                                        "running" => d.child(dot(brand(p))),
                                        "completed" => d.child(icon(Icon::Check, 13., teal(p))),
                                        "failed" => d.child(dot(p.minus)),
                                        _ if g.camera.z >= labels::INDEX_ZOOM => d.child(
                                            text(format!("{:02}", index + 1), 10., p.faint)
                                                .flex_shrink_0(),
                                        ),
                                        _ => d,
                                    })
                                    .when(inspecting, |d| {
                                        s.orb_mark(
                                            d.relative(),
                                            crate::coach::Subject::Node(id.clone()),
                                        )
                                    })
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                        if e.modifiers().control || e.modifiers().platform {
                                            s.graph.expand_member(&id);
                                            s.graph.mark(&id);
                                            w.focus(&s.focus, cx);
                                            cx.notify();
                                        } else if s.select_graph_node(&id, w, cx).is_ok()
                                            && e.click_count() >= 2
                                        {
                                            s.edit_node(w, cx)
                                        }
                                    })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&g.tree.0)
        .size_full();
        let selected = g.draft.node(&g.selected);
        let tools = self
            .orb_region(row().relative(), "workflow-actions")
            .justify_between()
            .child(overview::tutorial::probe(
                "add-node",
                mini("add-node", Icon::Plus, "添加节点", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.add_node(w, cx))),
            ))
            .when(g.draft.can_branch(&g.selected), |bar| {
                bar.child(
                    row()
                        .flex_shrink_0()
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("branch-node", &_bounds, _cx)
                        })
                        .child(
                            mini(
                                "branch-node",
                                Icon::Copy,
                                if g.draft.is_text_step(&g.selected) {
                                    "复制当前处理路径  ·  Ctrl + D"
                                } else {
                                    "用新参数复制分析  ·  Ctrl + D"
                                },
                                p,
                            )
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.branch_node(w, cx))),
                        ),
                )
            })
            .child(overview::tutorial::probe(
                "connect",
                mini("connect", Icon::Link2, "从选中节点连线", p)
                    .guided(self, p)
                    .map(|r| self.orb_mark(r, crate::coach::Subject::Action))
                    .on_click(cx.listener(|s, _, w, cx| s.link_node(w, cx))),
            ))
            .child(
                mini("unlink", Icon::Unlink, "查看和断开连接", p)
                    .guided(self, p)
                    .map(|r| self.orb_mark(r, crate::coach::Subject::Action))
                    .on_click(cx.listener(|s, _, w, cx| s.unlink_node(w, cx))),
            )
            .child(
                mini("drop-node", Icon::Trash, "删除选中节点", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.remove_node(w, cx))),
            );
        body = body
            .child(
                row()
                    .pl(px(4.))
                    .gap(px(5.))
                    .justify_between()
                    .child(bold("流程节点", 14., ink(p)).truncate())
                    .child(
                        bold(
                            if !g.draft.native_profile() {
                                "旧版流程"
                            } else if g.incremental {
                                "增量运行"
                            } else {
                                "完整复算"
                            },
                            12.,
                            if g.draft.native_profile() {
                                teal(p)
                            } else {
                                p.amber
                            },
                        )
                        .flex_shrink_0(),
                    )
                    .child(collapse),
            )
            .child(
                row()
                    .justify_between()
                    .child(
                        mini("flow-settings", Icon::Settings2, "工作流与运行方式", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.workflow_settings(w, cx))),
                    )
                    .child(
                        mini("undo", Icon::Undo2, "撤销编辑", p)
                            .guided(self, p)
                            .opacity(if g.undo.is_empty() { 0.37 } else { 1. })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if s.busy.is_none() {
                                    s.workflow_history(false);
                                    cx.notify()
                                }
                            })),
                    )
                    .child(
                        mini("redo", Icon::Redo2, "重做", p)
                            .guided(self, p)
                            .opacity(if g.redo.is_empty() { 0.37 } else { 1. })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if s.busy.is_none() {
                                    s.workflow_history(true);
                                    cx.notify()
                                }
                            })),
                    )
                    .child(
                        mini(
                            "check-workflow",
                            Icon::ListChecks,
                            "检查原生工作流  Ctrl + K",
                            p,
                        )
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.check_graph(true, w, cx);
                        })),
                    )
                    .child(
                        mini("show-map", Icon::Map, "切换小地图", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.graph.map_hidden = !s.graph.map_hidden;
                                cx.notify()
                            })),
                    ),
            )
            .child(hairline(p))
            .child(
                row()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("semantic-tools", &_bounds, _cx)
                    })
                    .child(
                        button("semantic-quick", Icon::Network, "语义分析", false, cx)
                            .guided(self, p)
                            .min_w_0()
                            .flex_1()
                            .justify_center()
                            .on_click(cx.listener(|s, _, w, cx| s.semantic_picker(w, cx))),
                    )
                    .child(
                        mini("semantic-models", Icon::Box, "打开模型中心", p)
                            .on_click(cx.listener(|s, _, w, cx| s.open_models(w, cx))),
                    ),
            )
            .child(
                self.orb_region(div().relative(), "workflow-list")
                    .min_h_0()
                    .flex_1()
                    .mr(-side)
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::vertical(&g.tree.0)),
                    ),
            )
            .child(hairline(p))
            .child(tools);
        if let Some(n) = selected {
            body = body
                .child(
                    self.orb_region(row().relative(), "workflow-properties")
                        .gap(px(5.))
                        .child(
                            button("edit-node", Icon::Pencil, "参数", false, cx)
                                .map(|d| self.graph_control(d, p))
                                .flex_1()
                                .justify_center()
                                .when(inspecting, |d| {
                                    self.orb_mark(
                                        d.relative(),
                                        crate::coach::Subject::NodeParams(n.node_id.clone()),
                                    )
                                })
                                .on_click(cx.listener(|s, _, w, cx| s.edit_node(w, cx))),
                        )
                        .child(
                            row()
                                .flex_shrink_0()
                                .on_children_prepainted(|_bounds, _, _cx| {
                                    #[cfg(feature = "capture")]
                                    gpui_liquid_glass::capture::record("trace-path", &_bounds, _cx)
                                })
                                .child(
                                    mini(
                                        "trace-path",
                                        Icon::Route,
                                        if trace.is_some() {
                                            "退出路径高亮  ·  Esc"
                                        } else {
                                            "高亮上游与下游  ·  F"
                                        },
                                        p,
                                    )
                                    .guided(self, p)
                                    .when(trace.is_some(), |d| d.bg(tint(brand(p), 36)))
                                    .on_click(cx.listener(
                                        |s, _, w, cx| {
                                            s.graph.toggle_trace();
                                            w.focus(&s.focus, cx);
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            row()
                                .flex_shrink_0()
                                .on_children_prepainted(|_bounds, _, _cx| {
                                    #[cfg(feature = "capture")]
                                    gpui_liquid_glass::capture::record("node-output", &_bounds, _cx)
                                })
                                .child(
                                    mini("node-output", Icon::Eye, "节点产物与审计", p)
                                        .guided(self, p)
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.graph_preview(w, cx)),
                                        ),
                                ),
                        )
                        .when(
                            n.can_target()
                                || g.groups.folded(&n.node_id).is_some()
                                || g.groups.selection_count() > 1,
                            |d| {
                                d.child(
                                    row()
                                        .flex_shrink_0()
                                        .on_children_prepainted(|_bounds, _, _cx| {
                                            #[cfg(feature = "capture")]
                                            gpui_liquid_glass::capture::record(
                                                "run-target",
                                                &_bounds,
                                                _cx,
                                            )
                                        })
                                        .child(
                                            mini(
                                                "run-target",
                                                Icon::Play,
                                                "运行到这里  ·  Shift + F5",
                                                p,
                                            )
                                            .guided(self, p)
                                            .on_click(
                                                cx.listener(|s, _, w, cx| {
                                                    s.run_to_selection(w, cx)
                                                }),
                                            ),
                                        ),
                                )
                            },
                        ),
                )
                .child(
                    row()
                        .gap(px(4.))
                        .min_w_0()
                        .w_full()
                        .child(tiny(n.label.clone(), p).min_w_0().flex_1())
                        .child(
                            tiny(
                                format!("· {} 入 / {} 出", n.inputs.len(), n.outputs.len()),
                                p,
                            )
                            .flex_shrink_0(),
                        )
                        .when(
                            n.can_target()
                                && g.groups.folded(&n.node_id).is_none()
                                && g.groups.selection_count() <= 1,
                            |d| {
                                d.child(overview::tutorial::probe(
                                    "resume-node",
                                    link("resume-node", "接续", p)
                                        .guided(self, p)
                                        .h(px(22.))
                                        .text_size(px(12.))
                                        .px(px(3.))
                                        .aria_label("从这里继续")
                                        .tooltip(|w, cx| {
                                            Tooltip::new(
                                                "从这里继续 · 当前输入或历史表 · Ctrl + F5",
                                            )
                                            .build(w, cx)
                                        })
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.resume_selected(w, cx)),
                                        ),
                                ))
                            },
                        )
                        .when(inspecting, |d| {
                            self.orb_mark(
                                d.relative(),
                                crate::coach::Subject::Node(n.node_id.clone()),
                            )
                        }),
                );
        }
        body.child(
            row()
                .justify_between()
                .child(
                    mini("smaller", Icon::ZoomOut, "缩小", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.graph.zoom(0.82);
                            cx.notify()
                        })),
                )
                .child(
                    link("100", format!("{:.0}%", g.camera.z * 100.), p)
                        .guided(self, p)
                        .when(g.tree_compact, |d| d.px(px(1.)))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.graph.reset_zoom();
                            cx.notify()
                        })),
                )
                .child(
                    mini("larger", Icon::ZoomIn, "放大", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.graph.zoom(1.22);
                            cx.notify()
                        })),
                )
                .child(
                    row()
                        .flex_shrink_0()
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("auto-arrange", &_bounds, _cx)
                        })
                        .child(
                            mini("auto-arrange", Icon::LayoutGrid, "按依赖整理节点  ·  L", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| {
                                    w.focus(&s.focus, cx);
                                    s.arrange_nodes(cx)
                                })),
                        ),
                )
                .child(
                    mini("fit", Icon::Maximize, "显示整张图  ·  Home", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, _, cx| {
                            let g = &mut s.graph;
                            g.camera = g.fit_workflow();
                            cx.notify()
                        })),
                ),
        )
    }
    pub fn workflow(&self, p: Palette, cx: &Context<Self>) -> Div {
        let trace = self
            .graph
            .traced_from
            .as_ref()
            .and_then(|_| self.graph.draft.lineage(&self.graph.selected));
        row()
            .min_h_0()
            .flex_1()
            .items_stretch()
            .child(self.objects(p, trace.as_ref(), cx))
            .child(div().w(px(1.)).bg(rgb(line(p))))
            .child(self.dag(p, trace.as_ref(), cx))
    }
}

#[cfg(feature = "capture")]
impl Graph {
    pub fn tracing(&self) -> bool {
        self.traced_from.is_some()
    }
    pub fn pending_link(&self) -> Option<usize> {
        self.wire.as_ref().map(|w| w.targets.len())
    }
    pub fn probe(&self) -> (Bounds<Pixels>, Bounds<Pixels>, Point<Pixels>, [f32; 3]) {
        let c = self.camera;
        let b = self.bounds.get();
        let center = self
            .draft
            .node(&self.selected)
            .map(|n| {
                let (x, y) = c.project(Position {
                    x: self.axis.map(n.position.x),
                    y: self.visual_y(n),
                });
                // The header is draggable at every zoom, even on a tall multi-port node.
                b.origin + point(px(x + WIDTH * c.z / 2.), px(y + 27. * c.z))
            })
            .unwrap_or(b.center());
        (b, self.mini_bounds.get(), center, [c.x, c.y, c.z])
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, Drag, Graph, HEIGHT, Node, Position, Workflow};
    use crate::gpui::{point, px};

    #[test]
    fn click_jitter_and_undo_during_drag_do_not_persist_temporary_positions() {
        let mut g = Graph::default();
        let flow = Workflow {
            nodes: vec![Node {
                node_id: "a".into(),
                position: Position {
                    x: 588.62744,
                    y: 121.625,
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        g.load(Some(&flow), true);
        g.layout(1068., 744.);
        let start = point(px(120.), px(128.));
        let begin = |g: &mut Graph| {
            g.drag = Some(Drag::Node {
                start,
                id: "a".into(),
                original: g.draft.nodes[0].position,
            });
        };
        let moved = point(px(146.), px(200.));
        for at in [start, point(px(121.), px(130.))] {
            begin(&mut g);
            g.follow(moved);
            g.follow(at);
            g.release(false);
            assert_eq!(g.draft, flow);
            assert!(!g.dirty && g.undo.is_empty());
        }
        begin(&mut g);
        g.follow(moved);
        g.release(false);
        let committed = g.draft.clone();
        assert_ne!(committed, flow);
        begin(&mut g);
        g.follow(moved);
        g.history(false);
        g.release(false);
        assert_eq!(g.draft, flow);
        assert!(!g.dirty && g.drag.is_none());
        g.history(true);
        assert_eq!(g.draft, committed);
    }
    #[test]
    fn object_tree_reset_clears_a_pending_reveal_from_another_workflow() {
        let tree = super::ObjectTree::default();
        tree.scroll_to_item(599);
        assert_eq!(tree.0.logical_scroll_top_index(), 599);
        tree.set_offset(point(px(0.), px(0.)));
        assert_eq!(tree.0.logical_scroll_top_index(), 0);
    }

    #[test]
    fn scrolling_to_another_node_does_not_select_or_edit_it() {
        let mut g = Graph::default();
        let wf = Workflow {
            nodes: ["selected", "target"]
                .into_iter()
                .map(|id| Node {
                    node_id: id.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        g.load(Some(&wf), true);
        g.selected = "selected".into();
        let before = g.draft.clone();
        for id in ["target", "missing"] {
            g.reveal_node(id);
            assert_eq!(g.selected, "selected");
            assert_eq!(g.draft, before);
            assert!(!g.dirty);
        }
    }

    #[test]
    fn projection_is_reversible_after_skipped_layers() {
        let map = super::Axis::from_columns(vec![120., 120., 1500., 1920., 2450., 3860.]);
        assert_eq!(map.map(1500.), 620.);
        for x in [-33., 57., 120., 245., 1920., 2400., 3860., 3900.] {
            assert!((map.unmap(map.map(x)) - x).abs() < 0.001);
        }
    }
    #[test]
    fn focal_point_survives_zoom() {
        let mut cam = Camera {
            x: -11.,
            y: 100.,
            z: 1.,
        };
        let pos = cam.inverse(138., 180.);
        cam.zoom(0.57, 138., 180.);
        let (x, y) = cam.project(pos);
        assert!((x - 138.).abs() < 0.001 && (y - 180.).abs() < 0.001)
    }
    #[test]
    fn undo_limit_keeps_unsaved_changes_dirty() {
        let mut g = Graph::default();
        g.load(Some(&Workflow::default()), true);
        for n in 1..=40 {
            g.start_edit();
            g.draft.name = n.to_string();
        }
        for _ in 0..40 {
            g.history(false);
        }
        assert_eq!(g.draft.name, "8");
        assert!(g.dirty);
        for x in [740., 774., 775., 790., 815.] {
            g.layout(x, 450.);
            assert_eq!(g.width + g.tree_width() + 1., x);
        }
    }
    #[test]
    fn fitting_and_resizing_keep_nodes_above_minimap() {
        let mut g = Graph::default();
        let wf = Workflow {
            nodes: [0., 500., 1130.]
                .into_iter()
                .enumerate()
                .map(|(i, y)| Node {
                    node_id: i.to_string(),
                    position: Position { x: 0., y },
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        g.load(Some(&wf), true);
        g.layout(1068., 744.);
        g.layout(634., 411.);
        let (_, y) = g.camera.project(g.draft.nodes[0].position);
        assert!(y >= 46. && y + HEIGHT * g.camera.z <= g.height - g.bottom_inset());
        let cam = g.fit_workflow();
        for n in &g.draft.nodes {
            let (_, y) = cam.project(n.position);
            assert!(y >= 46. && y + HEIGHT * cam.z <= g.height - g.bottom_inset());
        }
    }
    #[test]
    fn compact_input_column_fits_between_overlays() {
        let wf = Workflow {
            nodes: [500., 60.]
                .into_iter()
                .enumerate()
                .map(|(i, y)| Node {
                    node_id: i.to_string(),
                    position: Position { x: 10., y },
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut g = Graph::default();
        g.load(Some(&wf), true);
        g.layout(632., 411.);
        for n in &g.draft.nodes {
            let (_, y) = g.camera.project(n.position);
            assert!(y > 46. && y + HEIGHT * g.camera.z < g.height - g.bottom_inset());
        }
    }
    #[test]
    fn run_policy_survives_saving_and_stays_local_to_its_workflow() {
        let mut g = Graph::default();
        let mut flow = Workflow {
            workflow_id: "old".into(),
            nodes: vec![Node {
                node_id: "input".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        g.load(Some(&flow), true);
        g.incremental = true;
        g.selected = "node-removed".into();
        g.load(Some(&flow), false);
        assert!(g.incremental);
        // Different workflows can use identical node identifiers.
        flow.workflow_id = "other".into();
        g.load(Some(&flow), false);
        assert!(!g.incremental);
        g.incremental = true;
        g.load(Some(&flow), true);
        assert!(!g.incremental);
        flow.mark_native().unwrap();
        g.load(Some(&flow), true);
        assert!(g.incremental);
        g.incremental = false;
        g.load(Some(&flow), false);
        assert!(!g.incremental);
    }
    #[test]
    fn undo_removal_preserves_workflow() {
        let mut g = Graph::default();
        let wf = Workflow {
            nodes: vec![Node {
                node_id: "a".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        g.load(Some(&wf), true);
        g.remove("a");
        assert!(g.dirty);
        g.history(false);
        assert!(!g.dirty);
        assert_eq!(g.draft, wf);
        g.history(true);
        assert!(g.draft.nodes.is_empty());
    }
}
