use super::*;
use std::collections::HashMap;
mod clip;
mod sockets;

// Endpoints for different wires must remain distinct when two components
// collapse. Count each crossing once, then space the ends in edge order.
#[derive(Clone, Copy, Default)]
struct Fan {
    total: usize,
    next: usize,
}
impl Fan {
    fn anchor(&mut self) -> f32 {
        let i = self.next;
        self.next += 1;
        let span = self.total.saturating_sub(1) as f32;
        let step = (HEIGHT - 28.) / span.max(1.);
        HEIGHT * 0.5 + (i as f32 - span * 0.5) * step.min(22.)
    }
}
#[derive(Clone, Copy)]
struct Tile {
    x: f32,
    y: f32,
    height: f32,
    color: u32,
    selected: bool,
    dim: bool,
}
impl Tile {
    fn on_stage(self, width: f32, height: f32, z: f32) -> bool {
        self.x + WIDTH * z >= -10. * z
            && self.y + self.height * z >= -2.
            && self.x <= width + 10. * z
            && self.y <= height + 2.
    }
}

fn coord(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}
fn rect(origin: Point<Pixels>, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(origin + coord(x, y), size(px(w), px(h)))
}

fn thumbnail_overlap(a: Point<Pixels>, b: Point<Pixels>, tolerance: f32) -> bool {
    let dx = (a.x - b.x).as_f32();
    let dy = (a.y - b.y).as_f32();
    dx * dx + dy * dy < tolerance * tolerance
}

struct WireBatch {
    line: Option<PathBuilder>,
    arrows: Option<PathBuilder>,
    last_clipped: Option<[(f32, f32); 4]>,
    width: Pixels,
    color: u32,
    alpha: u8,
}

impl WireBatch {
    fn new(width: Pixels, color: u32, alpha: u8) -> Self {
        Self {
            line: None,
            arrows: None,
            last_clipped: None,
            width,
            color,
            alpha,
        }
    }

    fn stroke(
        &mut self,
        curve: [(f32, f32); 4],
        origin: Point<Pixels>,
        clipped_end: bool,
        tolerance_squared: f32,
    ) {
        // Far ends of a fan can all leave the screen along the same stroke.
        // With a shared anchor and nearby control points, the Bézier stays
        // within the same subpixel distance over its entire visible span.
        if clipped_end
            && self.last_clipped.is_some_and(|last| {
                (curve[0] == last[0] || curve[3] == last[3])
                    && curve.into_iter().zip(last).all(|((x, y), (lx, ly))| {
                        let (dx, dy) = (x - lx, y - ly);
                        dx * dx + dy * dy <= tolerance_squared
                    })
            })
        {
            return;
        }
        self.last_clipped = clipped_end.then_some(curve);
        let [start, first, second, end] = curve.map(|(x, y)| origin + coord(x, y));
        let path = self
            .line
            .get_or_insert_with(|| PathBuilder::stroke(self.width));
        path.move_to(start);
        path.cubic_bezier_to(end, first, second);
    }

    fn arrow(&mut self, middle: Point<Pixels>, dx: f32, dy: f32) {
        // Overlapping arrowheads of the same color should stay filled.
        let path = self.arrows.get_or_insert_with(|| {
            PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                fill_rule: FillRule::NonZero,
            }))
        });
        path.move_to(middle + coord(dx, dy));
        path.line_to(middle + coord(-dx - 0.85 * dy, -dy + 0.85 * dx));
        path.line_to(middle + coord(-dx + 0.85 * dy, -dy - 0.85 * dx));
        path.close();
    }
}

impl Studio {
    fn node_tile(
        &self,
        n: &Node,
        t: Tile,
        order: usize,
        boundary: [Fan; 2],
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (glyph, _, group) = self.class(n, p);
        let z = self.graph.camera.z;
        let id = n.node_id.clone();
        let off = n.bypassed();
        let phase = self.node_status(n);
        let component = self.graph.groups.folded(&id);
        let folded = component.is_some();
        let title = component.map_or_else(|| n.label.clone(), |g| g.title.clone());
        let status = if off {
            "已旁路"
        } else if phase.is_empty() {
            group
        } else if self.busy.is_none() && phase == "completed" {
            "上次完成"
        } else if self.busy.is_none() && phase == "failed" {
            "上次失败"
        } else {
            results::status(phase)
        };
        let border = if t.selected {
            brand(p)
        } else if phase == "running" {
            teal(p)
        } else {
            line(p)
        };
        let mut tile = col()
            .id(component.map_or_else(
                || format!("node-{}", n.node_id),
                |g| format!("component-card-{}", g.id),
            ))
            .absolute()
            .left(px(t.x))
            .top(px(t.y))
            .w(px(WIDTH * z))
            .h(px(t.height * z))
            .gap(px(2. * z))
            .rounded(px(13. * z))
            .justify_center()
            .px(px(11. * z))
            .bg(rgb(if off { wash(p) } else { area(p) }))
            .border_color(rgb(border))
            .border(px(if t.selected { 2.0 } else { 1. }))
            .when(t.selected, |d| {
                d.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), tint(brand(p), 27).into())
                        .spread_radius(px(4. * z)),
                ])
            })
            .hover(move |s| s.border_color(rgb(t.color)))
            .cursor_pointer()
            .when(t.dim, |d| d.opacity(0.37))
            .aria_label(title.clone())
            .tooltip(move |w, cx| {
                Tooltip::new(if folded {
                    format!("{title} · 双击或按空格展开真实节点")
                } else {
                    format!("{title} · 双击编辑参数，Ctrl 点击可多选")
                })
                .build(w, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.focus(&s.focus, cx);
                    if s.graph.wire.take().is_some() {
                        s.notice.clear();
                    }
                    if e.modifiers.control || e.modifiers.platform {
                        s.graph.expand_member(&id);
                        s.graph.mark(&id);
                    } else if e.click_count == 2 {
                        s.graph.selected = id.clone();
                        if folded {
                            s.graph.toggle_group();
                        } else {
                            s.edit_node(w, cx);
                        }
                    } else if s.busy.is_none() {
                        s.graph.click_card(&id, e);
                    } else {
                        s.graph.selected = id.clone();
                        s.graph.reveal_selected();
                    }
                    cx.notify()
                }),
            );
        if self.orb_inspecting() {
            tile = self.orb_mark(tile, crate::coach::Subject::Node(n.node_id.clone()));
        } else if t.selected {
            tile = self.orb_mark(tile, crate::coach::Subject::Reading);
        }
        if let Some(component) = component
            && z >= labels::COMPACT_ZOOM
        {
            let [entry, exit] = boundary.map(|f| f.total);
            let failed = component
                .nodes
                .iter()
                .filter_map(|id| self.graph.draft.node(id))
                .filter(|n| self.node_status(n) == "failed")
                .count();
            let count = component.nodes.len();
            let detail = if failed > 0 {
                format!("{failed} 步失败 · 展开查看")
            } else if entry == 0 && exit == 0 {
                format!("{count} 个步骤")
            } else {
                format!("{count} 步  ·  {entry} 入  {exit} 出")
            };
            let tone = if failed > 0 { p.minus } else { teal(p) };
            tile = tile
                .bg(rgb(area(p)).blend(tint(tone, 12)))
                .border_color(rgb(if t.selected { brand(p) } else { tone }))
                .gap(px(7. * z))
                .child(
                    row()
                        .gap(px(6. * z))
                        .child(tag_icon(Icon::Layers, tone, 22. * z))
                        .child(
                            bold(component.title.clone(), (14. * z).max(11.), ink(p)).truncate(),
                        ),
                )
                .child(
                    row()
                        .gap(px(5. * z))
                        .child(text(detail, (11. * z).max(9.), muted(p)).truncate())
                        .child(gap())
                        .child(bold("双击展开", (11. * z).max(9.), tone).flex_shrink_0()),
                );
            // Toolbar controls use relative layout. Cards must remain at
            // the exact projected coordinates of their wires and hit areas.
            return self.graph_control(tile, p).absolute();
        }
        if z < 0.115 {
            tile = tile
                .border_0()
                .px_0()
                .bg(tint(t.color, if off { 65 } else { 184 }));
        } else if z < labels::INDEX_ZOOM {
            tile = tile
                .bg(rgb(area(p)).blend(tint(
                    t.color,
                    if off {
                        66
                    } else if t.selected {
                        162
                    } else {
                        73
                    },
                )))
                .items_center()
                .child(bold(
                    format!("{:02}", order + 1),
                    (z * 46.).clamp(8., 14.),
                    if off { muted(p) } else { ink(p) },
                ));
        } else if z < labels::COMPACT_ZOOM {
            let (label, font) =
                labels::compact(component.map_or(n.label.as_str(), |g| g.title.as_str()), z);
            let tone = match phase {
                "failed" => p.minus,
                "running" => brand(p),
                _ => t.color,
            };
            let focus = if t.selected { brand(p) } else { tone };
            tile = tile
                .px(px(8. * z))
                .rounded(px((17. * z).clamp(4., 10.)))
                .items_center()
                .border_color(tint(
                    focus,
                    if t.selected {
                        255
                    } else if off {
                        65
                    } else {
                        136
                    },
                ))
                .bg(rgb(area(p)).blend(tint(
                    focus,
                    if off {
                        10
                    } else if t.selected {
                        52
                    } else {
                        26
                    },
                )))
                .child(
                    bold(
                        label,
                        font,
                        if off {
                            muted(p)
                        } else if t.selected {
                            brand(p)
                        } else {
                            ink(p)
                        },
                    )
                    .line_height(px(font + 3.))
                    .truncate(),
                );
        } else {
            let hint = if off {
                "已停用".to_owned()
            } else {
                format!("{} 入    {} 出", n.inputs.len(), n.outputs.len())
            };
            tile = tile
                .pb(px((t.height - 54.) * z))
                .child(
                    row()
                        .gap(px(7. * z))
                        .child(tag_icon(glyph, t.color, 22. * z))
                        .child(
                            bold(
                                n.label.clone(),
                                (14. * z).max(11.5),
                                if off { p.faint } else { ink(p) },
                            )
                            .line_height(px(22. * z))
                            .truncate(),
                        ),
                )
                .child(
                    row()
                        .gap(px(5. * z))
                        .child(div().size(px(5.5 * z)).rounded_full().bg(rgb(match phase {
                            "failed" => p.minus,
                            "completed" => teal(p),
                            _ => t.color,
                        })))
                        .child(
                            text(status.to_owned(), (11.5 * z).max(10.), muted(p))
                                .line_height(px(16. * z))
                                .truncate(),
                        )
                        .child(gap())
                        .child(
                            text(hint, (10.5 * z).max(9.5), muted(p))
                                .line_height(px(16. * z))
                                .truncate(),
                        ),
                );
            if !n.inputs.is_empty() || !n.outputs.is_empty() {
                tile = tile.child(
                    div()
                        .absolute()
                        .top(px(50. * z))
                        .left(px(7. * z))
                        .right(px(7. * z))
                        .h(px(1.))
                        .bg(tint(line(p), 180)),
                );
            }
        }
        // Expanded cards normally have no coach wrapper. Record their
        // actual visible area for the same layout checks as folded cards.
        #[cfg(feature = "capture")]
        if component.is_none() && self.graph.groups.group(&n.node_id).is_some() {
            return Self::capture_graph_bounds(tile);
        }
        tile
    }

    fn minimap(
        &self,
        nav: navigator::Navigator,
        tiles: Vec<Tile>,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let bounds = self.graph.mini_bounds.clone();
        let (right, bottom) = self.graph.map_offset();
        let mini = nav.map;
        let dragging = matches!(
            self.graph.drag,
            Some(Drag::Navigator { .. } | Drag::Panel { .. })
        );
        let mut wires = Vec::new();
        let g = &self.graph;
        let nodes = g
            .draft
            .nodes
            .iter()
            .filter(|n| g.groups.visible(&n.node_id))
            .collect::<Vec<_>>();
        let indices = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.node_id.as_str(), i))
            .collect::<HashMap<_, _>>();
        for link in &g.draft.edges {
            let start = g.groups.representative(&link.from_node);
            let end = g.groups.representative(&link.to_node);
            if start == end {
                continue;
            }
            if let (Some(&a), Some(&b)) = (indices.get(start), indices.get(end)) {
                let from = if g.groups.folded(start).is_some() {
                    HEIGHT * 0.5
                } else {
                    ports::anchor(nodes[a], true, &link.from_port).unwrap_or(26.)
                };
                let to = if g.groups.folded(end).is_some() {
                    HEIGHT * 0.5
                } else {
                    ports::anchor(nodes[b], false, &link.to_port).unwrap_or(26.)
                };
                wires.push((a, b, from, to));
            }
        }
        paper(p)
            .id("minimap")
            .absolute()
            .map(|d| self.orb_mark(d, crate::coach::Subject::Action))
            .occlude()
            .aria_label("工作流导航图，拖动蓝框平移视野，拖动顶端横条移动导航图")
            .right(px(right))
            .bottom(px(bottom))
            .shadow(p.floating_shadow(false))
            .w(px(MAP_W))
            .h(px(MAP_H))
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus, cx);
                    s.graph.grab_map(e, nav);
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.graph.drag.is_some() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        s.graph.follow(e.position);
                    } else {
                        s.graph.release(true);
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if s.graph.drag.is_some() {
                        s.graph.follow(e.position);
                        s.graph.release(false);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                s.graph.scroll_map(
                    e.delta.pixel_delta(px(36.)),
                    e.modifiers.shift,
                    e.modifiers.control || e.modifiers.platform,
                );
                cx.stop_propagation();
                cx.notify()
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        bounds.set(b);
                        let dim = if p.dark { 73 } else { 52 };
                        let tw = (WIDTH * mini.z - 0.75).max(1.5);
                        // The navigator represents the whole graph in a few
                        // pixels. Coalesce marks that would overpaint the same
                        // subpixel area, keeping the selection and lens separate.
                        let scale = w.scale_factor();
                        let tolerance = 0.75 / scale;
                        let straight_tolerance = 0.35 / scale;
                        let mut paths = PathBuilder::stroke(px(0.85));
                        let mut last_wire = None;
                        for (src, dst, from, to) in wires {
                            let (a, b1) = (tiles[src], tiles[dst]);
                            if a.dim || b1.dim {
                                continue;
                            }
                            let start = b.origin + coord(a.x + tw, a.y + from * mini.z);
                            let end = b.origin + coord(b1.x, b1.y + to * mini.z);
                            if last_wire.is_some_and(|(old_start, old_end)| {
                                (old_start == start && thumbnail_overlap(old_end, end, tolerance))
                                    || (old_end == end
                                        && thumbnail_overlap(old_start, start, tolerance))
                            }) {
                                continue;
                            }
                            last_wire = Some((start, end));
                            paths.move_to(start);
                            // For the symmetric socket curve, the distance from
                            // the chord is bounded by 0.145 times its smaller span.
                            let dx = (end.x - start.x).as_f32().abs();
                            let dy = (end.y - start.y).as_f32().abs();
                            if 0.145 * dx.min(dy) <= straight_tolerance {
                                paths.line_to(end);
                            } else {
                                let mid = (start.x + end.x) * 0.5;
                                paths.cubic_bezier_to(end, point(mid, start.y), point(mid, end.y));
                            }
                        }
                        if let Ok(lines) = paths.build() {
                            w.paint_path(lines, tint(muted(p), dim));
                        }
                        let thumb = rect(b.origin, MAP_W / 2. - 16., 4., 30., 3.);
                        w.paint_quad(fill(thumb, tint(muted(p), 128)).corner_radii(px(1.5)));
                        let mut last_tile: Option<(Bounds<Pixels>, u32, u8)> = None;
                        for t in tiles {
                            let th = (t.height * mini.z).max(1.8);
                            let alpha = if t.selected {
                                255
                            } else if t.dim {
                                46
                            } else {
                                184
                            };
                            let r = rect(b.origin, t.x, t.y, tw, th);
                            if !t.selected
                                && last_tile.is_some_and(|(old, color, opacity)| {
                                    color == t.color
                                        && opacity == alpha
                                        && old.size == r.size
                                        && thumbnail_overlap(old.origin, r.origin, tolerance)
                                })
                            {
                                continue;
                            }
                            last_tile = (!t.selected).then_some((r, t.color, alpha));
                            if t.selected {
                                w.paint_quad(quad(
                                    r.dilate(px(1.8)),
                                    px((th / 2. + 1.3).min(4.)),
                                    rgb(area(p)),
                                    px(1.),
                                    rgb(brand(p)),
                                    BorderStyle::default(),
                                ));
                            }
                            w.paint_quad(
                                fill(r, tint(t.color, alpha)).corner_radii(px((th / 2.).min(2.5))),
                            );
                        }
                        let lens = Bounds::new(b.origin + nav.lens.origin, nav.lens.size);
                        let radius = px(7.)
                            .min(lens.size.height * 0.38)
                            .min(lens.size.width * 0.38);
                        w.paint_quad(quad(
                            lens,
                            radius,
                            tint(brand(p), if dragging { 44 } else { 24 }),
                            px(1.5),
                            rgb(brand(p)),
                            BorderStyle::default(),
                        ));
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h(px(navigator::GRIP))
                    .w_full()
                    .id("minimap-grip")
                    .tooltip(|w, cx| Tooltip::new("拖动横条移动小地图 · 双击归位").build(w, cx)),
            )
    }

    pub(super) fn dag(&self, p: Palette, trace: Option<&Lineage<'_>>, cx: &Context<Self>) -> Div {
        let g = &self.graph;
        let camera = g.camera;
        let z = camera.z;
        let surface = g.bounds.clone();
        let nav = g.navigator();
        let selected = g.groups.representative(&g.selected);
        let tile = |n: &Node, c: Camera, color| {
            let (x, y) = c.project(Position {
                x: g.axis.map(n.position.x),
                y: g.visual_y(n),
            });
            Tile {
                x,
                y,
                height: if g.groups.folded(&n.node_id).is_some() {
                    HEIGHT
                } else {
                    node_height(n)
                },
                color,
                selected: g.groups.selected(&n.node_id, selected),
                dim: g.wire.is_none() && trace.is_some_and(|path| !path.includes(&n.node_id)),
            }
        };
        let mut colors = HashMap::new();
        let positions = g
            .draft
            .nodes
            .iter()
            .filter(|n| g.groups.visible(&n.node_id))
            .map(|n| {
                let color = *colors
                    .entry(n.node_type.as_str())
                    .or_insert_with(|| self.class(n, p).1);
                (n.node_id.as_str(), (tile(n, camera, color), n))
            })
            .collect::<HashMap<_, _>>();
        let mut arcs = vec![];
        let mut boundaries = HashMap::<&str, [Fan; 2]>::new();
        if g.groups.has_folds() {
            for e in &g.draft.edges {
                let start = g.groups.representative(&e.from_node);
                let end = g.groups.representative(&e.to_node);
                if start != end {
                    if g.groups.folded(start).is_some() {
                        boundaries.entry(start).or_default()[1].total += 1;
                    }
                    if g.groups.folded(end).is_some() {
                        boundaries.entry(end).or_default()[0].total += 1;
                    }
                }
            }
        }
        let mut links = HashMap::new();
        let mut missing = 0;
        for e in &g.draft.edges {
            let start = g.groups.representative(&e.from_node);
            let end = g.groups.representative(&e.to_node);
            if start == end && g.groups.folded(start).is_some() {
                continue;
            }
            let (Some(&(a, source)), Some(&(b, target))) =
                (positions.get(start), positions.get(end))
            else {
                missing += 1;
                continue;
            };
            // Only visible socket rows read these counts. The curve itself can
            // cross the canvas even when one or both endpoint cards are hidden.
            if z >= 0.115 {
                if a.on_stage(g.width, g.height, z) {
                    *links
                        .entry((&e.from_node, true, &e.from_port))
                        .or_insert(0usize) += 1;
                }
                if b.on_stage(g.width, g.height, z) {
                    *links
                        .entry((&e.to_node, false, &e.to_port))
                        .or_insert(0usize) += 1;
                }
            }
            let mut lane = 0.;
            let from = if let Some(boundary) = boundaries.get_mut(start) {
                let port = boundary[1].anchor();
                lane = HEIGHT * 0.5 - port;
                Some(port)
            } else {
                ports::anchor(source, true, &e.from_port)
            };
            let to = if let Some(boundary) = boundaries.get_mut(end) {
                let port = boundary[0].anchor();
                lane += HEIGHT * 0.5 - port;
                Some(port)
            } else {
                ports::anchor(target, false, &e.to_port)
            };
            let broken = from.is_none() || to.is_none();
            missing += usize::from(broken);
            let direction = trace.and_then(|path| path.direction(&e.from_node, &e.to_node));
            if trace.is_none() || direction.is_some() || g.wire.is_some() {
                arcs.push((
                    a,
                    b,
                    from.unwrap_or(26.),
                    to.unwrap_or(26.),
                    direction,
                    broken,
                    lane,
                ));
            }
        }
        let preview = g.wire.as_ref().and_then(|wire| {
            let start = &wire.start;
            let (tile, node) = positions.get(start.node.as_str())?;
            let y = tile.y + ports::anchor(node, start.output, &start.id)? * z;
            let x = tile.x + if start.output { WIDTH * z } else { 0. };
            Some((coord(x, y), wire.cursor, start.output))
        });
        let region = if g.draft.nodes.is_empty() {
            "workflow-empty"
        } else {
            "workflow-canvas"
        };
        let stage = div()
            .id("dag-canvas")
            .relative()
            .map(|d| self.orb_region(d, region))
            .h_full()
            .flex_1()
            .overflow_hidden()
            .cursor(if g.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus, cx);
                    s.graph.drag = Some(Drag::Canvas {
                        start: e.position,
                        old: s.graph.camera,
                    });
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if let Some(wire) = &mut s.graph.wire {
                    wire.cursor = e.position;
                    cx.notify();
                }
                if s.graph.drag.is_none() {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    s.graph.follow(e.position)
                } else {
                    s.graph.release(true)
                }
                cx.notify()
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if s.graph.drag.is_some() {
                        s.graph.follow(e.position);
                        let connecting = s.graph.wire.is_some();
                        s.graph.release(false);
                        if connecting && s.graph.wire.is_none() {
                            s.notice.clear();
                        }
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if matches!(
                        s.graph.drag,
                        Some(Drag::Navigator { .. } | Drag::Panel { .. })
                    ) {
                        if s.graph.bounds.get().contains(&e.position) {
                            s.graph.follow(e.position);
                        }
                        s.graph.release(false);
                    } else {
                        s.graph.release(true);
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(28.));
                if e.modifiers.shift {
                    s.graph.camera.x += f32::from(d.x) + f32::from(d.y);
                } else {
                    let cursor = e.position - s.graph.bounds.get().origin;
                    let scale = (f32::from(d.y) * 0.003).exp().clamp(0.66, 1.52);
                    s.graph.camera.zoom(scale, cursor.x.into(), cursor.y.into());
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let mut scene = div().child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    surface.set(b);
                    let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
                    // Keep the dots anchored to the camera and give the grid a
                    // lower density when zoomed out to inspect the whole graph.
                    let step = (24. * z).clamp(28., 36.);
                    let dot = tint(muted(p), 49);
                    let first_x = camera.x.rem_euclid(step);
                    let mut y = camera.y.rem_euclid(step);
                    while y < height {
                        let mut x = first_x;
                        while x < width {
                            w.paint_quad(
                                fill(rect(b.origin, x, y, 1.45, 1.45), dot).corner_radii(px(0.7)),
                            );
                            x += step;
                        }
                        y += step;
                    }
                    let weight = z.clamp(0.52, 1.3);
                    let heavy = px(2.35 * weight);
                    let mut ordinary =
                        WireBatch::new(px(1.12 * weight), muted(p), if p.dark { 100 } else { 83 });
                    let mut downstream = WireBatch::new(heavy, brand(p), 226);
                    let mut upstream = WireBatch::new(heavy, teal(p), 226);
                    let mut broken_links = WireBatch::new(heavy, p.minus, 226);
                    let tolerance_squared = (0.35 / w.scale_factor()).powi(2);
                    let visible_y = -10.0..height + 10.;
                    for (a, target, start, finish, direction, broken, lane) in arcs {
                        let from = a.x + WIDTH * z;
                        let to = target.x;
                        let y = a.y + start * z;
                        let end = target.y + finish * z;
                        // For a steep link the two anchors can be distinct
                        // while the middles are only a fraction of a pixel apart.
                        let shift =
                            if lane != 0. && (end - y).abs() > (to - from).abs().max(48. * z) {
                                (end - y).signum() * lane.clamp(-32., 32.) * 0.5 * z
                            } else {
                                0.
                            };
                        let arm = ports::arm(to - from, z).max(shift.abs() * 1.5);
                        let Some(curve) =
                            clip::visible((from, y), (to, end), arm, shift, (width, height))
                        else {
                            continue;
                        };
                        let on = broken || a.selected || target.selected || direction.is_some();
                        let batch = if !on {
                            &mut ordinary
                        } else if broken {
                            &mut broken_links
                        } else if target.selected
                            || direction == Some(workflow::Direction::Upstream)
                        {
                            &mut upstream
                        } else {
                            &mut downstream
                        };
                        batch.stroke(
                            curve,
                            b.origin,
                            !visible_y.contains(&y) || !visible_y.contains(&end),
                            tolerance_squared,
                        );
                        let mid_x = (from + to) * 0.5 + shift * 0.75;
                        if on
                            && z >= labels::INDEX_ZOOM
                            && (-10.0..width + 10.).contains(&mid_x)
                            && visible_y.contains(&((y + end) * 0.5))
                        {
                            // Shifting both controls equally translates the midpoint
                            // by 3/4 of that shift without changing its tangent.
                            let (dx, dy) = (to - from - arm, end - y);
                            let len = dx.hypot(dy);
                            if len > 4. {
                                let factor = (6. * z).clamp(3., 6.) / len;
                                let (dx, dy) = (factor * dx, factor * dy);
                                let middle = b.origin + coord(mid_x, (y + end) * 0.5);
                                batch.arrow(middle, dx, dy);
                            }
                        }
                    }
                    // Put highlights above ordinary links and keep their arrowheads legible.
                    let mut arrows = [None, None, None, None];
                    for (batch, marks) in [ordinary, downstream, upstream, broken_links]
                        .into_iter()
                        .zip(&mut arrows)
                    {
                        if let Some(line) = batch.line
                            && let Ok(path) = line.build()
                        {
                            w.paint_path(path, tint(batch.color, batch.alpha));
                        }
                        *marks = batch.arrows.map(|path| (path, batch.color));
                    }
                    for (path, color) in arrows.into_iter().flatten() {
                        if let Ok(path) = path.build() {
                            w.paint_path(path, tint(color, 255));
                        }
                    }
                    if let Some((anchor, cursor, output)) = preview
                        && b.contains(&cursor)
                    {
                        let anchor = b.origin + anchor;
                        let (from, to) = if output {
                            (anchor, cursor)
                        } else {
                            (cursor, anchor)
                        };
                        if f32::from(to.x - from.x).hypot(f32::from(to.y - from.y)) > 7. {
                            let arm = coord(ports::arm(f32::from(to.x - from.x), z), 0.);
                            let mut path = PathBuilder::stroke(px(2.));
                            path.move_to(from);
                            path.cubic_bezier_to(to, from + arm, to - arm);
                            if let Ok(line) = path.build() {
                                w.paint_path(line, tint(brand(p), 194));
                            }
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        );
        for (i, n) in g.draft.nodes.iter().enumerate() {
            let Some((t, _)) = positions.get(n.node_id.as_str()).copied() else {
                continue;
            };
            if !t.on_stage(g.width, g.height, z) {
                continue;
            }
            scene = scene.child(
                self.node_tile(
                    n,
                    t,
                    i,
                    boundaries
                        .get(n.node_id.as_str())
                        .copied()
                        .unwrap_or_default(),
                    p,
                    cx,
                ),
            );
            if z >= 0.115 && g.groups.folded(&n.node_id).is_none() {
                for output in [false, true] {
                    for (index, port) in ports::side(n, output).iter().enumerate() {
                        let linked = links
                            .get(&(&n.node_id, output, &port.port_id))
                            .copied()
                            .unwrap_or_default();
                        let pin = sockets::Pin {
                            node: n,
                            output,
                            index,
                            linked,
                        };
                        scene = scene.child(self.socket_row(pin, t, p, cx));
                    }
                }
            }
        }
        let mut stage = stage.child(workbench_canvas(
            p,
            if p.dark { 0x181e28 } else { 0xf5f8fc },
            scene,
        ));
        if g.draft.nodes.is_empty() {
            stage = stage.child(blank(
                Icon::Workflow,
                "添加第一个节点",
                "点击节点列表中的加号，从输入、处理或分析节点开始。",
                p,
            ))
        }
        let count = g.groups.selection_count();
        let stats = if count > 1 && g.groups.folded(&g.selected).is_none() {
            format!("选中 {count} 个节点")
        } else if g.width < 430. {
            format!("{} 个节点", g.draft.nodes.len())
        } else {
            format!(
                "{} 个节点  ·  {} 条连接",
                g.draft.nodes.len(),
                g.draft.edges.len()
            )
        };
        let tools = g.wire.is_none() && trace.is_none();
        if tools {
            stage = stage.child(
                row()
                    .absolute()
                    .right(px(14.))
                    .top(px(9.))
                    .gap(px(5.))
                    .when(g.groups.group(&g.selected).is_some(), |d| {
                        d.child(
                            mini(
                                "component-toggle",
                                Icon::Layers,
                                "展开或折叠当前组合 · 空格",
                                p,
                            )
                            .map(|d| self.graph_control(d, p))
                            .on_click(cx.listener(|s, _, w, cx| {
                                w.focus(&s.focus, cx);
                                s.graph.toggle_group();
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        button(
                            "component-manager",
                            Icon::LayoutGrid,
                            if count > 1 && g.groups.folded(&g.selected).is_none() {
                                "组合选区"
                            } else {
                                "常用流程"
                            },
                            false,
                            cx,
                        )
                        .map(|d| self.graph_control(d, p))
                        .on_click(cx.listener(|s, _, w, cx| s.component_manager(w, cx))),
                    ),
            );
        }
        stage = stage.child(
            row()
                .absolute()
                .top(px(12.))
                .left(px(14.))
                .h(px(27.))
                .px(px(9.))
                .rounded(px(8.))
                .gap(px(6.))
                .bg(tint(area(p), 230))
                .max_w(px((g.width - if tools { 173. } else { 28. }).max(80.)))
                .overflow_hidden()
                .when_some(g.wire.as_ref(), |d, wire| {
                    d.child(bold(wire.prompt(&g.draft, g.width < 560.), 12., brand(p)).truncate())
                })
                .when(g.wire.is_none() && trace.is_none(), |d| {
                    d.child(tiny(stats, p))
                })
                .when(g.wire.is_none() && missing > 0, |d| {
                    d.child(badge(format!("{missing} 条缺端口"), p.minus))
                })
                .when_some(trace.filter(|_| g.wire.is_none()), |d, path| {
                    let name = g.draft.node(&g.selected).map_or_else(String::new, |node| {
                        clip(&node.label, if g.width > 640. { 18 } else { 8 })
                    });
                    d.child(bold(format!("上游 {}", path.upstream()), 12., teal(p)))
                        .child(icon(Icon::ArrowRight, 12., muted(p)))
                        .child(bold(name, 12., ink(p)).truncate())
                        .child(icon(Icon::ArrowRight, 12., muted(p)))
                        .child(bold(format!("下游 {}", path.downstream()), 12., brand(p)))
                        .when(g.width > 520., |r| r.child(tiny("  Esc 退出高亮", p)))
                })
                .when(g.dirty && g.wire.is_none(), |d| {
                    d.child(badge("未保存", p.amber))
                })
                .when(g.incremental && g.wire.is_none(), |d| {
                    d.child(badge("增量", teal(p)))
                }),
        );
        stage = stage.child(
            row()
                .absolute()
                .bottom(px(13.))
                .left(px(14.))
                .h(px(27.))
                .px(px(8.))
                .rounded(px(8.))
                .gap(px(6.))
                .bg(tint(area(p), 228))
                .child(icon(Icon::Mouse, 13., muted(p)))
                .child(tiny(
                    if g.wire.is_some() {
                        if g.width > 540. {
                            "拖动画布寻找另一端 · 点空白处取消"
                        } else {
                            "点空白处取消"
                        }
                    } else if trace.is_some() {
                        if g.width > 520. {
                            "点节点切换路径  ·  统计包括旁路和未执行的连接"
                        } else {
                            "点节点切换  ·  Esc 退出高亮"
                        }
                    } else if g.width > 520. {
                        "点两端连线  ·  滚轮缩放  ·  双击编辑  ·  F 高亮路径"
                    } else {
                        "点两端连线  ·  滚轮缩放"
                    },
                    p,
                )),
        );
        if !g.map_hidden && !g.draft.nodes.is_empty() {
            stage = stage.child(
                self.minimap(
                    nav,
                    g.draft
                        .nodes
                        .iter()
                        .filter_map(|n| {
                            let (projected, _) = positions.get(n.node_id.as_str())?;
                            Some(tile(n, nav.map, projected.color))
                        })
                        .collect(),
                    p,
                    cx,
                ),
            );
        }
        col().flex_1().h_full().child(stage)
    }
}

#[cfg(test)]
mod tests {
    use super::{WireBatch, coord, px};

    #[test]
    fn clipped_fan_coalescing_keeps_the_last_drawn_curve_as_reference() {
        let origin = coord(0., 0.);
        let tolerance_squared = 0.04;
        let mut batch = WireBatch::new(px(1.2), 0, 226);
        let first = [(10., 10.), (12., 10.), (12., 30.), (13., 40.)];
        let near = [(10., 10.), (12.1, 10.), (12.1, 30.), (13.1, 40.)];
        let distinct = [(10., 10.), (12.25, 10.), (12.25, 30.), (13.25, 40.)];

        batch.stroke(first, origin, true, tolerance_squared);
        batch.stroke(near, origin, true, tolerance_squared);
        assert_eq!(batch.last_clipped, Some(first));
        batch.stroke(distinct, origin, true, tolerance_squared);
        assert_eq!(batch.last_clipped, Some(distinct));
        batch.stroke(near, origin, false, tolerance_squared);
        assert_eq!(batch.last_clipped, None);
    }
}
