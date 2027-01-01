//! One native coach overlay. Expose live navigation only while explaining the workbench.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, ProgressView, gpui::base::FocusTrapElement};

const WHITE: u32 = 0xffffff;
const AQUA: u32 = 0xa5f4ff;
const QUIET: u32 = 0xd8eafd;

#[derive(Clone, Copy)]
struct Layout {
    rail: Pixels,
    left: Pixels,
    width: Pixels,
    edge: Pixels,
    title: f32,
    body: f32,
    tight: bool,
    word: Pixels,
    height: Pixels,
}
impl Layout {
    fn new(view: Size<Pixels>, panel_width: f32, pointing: bool) -> Self {
        let width = view.width.as_f32();
        let height = view.height.as_f32();
        let tight = height < 630. || width < 820.;
        let edge = if tight { 20. } else { 38. };
        let rail = if pointing {
            (width - panel_width).clamp(0., width * 0.32)
        } else {
            0.
        };
        let gutter = (width * 0.09).clamp(32., 130.);
        let offset = if pointing {
            rail + if tight { 67. } else { 110. }
        } else {
            gutter
        };
        let available = (width - offset - if pointing { edge } else { gutter }).clamp(262., 844.);
        let left = offset.max((width - available) * 0.5);
        Self {
            rail: px(rail),
            left: px(left),
            width: px(available),
            edge: px(edge),
            height: view.height,
            title: (available / 20.8).clamp(22., if tight { 30. } else { 40. }),
            body: (available / 31.).clamp(17., if tight { 19. } else { 23. }),
            tight,
            word: px((width * 0.51).min(height * 0.75).min(655.)),
        }
    }
}

// A line break means a complete thought. The delay depends on how much
// there is to read. No timer can change the current slide or scroll it.
pub(super) fn reading_pause(line: &str) -> u64 {
    (line.chars().count() as u64 * 142 + 760).clamp(3400, 8300)
}

fn paragraphs(tour: Tour, sentence: &str, size: f32, column: Option<reading::Column<'_>>) -> Div {
    let first = column.is_none();
    let key = tour.index() + if tour.tool.is_some() { START.len() } else { 0 };
    let mut delay = if first { 4880 } else { 520 };
    let mut body = col()
        .w_full()
        .flex_shrink_0()
        .gap(px(if first { 2. } else { size * 0.62 }))
        .on_children_prepainted(|_b, _, _cx| {
            #[cfg(feature = "capture")]
            gpui_liquid_glass::capture::record("opening-paragraphs", &_b, _cx);
        });
    for (i, line) in sentence.lines().enumerate() {
        let copy = text(line.to_owned(), size, 0xf5f9ff)
            .font_weight(FontWeight::NORMAL)
            .line_height(px(size * 1.66))
            .w_full()
            .flex_shrink_0()
            .when(first, |d| d.text_center())
            .when_some(column.as_ref(), |d, c| d.pr(c.inset(line, size)));
        body = if tour.instant || (!first && tour.revisiting) {
            body.child(copy)
        } else {
            body.child(motion::reveal(("tour-phrase", key * 4 + i), delay, copy))
        };
        delay += reading_pause(line);
    }
    body
}

fn greeting(layout: Layout, tour: Tour, cx: &App) -> Div {
    let Layout {
        edge,
        tight,
        word,
        body,
        ..
    } = layout;
    let name = if tight { 33. } else { 45. };
    let top = edge + px(if tight { 38. } else { 51. });
    let slide = tour.slide();
    col()
        .absolute()
        .left_0()
        .w_full()
        .top(top)
        .bottom(top + px(if tight { 18. } else { 32. }))
        .px(edge)
        .items_center()
        .justify_center()
        .child(
            div()
                .w(word)
                .h(word * welcome::RATIO)
                .flex_shrink_0()
                .child(welcome::word(tour.instant)),
        )
        .child(div().h(px(if tight { 10. } else { 18. })).flex_shrink_0())
        .child({
            let product = text(slide.title, name, WHITE)
                .font_family(appearance::interface_font(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(px(name * 1.30))
                .text_center();
            if tour.instant {
                product.into_any_element()
            } else {
                motion::reveal("welcome-studio", 3940, product).into_any_element()
            }
        })
        .child(
            div()
                .w_full()
                .pt(px(if tight { 10. } else { 16. }))
                .child(paragraphs(tour, slide.sentence, body.min(22.), None)),
        )
}

fn chapter(
    layout: Layout,
    tour: Tour,
    title_text: &str,
    sentence: &str,
    handle: &ScrollHandle,
    w: &Window,
    cx: &App,
) -> Div {
    let Layout {
        edge,
        left,
        width,
        title,
        body,
        tight,
        height,
        ..
    } = layout;
    let n = tour.index() + 1;
    let total = tour.slides().len();
    let top = if tight {
        edge + px(59.)
    } else {
        (height * 0.218).min(px(235.))
    };
    let bottom = if tight {
        edge + px(63.)
    } else {
        (height * 0.135).max(px(98.))
    };
    let label = tour.slide().label;
    let progress = ProgressView::new(
        "opening-progress",
        "导览进度",
        Some(n as f32 / total as f32),
    )
    .height(3.)
    .color(AQUA)
    .track(tint(AQUA, 62));
    let header = row()
        .w_full()
        .flex_shrink_0()
        .gap(px(14.))
        .child(text(label, if tight { 16. } else { 18. }, AQUA).font_weight(FontWeight::MEDIUM))
        .child(div().w(px(if tight { 106. } else { 154. })).child(progress))
        .child(text(
            format!("{n} / {total}"),
            if tight { 14. } else { 16. },
            QUIET,
        ));
    let column = reading::Column {
        window: w,
        family: reader_family(cx),
        width: width.as_f32() - 18.,
    };
    let copy = paragraphs(tour, sentence, body, Some(column))
        .pr(px(18.))
        .pb(px(8.));
    let reading = scroll("opening-reader", handle, copy).on_children_prepainted(|_b, _, _cx| {
        #[cfg(feature = "capture")]
        gpui_liquid_glass::capture::record("opening-scroll", &_b, _cx);
    });
    col()
        .absolute()
        .left(left)
        .w(width)
        .top(top)
        .bottom(bottom)
        .child(header)
        .child(div().h(px(if tight { 10. } else { 19. })).flex_shrink_0())
        .child(
            text(title_text.to_owned(), title, WHITE)
                .w_full()
                .font_weight(FontWeight::MEDIUM)
                .line_height(px(title * 1.42))
                .pb(px(if tight { 14. } else { 23. }))
                .flex_shrink_0(),
        )
        .child(reading)
}

impl Studio {
    // Carry the background over the first live control on the project page.
    // Only paint. The original buttons keep their own actions.
    pub(in super::super) fn dissolve_opening(
        &mut self,
        layer: Div,
        step: Option<usize>,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let Some(start) = self.coach.opening_exit else {
            return layer;
        };
        let elapsed = gpui_liquid_glass::motion::now().saturating_duration_since(start);
        let opacity = motion::departure(elapsed);
        if step != Some(1) || cx.reduce_motion() || opacity <= 0. {
            self.coach.opening_exit = None;
            return layer;
        }
        w.request_animation_frame();
        let layout = Layout::new(w.viewport_size(), self.panel_width, false);
        let field = welcome::field(false, cx);
        layer.child(
            div().absolute().inset_0().opacity(opacity).child(
                canvas(
                    |_, _, _| (),
                    move |screen, _, w, _| {
                        light::tour(screen, None, layout.left, layout.rail, field, w);
                    },
                )
                .absolute()
                .inset_0(),
            ),
        )
    }

    pub(in super::super) fn opening_layer(
        &mut self,
        tour: Tour,
        p: Palette,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let viewport = w.viewport_size();
        let layout = Layout::new(viewport, self.panel_width, tour.on_workbench());
        let Layout {
            left,
            width,
            edge,
            tight,
            ..
        } = layout;
        let slide = tour.slide();
        let can_begin = self.start_case_available();
        let last = tour.ready();
        let tools = tour.tool.is_some();
        let first = !tools && tour.index() == 0;
        let entries = self.coach.orb.targets.clone();
        let target = slide.anchor.subject();
        let fallback = self.modal_tooltip.clone();
        let field = welcome::field(first, cx);
        let rail = if first { px(0.) } else { layout.rail };
        let shade = canvas(
            move |screen, w, cx| {
                w.set_tooltip(fallback);
                let hole = target.as_ref().and_then(|s| entries.bounds_of(s, None));
                #[cfg(feature = "capture")]
                {
                    gpui_liquid_glass::capture::record("opening-window", &[screen], cx);
                    if let Some(b) = hole {
                        gpui_liquid_glass::capture::record("opening-spot", &[b], cx);
                    }
                }
                let _ = (cx, screen);
                hole
            },
            move |bounds, b, w, _| light::tour(bounds, b, left, rail, field, w),
        )
        .absolute()
        .inset_0();
        let audio = self.narration_tools(p, cx);
        let buttons = self
            .coach
            .opening_buttons
            .get_or_insert_with(|| Buttons::new(cx));
        let make = |id: &'static str, label: &'static str, action: Action, main: bool| {
            let button = ActionButton::new(
                id,
                label,
                cx.listener(move |s, _, w, cx| s.opening_action(action, w, cx)),
            )
            .style(ButtonStyle::Glass);
            let button = match action {
                Action::Back => button.icon(Icon::ArrowLeft),
                Action::Next => button.icon(Icon::ArrowRight),
                Action::Tools => button.icon(Icon::Compass),
                Action::Case if can_begin => button.icon(Icon::BookOpen),
                _ => button,
            };
            let button = if main || action == Action::Back {
                button.large()
            } else if tight {
                button.small()
            } else {
                button
            };
            probe(
                id,
                div()
                    .id((id, 1usize))
                    .track_focus(&buttons.actions[action as usize])
                    .child(button),
            )
        };
        let mut head = row()
            .absolute()
            .top(edge)
            .gap(px(if tight { 10. } else { 15. }));
        if first {
            head = head
                .right(edge)
                .when(!cx.reduce_motion() && !tour.instant, |h| {
                    h.child(make("opening-pace", "显示全文", Action::Pace, false))
                });
        } else {
            let lens = self.coach.orb.optics.lens(false, p, w, cx);
            head = head
                .left(left)
                .w(width)
                .child(div().relative().size(px(placement::ORB)).child(lens))
                .when(!tight || !tools, |h| {
                    h.child(
                        text(
                            if tools {
                                "更多工具"
                            } else if tour.on_workbench() {
                                "认识工作台"
                            } else {
                                "TextFlow Studio"
                            },
                            if tight { 16. } else { 19. },
                            WHITE,
                        )
                        .font_weight(FontWeight::MEDIUM),
                    )
                })
                .child(gap())
                .when(tools && tour.index() + 1 < TOOLS.len(), |h| {
                    h.child(make("opening-return", "返回案例", Action::Return, false))
                })
                .when(!cx.reduce_motion(), |h| {
                    h.child(make(
                        "opening-pace",
                        if tour.instant {
                            "逐段显示"
                        } else {
                            "显示全文"
                        },
                        Action::Pace,
                        false,
                    ))
                });
        }
        head = head.child(audio).child(make(
            "opening-skip",
            if last { "自己探索" } else { "跳过导览" },
            Action::Dismiss,
            false,
        ));
        let mut controls = row()
            .absolute()
            .bottom(edge)
            .gap(px(if tight { 11. } else { 16. }));
        if first {
            controls = controls
                .left_0()
                .w_full()
                .justify_center()
                .bottom(px(if tight { 25. } else { 58. }));
        } else {
            controls = controls.left(left).w(width).child(make(
                "opening-back",
                "上一页",
                Action::Back,
                false,
            ));
        }
        let action = if last { Action::Case } else { Action::Next };
        let next = if last {
            if can_begin {
                "开始案例"
            } else {
                "回到当前工作"
            }
        } else if tools && tour.index() + 1 == TOOLS.len() {
            "返回案例"
        } else if first {
            "认识 TextFlow"
        } else if !tools
            && !tour.on_workbench()
            && matches!(
                START.get(tour.index() + 1).map(|s| s.anchor),
                Some(Anchor::Page(_))
            )
        {
            "认识工作台"
        } else if !tools && tour.index() + 2 == START.len() {
            "看看案例"
        } else {
            "下一页"
        };
        controls = controls
            .child(make("opening-next", next, action, true))
            .when(last, |d| {
                d.child(make("opening-tools", "了解其他工具", Action::Tools, false))
            })
            .when(!first && !tight && !last, |d| {
                d.child(gap())
                    .child(
                        gpui_liquid_glass::surfaces::toolbar(p)
                            .px(px(16.))
                            .child(text(
                                "←  →  翻页      ↑  ↓  滚动      Esc  退出",
                                15.,
                                p.ink,
                            )),
                    )
            });
        let title_text = if last && !can_begin {
            "随时可以回来"
        } else {
            slide.title
        };
        let sentence = if last && !can_begin {
            "你可以回到刚才的工作。\n保存修改或完成当前操作后，从精灵球里点“选择练习”，就能开始案例。"
        } else {
            slide.sentence
        };
        self.speech.describe(
            if first {
                "欢迎使用 TextFlow Studio"
            } else {
                title_text
            },
            sentence,
        );
        let content = if first {
            greeting(layout, tour, cx)
        } else {
            chapter(layout, tour, title_text, sentence, &buttons.reader, w, cx)
        }
        .font_family(reader_family(cx))
        .on_children_prepainted(|_bounds, _, _cx| {
            #[cfg(feature = "capture")]
            gpui_liquid_glass::capture::record("opening-text", &_bounds, _cx);
        });
        let dialog = div()
            .absolute()
            .inset_0()
            .id("opening-guide")
            .role(Role::Dialog)
            .aria_label(format!(
                "开屏导览  {}  {}  {}",
                slide.label, title_text, sentence
            ))
            .occlude()
            .capture_any_mouse_down(|_, w, _| w.prevent_default())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(shade)
            .child(content)
            .child(head)
            .child(controls)
            .tab_group()
            .focus_trap("opening-modal", &buttons.scope);
        div().absolute().inset_0().child(dialog)
    }
}
