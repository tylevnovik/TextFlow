use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, Form as GlassForm, MetricCard, ProgressView};

fn shown(size: Option<u64>) -> String {
    size.map(bytes).unwrap_or_else(|| "—".into())
}
fn percent(value: Option<f32>) -> String {
    value
        .map(|n| format!("{n:.1}%"))
        .unwrap_or_else(|| "—".into())
}
fn color(gate: &Decision, p: Palette) -> u32 {
    if gate.mode == res::Mode::Blocked {
        p.minus
    } else if gate.tight() || gate.budget.memory.is_none() || gate.mode != res::Mode::Normal {
        p.amber
    } else {
        teal(p)
    }
}

/// Missing samples break the line. The right edge is the latest reading.
fn trend(values: Vec<Option<f32>>, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let width = (f32::from(bounds.size.width) - 5.).max(0.);
            let height = (f32::from(bounds.size.height) - 6.).max(0.);
            let step = width / values.len().saturating_sub(1).max(1) as f32;
            for level in [0., 0.5, 1.] {
                let origin = bounds.origin + point(px(2.), px(3. + height * level));
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(width), px(0.7))),
                    tint(color, 25),
                ));
            }
            let mut path = PathBuilder::stroke(px(1.7));
            let mut stroke = false;
            for (i, v) in values.iter().enumerate() {
                let Some(v) = v else {
                    stroke = false;
                    continue;
                };
                let x = 2. + width - step * (values.len() - i - 1) as f32;
                let y = 3. + height * (1. - v.clamp(0., 1.));
                let pos = bounds.origin + point(px(x), px(y));
                if stroke {
                    path.line_to(pos)
                } else {
                    path.move_to(pos - point(px(1.2), px(0.)));
                    path.line_to(pos);
                }
                stroke = true;
                if i + 1 == values.len() {
                    let end = Bounds::new(pos - point(px(2.5), px(2.5)), size(px(5.), px(5.)));
                    window.paint_quad(fill(end, rgb(color)).corner_radii(px(2.5)));
                }
            }
            if let Ok(line) = path.build() {
                window.paint_path(line, rgb(color));
            }
        },
    )
    .w_full()
    .h(px(30.))
}

impl Reading {
    fn cards(&self, p: Palette, width: f32) -> Div {
        let last = self.latest();
        let cpu = self
            .samples
            .iter()
            .map(|r| r.process_cpu.map(|v| v / 100.))
            .collect();
        let scale = self
            .samples
            .iter()
            .filter_map(|r| r.process_bytes)
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let rss = self
            .samples
            .iter()
            .map(|r| r.process_bytes.map(|v| v as f32 / scale))
            .collect();
        let ram = self
            .samples
            .iter()
            .map(|r| {
                r.memory
                    .map(|m| m.available_bytes as f32 / m.total_bytes as f32)
            })
            .collect();
        let cards = MetricCard::new(p, width);
        // Keep gaps in the live signal. A missing sample is not a zero.
        let mut group = cards.group();
        for (name, value, detail, signal, color) in [
            (
                "TextFlow CPU",
                percent(last.process_cpu),
                format!("全机 CPU  {}", percent(last.system_cpu)),
                cpu,
                brand(p),
            ),
            (
                "TextFlow 内存",
                shown(last.process_bytes),
                format!("会话采样峰值  {}", shown(self.peak)),
                rss,
                teal(p),
            ),
            (
                "系统可用内存",
                shown(last.memory.map(|m| m.available_bytes)),
                format!("物理内存  {}", shown(last.memory.map(|m| m.total_bytes))),
                ram,
                if p.dark { 0xb8a7ff } else { 0x7650d8 },
            ),
        ] {
            group = group.child(
                cards
                    .item(name, value, detail, color)
                    .child(trend(signal, color)),
            );
        }
        group
    }
}

fn distribution(gate: &Decision, p: Palette) -> Div {
    let c = color(gate, p);
    let mut body = paper(p)
        .flex_shrink_0()
        .p(px(16.))
        .gap(px(10.))
        .child(
            row()
                .gap(px(9.))
                .child(heading("工作流内存预估", p))
                .child(tiny(
                    format!("{} 篇", count(gate.estimate.input.documents as usize)),
                    p,
                ))
                .child(gap())
                .child(badge(gate.label(), c)),
        )
        .child(
            row()
                .gap(px(14.))
                .child(col().flex_1().child(tiny("任务预计峰值", p)).child(bold(
                    bytes(gate.estimated_bytes),
                    19.,
                    ink(p),
                )))
                .child(col().flex_1().child(tiny("本次可用", p)).child(bold(
                    shown(gate.budget.usable_bytes),
                    19.,
                    ink(p),
                )))
                .child(col().flex_1().child(tiny("计算线程上限", p)).child(bold(
                    match gate.mode {
                        res::Mode::Blocked => "暂缓运行".to_owned(),
                        res::Mode::Normal | res::Mode::Staggered => {
                            format!("{} 个", gate.requested_threads)
                        }
                        _ => format!("{} → {} 个", gate.requested_threads, gate.estimate.threads),
                    },
                    19.,
                    c,
                ))),
        );
    let mut list = gate.estimate.parts.iter().enumerate().collect::<Vec<_>>();
    list.sort_by_key(|(_, part)| std::cmp::Reverse(part.bytes));
    for (i, part) in list {
        let ratio = part.bytes as f32 / gate.estimated_bytes.max(1) as f32;
        let hint = part.advice.clone();
        body = body.child(
            row()
                .id(("usage-part", i))
                .gap(px(14.))
                .child(text(part.label.clone(), 13., ink(p)).w(px(142.)).truncate())
                .child(
                    div().flex_1().min_w_0().child(
                        ProgressView::meter(("usage-meter", i), part.label.clone(), Some(ratio))
                            .height(6.)
                            .color(brand(p))
                            .track(tint(brand(p), 26)),
                    ),
                )
                .child(
                    text(bytes(part.bytes), 13., muted(p))
                        .w(px(94.))
                        .text_right(),
                )
                .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
        );
    }
    if gate.mode == res::Mode::Blocked {
        let deficit = gate
            .estimated_bytes
            .saturating_add(gate.budget.reserve_bytes)
            .saturating_sub(gate.budget.memory.map_or(0, |m| m.available_bytes));
        body = body.child(
            text(
                if gate.budget.usable_bytes == Some(0) {
                    format!(
                        "要保留设定的系统空间并运行此流程，还需释放约 {}。",
                        bytes(deficit)
                    )
                } else {
                    format!("仍需释放约 {}。{}", bytes(deficit), gate.advice())
                },
                13.,
                c,
            )
            .line_height(px(20.)),
        );
    } else if gate.mode == res::Mode::Staggered {
        body = body.child(
            text(
                format!(
                    "同时运行预计 {}。各分支依次执行，单个分支仍可使用全部计算线程。",
                    bytes(gate.normal_bytes)
                ),
                13.,
                c,
            )
            .line_height(px(20.)),
        );
    } else if gate.mode != res::Mode::Normal {
        body = body.child(
            text(
                format!(
                    "原计划预计 {}。调整并行度后保留全部文档和分析参数。",
                    bytes(gate.normal_bytes)
                ),
                13.,
                c,
            )
            .line_height(px(20.)),
        );
    } else if gate.tight() {
        body = body.child(text(gate.advice(), 13., c).line_height(px(20.)));
    }
    body.child(text("按当前输入范围、启用的词表和冷启动估算，含模型与中间结果。词汇分布和缓存会影响实际峰值，文件导出与显存另计。",12.,muted(p)).line_height(px(18.)))
}

impl Studio {
    pub(crate) fn reserve_label(&self) -> String {
        match self.live_budget() {
            Ok(b) if b.configured_reserve_mib.is_some() => format!(
                "{} · {}",
                if self.prefs.reserve_mib.is_some() {
                    "自定"
                } else {
                    "环境变量"
                },
                bytes(b.reserve_bytes)
            ),
            Ok(b) if b.memory.is_some() => format!("自动 · {}", bytes(b.reserve_bytes)),
            Ok(_) => "自动".to_owned(),
            Err(_) => "预留设置无效".to_owned(),
        }
    }

    pub(crate) fn monitor_nav(&self, p: Palette, cx: &Context<Self>) -> Div {
        row()
            .flex_shrink_0()
            .on_children_prepainted(|_b, _, _cx| {
                #[cfg(feature = "capture")]
                gpui_liquid_glass::capture::record("resource-open", &_b, _cx);
            })
            .child(
                tap("resource-open")
                    .aria_label("资源监控")
                    .w_full()
                    .h(px(33.))
                    .justify_center()
                    .rounded(px(12.))
                    .gap(px(9.))
                    .hover(move |s| s.bg(tint(p.muted, 19)))
                    .child(icon(Icon::Activity, 17., ink(p)))
                    .when(!self.compact, |d| {
                        d.px(px(11.))
                            .child(text("资源监控", 14., ink(p)))
                            .child(gap())
                            .when(
                                self.prefs.nav_width == 0. || self.prefs.nav_width >= 186.,
                                |d| d.child(self.monitor.readout.clone()),
                            )
                    })
                    .tooltip(|w, cx| {
                        Tooltip::new("资源监控与内存预估  ·  Ctrl + Shift + M").build(w, cx)
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.open_monitor(w, cx))),
            )
    }

    fn budget_card(&self, panel: &Panel, p: Palette, small: bool, cx: &Context<Self>) -> Div {
        let uses_env = std::env::var_os(res::RESERVE_ENV).is_some();
        let form = GlassForm::new(p);
        let mut b = paper(p)
            .flex_shrink_0()
            .p(px(if small { 12. } else { 16. }))
            .gap(px(if small { 6. } else { 9. }))
            .child(
                row()
                    .gap(px(8.))
                    .on_children_prepainted(|_b, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("resource-controls", &_b, _cx);
                    })
                    .child(heading("给系统预留", p))
                    .child(tiny(self.reserve_label(), p))
                    .child(gap())
                    .child(
                        form.secondary(
                            "reserve-auto",
                            if uses_env {
                                "沿用环境"
                            } else {
                                "恢复自动"
                            },
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.reserve_change(true, w, cx))),
                    )
                    .child(
                        div().w(px(98.)).child(
                            Input::new(&panel.input)
                                .h(px(32.))
                                .aria_label("自定系统预留内存 GiB"),
                        ),
                    )
                    .child(tiny("GiB", p))
                    .child(
                        form.primary("reserve-apply", "应用")
                            .on_click(cx.listener(|s, _, w, cx| s.reserve_change(false, w, cx))),
                    ),
            );
        match self.live_budget() {
            Ok(budget) => {
                if let Some(m) = budget.memory {
                    let available = m.available_bytes;
                    let usable = budget.usable_bytes.unwrap_or_default();
                    let used = m.total_bytes - available;
                    let pieces = [
                        ("已用", used, if p.dark { 0x72839d } else { 0x95a5bd }),
                        ("预留区", available.min(budget.reserve_bytes), p.amber),
                        ("可用于计算", usable, teal(p)),
                    ];
                    let mut strip = row().h(px(9.)).w_full().rounded_full().overflow_hidden();
                    let mut key = row().w_full().gap(px(8.)).justify_between();
                    for (name, n, c) in pieces {
                        strip = strip.child(
                            div()
                                .h_full()
                                .w(relative(n as f32 / m.total_bytes as f32))
                                .bg(rgb(c)),
                        );
                        key = key.child(
                            row()
                                .gap(px(6.))
                                .child(dot(c))
                                .child(tiny(format!("{name}  {}", bytes(n)), p)),
                        );
                    }
                    b = b.child(strip).child(key);
                    if budget.reserve_bytes >= available {
                        b = b.child(
                            text(
                                "系统可用内存已到预留线。请先释放内存或下调预留量。",
                                13.,
                                p.minus,
                            )
                            .line_height(px(19.)),
                        );
                    }
                } else {
                    b = b.child(text("暂时无法读取系统内存，预估仍可查看。", 13., p.amber));
                }
            }
            Err(e) => b = b.child(text(format!("{e:#}"), 13., p.minus)),
        }
        let hint = if self.busy.is_some() {
            "本次任务沿用启动时的预留量。新设置从下一次任务生效。"
        } else if uses_env {
            "已设置 TEXTFLOW_MEMORY_RESERVE_MIB。清除自定值后使用该环境变量。"
        } else if self.prefs.reserve_mib.is_some() {
            "已设置系统预留目标。其余可用内存均可用于计算。"
        } else {
            "自动预留物理内存的 1/8，向上取整到 GiB，通常至少 2 GiB。其余可用内存均可用于计算。"
        };
        b.child(text(hint, 12., muted(p)).line_height(px(18.)))
            .when_some(panel.error.clone(), |d, e| d.child(text(e, 13., p.minus)))
    }
    pub(crate) fn monitor_view(&self, w: &Window, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let panel = self.monitor.panel.as_ref()?;
        let size = w.viewport_size();
        let width = (f32::from(size.width) - 42.).min(800.);
        let height = (f32::from(size.height) - 38.).min(772.);
        let last = self.monitor.reading.latest();
        let small = height < 600.;
        let padding = if small { 11. } else { 18. };
        let mut body = col()
            .p(px(padding))
            .gap(px(if small { 7. } else { 12. }))
            .child(
                self.orb_region(
                    self.monitor
                        .reading
                        .cards(p, width - padding * 2.)
                        .relative(),
                    "monitor-readings",
                ),
            )
            .child(
                row()
                    .gap(px(5.))
                    .child(tiny(
                        format!("最近 {} 个采样点", self.monitor.reading.samples.len()),
                        p,
                    ))
                    .child(gap())
                    .child(tiny(
                        if last.workers == 0 {
                            "当前无推理子进程".to_string()
                        } else {
                            format!(
                                "含 {} 个推理进程 · {}",
                                last.workers,
                                shown(last.worker_bytes)
                            )
                        },
                        p,
                    )),
            );
        if let Some(run) = &self.monitor.run {
            let mut job = col()
                .flex_shrink_0()
                .gap(px(5.))
                .px(px(14.))
                .py(px(10.))
                .bg(tint(brand(p), 16))
                .rounded(px(10.))
                .child(
                    row()
                        .gap(px(8.))
                        .child(bold(
                            format!(
                                "{} · {}",
                                if run.active {
                                    "正在运行"
                                } else {
                                    "上次任务"
                                },
                                run.name
                            ),
                            13.,
                            ink(p),
                        ))
                        .when_some(run.peak, |d, peak| {
                            d.child(tiny(format!("采样峰值 {}", bytes(peak)), p))
                        })
                        .child(gap())
                        .when(run.active && self.control.is_running(), |d| {
                            d.child(
                                ActionButton::new(
                                    "resource-stop",
                                    "停止任务",
                                    cx.listener(|s, _, _, cx| {
                                        s.control.request_stop();
                                        cx.notify();
                                    }),
                                )
                                .small()
                                .style(ButtonStyle::Destructive),
                            )
                        }),
                );
            if let Some(g) = &run.gate {
                job = job.child(
                    text(
                        g.summary(),
                        12.,
                        if g.mode == res::Mode::Blocked {
                            p.minus
                        } else {
                            muted(p)
                        },
                    )
                    .line_height(px(18.)),
                );
            }
            body = body.child(self.orb_region(job.relative(), "monitor-job"));
        }
        body = body.child(self.orb_region(
            self.budget_card(panel, p, small, cx).relative(),
            "monitor-reserve",
        ));
        let fallback = |s: String| {
            paper(p)
                .p(px(15.))
                .child(heading("工作流内存预估", p))
                .child(text(s, 13., muted(p)).line_height(px(22.)))
        };
        let workload = match &panel.projection {
            None => fallback("正在读取工作流和语料范围…".into()),
            Some(Err(e)) => fallback(e.clone()),
            Some(Ok(forecast)) => match self.live_budget() {
                Ok(b) => distribution(&forecast.decide(b), p),
                Err(e) => fallback(format!("{e:#}")),
            },
        };
        body = body.child(self.orb_region(workload.relative(), "monitor-forecast"));
        let sheet = col()
            .id("resource-sheet")
            .role(Role::Dialog)
            .aria_label("资源监控")
            .w(px(width))
            .h(px(height))
            .bg(rgb(area(p)))
            .rounded(px(21.))
            .shadow(p.floating_shadow(true))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .px(px(20.))
                    .h(px(if small { 47. } else { 57. }))
                    .flex_shrink_0()
                    .gap(px(10.))
                    .child(tag_icon(Icon::Activity, brand(p), 28.))
                    .child(page_title("资源监控", p))
                    .child(gap())
                    .child(dot(if last.memory.is_some() {
                        teal(p)
                    } else {
                        p.amber
                    }))
                    .child(tiny(
                        if self.monitor.reading.samples.is_empty() {
                            "正在采样"
                        } else {
                            "每秒更新"
                        },
                        p,
                    ))
                    .child(
                        tool("monitor-close", Icon::X, "关闭  ·  Esc", false, cx)
                            .on_click(cx.listener(|s, _, w, cx| s.close_monitor(w, cx))),
                    ),
            )
            .child(hairline(p))
            .child(scroll("resource-content", &panel.scroll, body))
            .child(hairline(p))
            .child(
                row()
                    .h(px(if small { 29. } else { 36. }))
                    .flex_shrink_0()
                    .px(px(20.))
                    .child(tiny("CPU 按全机计 · 内存为主进程与推理进程的工作集合计", p))
                    .child(gap())
                    .child(tiny("Esc 关闭", p)),
            );
        Some(
            col()
                .absolute()
                .inset_0()
                .occlude()
                .items_center()
                .justify_center()
                .bg(tint(0x071629, if p.dark { 136 } else { 72 }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, w, cx| {
                        s.close_monitor(w, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(sheet),
        )
    }
}
