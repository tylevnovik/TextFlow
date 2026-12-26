use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Tile {
    x: f32,
    y: f32,
    color: u32,
    selected: bool,
    dim: bool,
}
fn coord(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}
fn rect(origin: Point<Pixels>, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(origin + coord(x, y), size(px(w), px(h)))
}

impl Studio {
    fn node_tile(
        &self,
        n: &Node,
        t: Tile,
        order: usize,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (glyph, _, group) = self.class(n, p);
        let z = self.graph.camera.z;
        let id = n.node_id.clone();
        let off = n.bypassed();
        let phase = self.node_status(&n.node_id);
        let title = n.label.clone();
        let status = if off {
            "已旁路"
        } else if phase.is_empty() {
            group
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
            .id(format!("node-{}", n.node_id))
            .absolute()
            .left(px(t.x))
            .top(px(t.y))
            .w(px(WIDTH * z))
            .h(px(HEIGHT * z))
            .gap(px(6. * z))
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
            .aria_label(n.label.clone())
            .tooltip(move |w, cx| Tooltip::new(format!("{title} · 双击编辑参数")).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.focus(&s.focus, cx);
                    s.graph.selected = id.clone();
                    s.graph.reveal_selected();
                    if e.click_count == 2 {
                        s.edit_node(w, cx)
                    } else if s.busy.is_none()
                        && let Some(node) = s.graph.draft.node(&id)
                    {
                        s.graph.drag = Some(Drag::Node {
                            start: e.position,
                            original: node.position,
                            id: id.clone(),
                        });
                    }
                    cx.notify()
                }),
            );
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
            let (label, font) = labels::compact(&n.label, z);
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
                .child(
                    row()
                        .gap(px(7. * z))
                        .child(tag_icon(glyph, t.color, 25. * z))
                        .child(
                            bold(
                                n.label.clone(),
                                (14. * z).max(11.5),
                                if off { p.faint } else { ink(p) },
                            )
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
                        .child(text(status.to_owned(), (11.5 * z).max(10.), muted(p)).truncate())
                        .child(gap())
                        .child(text(hint, (10.5 * z).max(9.5), muted(p)).truncate()),
                );
            for right in [false, true] {
                if if right {
                    !n.outputs.is_empty()
                } else {
                    !n.inputs.is_empty()
                } {
                    tile = tile.child(
                        div()
                            .absolute()
                            .top(px(HEIGHT * z / 2. - 4.5 * z))
                            .size(px(9. * z))
                            .rounded_full()
                            .border(px((1.5 * z).max(1.)))
                            .border_color(rgb(t.color))
                            .bg(rgb(area(p)))
                            .when(right, |d| d.right(px(-5.2 * z)))
                            .when(!right, |d| d.left(px(-5.2 * z))),
                    );
                }
            }
        }
        tile
    }

    fn minimap(
        &self,
        mini: Camera,
        tiles: Vec<Tile>,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let view = self.graph.camera;
        let bounds = self.graph.mini_bounds.clone();
        let width = self.graph.width;
        let height = self.graph.height;
        div()
            .id("minimap")
            .absolute()
            .right(px(14.))
            .bottom(px(14.))
            .rounded(px(12.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(line(p)))
            .bg(p.material(Glass::Frosted, rgb(area(p))))
            .shadow(p.floating_shadow(false))
            .w(px(MAP_W))
            .h(px(MAP_H))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    let at = e.position - s.graph.mini_bounds.get().origin;
                    let x = (f32::from(at.x) - mini.x) / mini.z;
                    let y = (f32::from(at.y) - mini.y) / mini.z;
                    s.graph.camera.x = s.graph.width / 2. - x * s.graph.camera.z;
                    s.graph.camera.y = s.graph.center_y() - y * s.graph.camera.z;
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        bounds.set(b);
                        for t in tiles {
                            let r = rect(
                                b.origin,
                                t.x,
                                t.y,
                                (WIDTH * mini.z - 1.).max(1.),
                                (HEIGHT * mini.z).max(1.5),
                            );
                            w.paint_quad(
                                fill(
                                    r,
                                    tint(
                                        t.color,
                                        if t.selected {
                                            255
                                        } else if t.dim {
                                            39
                                        } else {
                                            160
                                        },
                                    ),
                                )
                                .corner_radii(px(1.)),
                            );
                        }
                        let scale = mini.z / view.z;
                        let camera = rect(
                            b.origin,
                            mini.x - view.x * scale,
                            mini.y - view.y * scale,
                            width * scale,
                            height * scale,
                        );
                        w.paint_quad(quad(
                            camera,
                            px(2.),
                            tint(brand(p), 19),
                            px(1.2),
                            rgb(brand(p)),
                            BorderStyle::default(),
                        ));
                    },
                )
                .size_full(),
            )
    }

    pub(super) fn dag(&self, p: Palette, trace: Option<&Lineage<'_>>, cx: &Context<Self>) -> Div {
        let g = &self.graph;
        let camera = g.camera;
        let z = camera.z;
        let surface = g.bounds.clone();
        let map = g.fit(MAP_W, MAP_H, 9.);
        let tile = |n: &Node, c: Camera| {
            let (x, y) = c.project(Position {
                x: g.axis.map(n.position.x),
                y: n.position.y,
            });
            Tile {
                x,
                y,
                color: self.class(n, p).1,
                selected: n.node_id == g.selected,
                dim: trace.is_some_and(|path| !path.includes(&n.node_id)),
            }
        };
        let positions = g
            .draft
            .nodes
            .iter()
            .map(|n| (n.node_id.as_str(), tile(n, camera)))
            .collect::<HashMap<_, _>>();
        let mut arcs = vec![];
        let mut seen = std::collections::HashSet::new();
        for e in &g.draft.edges {
            let (Some(&a), Some(&b)) = (
                positions.get(e.from_node.as_str()),
                positions.get(e.to_node.as_str()),
            ) else {
                continue;
            };
            if !seen.insert((&e.from_node, &e.to_node)) {
                continue;
            }
            let direction = trace.and_then(|path| path.direction(&e.from_node, &e.to_node));
            if trace.is_none() || direction.is_some() {
                arcs.push((a, b, direction));
            }
        }
        arcs.sort_by_key(|(a, b, _)| a.selected || b.selected);
        let mut stage = div()
            .id("dag-canvas")
            .relative()
            .h_full()
            .flex_1()
            .overflow_hidden()
            .bg(rgb(if p.dark { 0x181e28 } else { 0xf5f8fc }))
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
                        s.graph.release(false);
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.graph.release(true);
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
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        surface.set(b);
                        let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
                        let step = (24. * z).clamp(16., 36.);
                        let mut y = camera.y.rem_euclid(step);
                        while y < height {
                            let mut x = camera.x.rem_euclid(step);
                            while x < width {
                                w.paint_quad(
                                    fill(rect(b.origin, x, y, 1.45, 1.45), tint(muted(p), 49))
                                        .corner_radii(px(0.7)),
                                );
                                x += step;
                            }
                            y += step;
                        }
                        for (a, target, direction) in arcs {
                            let from = a.x + WIDTH * z;
                            let to = target.x;
                            let y = a.y + HEIGHT * z * 0.5;
                            let end = target.y + HEIGHT * z * 0.5;
                            let arm = ((to - from).abs() * 0.48).max(34. * z).min(154. * z);
                            let on = a.selected || target.selected || direction.is_some();
                            let mut path = PathBuilder::stroke(px(
                                if on { 2.35 } else { 1.12 } * z.clamp(0.52, 1.3)
                            ));
                            path.move_to(b.origin + coord(from, y));
                            path.cubic_bezier_to(
                                b.origin + coord(to, end),
                                b.origin + coord(from + arm, y),
                                b.origin + coord(to - arm, end),
                            );
                            let tone = if target.selected
                                || direction == Some(workflow::Direction::Upstream)
                            {
                                teal(p)
                            } else {
                                brand(p)
                            };
                            if let Ok(line) = path.build() {
                                w.paint_path(
                                    line,
                                    if on {
                                        tint(tone, 226)
                                    } else {
                                        tint(muted(p), if p.dark { 100 } else { 83 })
                                    },
                                );
                            }
                            if on && z >= labels::INDEX_ZOOM {
                                // At t=1/2 the symmetric cubic has midpoint
                                // (P0+P3)/2 and tangent proportional to P3-P0-(arm,0).
                                let (dx, dy) = (to - from - arm, end - y);
                                let len = dx.hypot(dy);
                                if len > 4. {
                                    let factor = (6. * z).clamp(3., 6.) / len;
                                    let (dx, dy) = (factor * dx, factor * dy);
                                    let middle =
                                        b.origin + coord((from + to) * 0.5, (y + end) * 0.5);
                                    let mut arrow = PathBuilder::fill();
                                    arrow.move_to(middle + coord(dx, dy));
                                    arrow.line_to(middle + coord(-dx - 0.85 * dy, -dy + 0.85 * dx));
                                    arrow.line_to(middle + coord(-dx + 0.85 * dy, -dy - 0.85 * dx));
                                    arrow.close();
                                    if let Ok(mark) = arrow.build() {
                                        w.paint_path(mark, tint(tone, 255));
                                    }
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
            let Some(t) = positions.get(n.node_id.as_str()).copied() else {
                continue;
            };
            if t.x + WIDTH * z < -2.
                || t.y + HEIGHT * z < -2.
                || t.x > g.width + 2.
                || t.y > g.height + 2.
            {
                continue;
            }
            stage = stage.child(self.node_tile(n, t, i, p, cx));
        }
        if g.draft.nodes.is_empty() {
            stage = stage.child(blank(
                Icon::Workflow,
                "添加第一个节点",
                "点击节点列表中的加号，从输入、处理或分析节点开始。",
                p,
            ))
        }
        if !g.map_hidden {
            stage = stage.child(self.minimap(
                map,
                g.draft.nodes.iter().map(|n| tile(n, map)).collect(),
                p,
                cx,
            ));
        }
        let stats = format!(
            "{} 个节点  ·  {} 条连接",
            g.draft.nodes.len(),
            g.draft.edges.len()
        );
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
                .when(trace.is_none(), |d| d.child(tiny(stats, p)))
                .when_some(trace, |d, path| {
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
                .when(g.dirty, |d| d.child(badge("未保存", p.amber)))
                .when(g.incremental, |d| d.child(badge("增量", teal(p)))),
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
                    if trace.is_some() {
                        if g.width > 520. {
                            "点节点切换路径  ·  统计包括旁路和未执行的连接"
                        } else {
                            "点节点切换  ·  Esc 退出高亮"
                        }
                    } else if g.width > 520. {
                        "拖动平移  ·  滚轮缩放  ·  双击编辑  ·  F 高亮路径"
                    } else {
                        "滚轮缩放  ·  双击编辑"
                    },
                    p,
                )),
        );
        col().flex_1().h_full().child(stage)
    }
}
