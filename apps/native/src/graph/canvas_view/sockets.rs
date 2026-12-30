use super::*;
use ports::Socket;

pub(super) struct Pin<'a> {
    pub node: &'a Node,
    pub output: bool,
    pub index: usize,
    pub linked: usize,
}

impl Graph {
    pub(in crate::graph) fn socket_caption(label: &str) -> &str {
        match label {
            "规则处理后 Token" => "处理后词项",
            "Token 输入" | "Token 语料" => "切词结果",
            _ => label,
        }
    }
}

impl Studio {
    pub(super) fn socket_row(
        &self,
        pin: Pin<'_>,
        t: Tile,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Pin {
            node,
            output,
            index,
            linked,
        } = pin;
        let port = &ports::side(node, output)[index];
        let socket = Socket::new(node, port, output);
        let wire = self.graph.wire.as_ref();
        let focus = wire.is_some_and(|v| v.start == socket);
        let target = wire.and_then(|v| v.targets.get(&socket)).copied();
        let available = target.is_some();
        let active = focus || available;
        let dim = !active && (t.dim || wire.is_some_and(|v| v.start.output != output));
        let intake = !output && port.extra.get("allow_multiple") == Some(&Value::Bool(true));
        let side = if output {
            "输出"
        } else if intake {
            "输入，可接多条线"
        } else {
            "输入"
        };
        let name = ports::title(port);
        let count = if linked == 0 {
            "未连接".to_owned()
        } else {
            format!("已连 {linked} 条")
        };
        let action = match target {
            Some(true) => "点击确认补入切词",
            Some(false) => "点击完成连接",
            None if focus => "再次点击或按 Esc 取消",
            None if wire.is_some_and(|v| v.start.output != output) => "无法连接，点击查看原因",
            None if wire.is_some() => "点击切换起点",
            None if linked > 0 && !output && !intake => "已占用，可在节点连接中断开",
            _ => "点击后选择另一端",
        };
        let kind = ports::type_label(&port.port_type)
            .filter(|label| *label != name)
            .map_or_else(String::new, |label| format!(" · {label}"));
        let hint = format!(
            "{side} · {name}{kind} · {count}\n{action}\n{} · {}",
            port.port_type, port.port_id
        );
        let tone = if target == Some(true) {
            p.amber
        } else if focus || (output && !available) {
            brand(p)
        } else {
            teal(p)
        };
        let z = self.graph.camera.z;
        let labels = z >= labels::COMPACT_ZOOM;
        // The socket and its label are a single hit target. Adjacent rows never
        // overlap at overview zoom, nor do targets cover the draggable header.
        let half = if labels { WIDTH / 2. - 2. } else { 10. };
        let outer = 10.;
        let w = (half + outer) * z;
        let h = (ROW - 1.) * z;
        let dot = (if active { 12. } else { 10. } * z).max(1.5).min(h);
        let x = t.x + if output { WIDTH * z } else { 0. };
        let y = t.y + ports::offset(index) * z;
        let dx = (if output { half } else { outer }) * z;
        let id = format!(
            "pin-{}-{}-{index}",
            node.node_id,
            if output { "out" } else { "in" }
        );
        let mut control = row()
            .id(id.clone())
            .absolute()
            .left(px(x - dx))
            .top(px(y - h * 0.5))
            .w(px(w))
            .h(px(h))
            .rounded(px(6. * z))
            .cursor_pointer()
            .aria_label(format!(
                "{} · {side} · {name} · {count} · {action}",
                node.label
            ))
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .when(active, |r| r.bg(tint(tone, if p.dark { 72 } else { 32 })))
            .hover(move |r| r.bg(tint(tone, if p.dark { 98 } else { 54 })))
            .when(dim, |r| r.opacity(0.46))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    s.pick_socket(socket.clone(), e.position, w, cx);
                }),
            );
        if labels {
            let caption = Graph::socket_caption(name);
            let label = match target {
                Some(true) => format!("+ {caption}"),
                _ if intake => format!("{caption} +"),
                _ => caption.to_string(),
            };
            let font = (11.5 * z).max(9.5);
            let color = if active {
                tone
            } else if linked > 0 {
                ink(p)
            } else {
                muted(p)
            };
            let text = if active {
                bold(label, font, color)
            } else {
                text(label, font, color)
            };
            control = control.child(
                text.absolute()
                    .left(px(if output { 1. } else { (outer + 10.) * z }))
                    .w(px((half - 12.) * z))
                    .top(px(0.))
                    .line_height(px(h))
                    .when(output, |d| d.text_right())
                    .truncate(),
            );
        }
        let marker = div()
            .absolute()
            .left(px(dx - dot * 0.5))
            .top(px((h - dot) * 0.5))
            .size(px(dot))
            .rounded_full()
            .border(px((1.8 * z).max(0.8).min(dot * 0.5)))
            .border_color(rgb(tone))
            .bg(rgb(if linked > 0 || focus { tone } else { area(p) }))
            .when(active, |r| {
                r.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), tint(tone, 58).into()).spread_radius(px(3. * z)),
                ])
            })
            .when(available, |r| {
                r.flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(dot * 0.36)).rounded_full().bg(rgb(tone)))
            })
            .map(|d| self.orb_mark(d, crate::coach::Subject::Action));
        // Replay clicks the same painted circle seen by the user, rather than
        // a guessed node center or a command that bypasses pointer dispatch.
        #[cfg(feature = "capture")]
        let marker = marker.child(
            canvas(
                move |b, w, cx| {
                    if w.content_mask().bounds.contains(&b.center()) {
                        gpui_liquid_glass::capture::record(&id, &[b], cx);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        control.child(marker).when(self.orb_on_page(), |d| {
            self.orb_mark(
                d,
                crate::coach::Subject::Port(node.node_id.clone(), output, port.port_id.clone()),
            )
        })
    }
}
