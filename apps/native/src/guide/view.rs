use super::*;
use manual::{Book, Paragraph, highlights};

fn glyph(book: Book) -> Icon {
    match book {
        Book::Start => Icon::BookOpenText,
        Book::Parameters => Icon::SlidersHorizontal,
        Book::Engine => Icon::Workflow,
        Book::Compute => Icon::FileCode,
        Book::Limits => Icon::Info,
        Book::Migration => Icon::FolderInput,
        Book::Keywords => Icon::TextSearch,
        Book::Patterns => Icon::BookOpen,
        Book::Plugins => Icon::Settings,
        Book::Models => Icon::Cpu,
        Book::Semantic => Icon::Network,
    }
}

impl Guide {
    fn marked(&self, value: &str, p: Palette) -> StyledText {
        let accent = brand(p);
        StyledText::new(value.to_owned()).with_highlights(
            highlights(value, &self.words).into_iter().map(|range| {
                (
                    range,
                    HighlightStyle {
                        background_color: Some(tint(accent, if p.dark { 54 } else { 26 }).into()),
                        color: Some(rgb(accent).into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            }),
        )
    }

    fn navigation(&self, p: Palette, cx: &Context<Studio>) -> Div {
        let list = uniform_list(
            "guide-list",
            self.matches.len(),
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .filter_map(|at| {
                        let g = s.guide.as_ref()?;
                        let i = *g.matches.get(at)?;
                        let ch = &chapters()[i];
                        let selected = at == g.active;
                        let color = if selected { brand(p) } else { ink(p) };
                        let tip = format!("{}  ·  {}", ch.book.label(), ch.title);
                        Some(
                            row().w_full().h(px(41.)).px(px(9.)).child(
                                tap(("guide-item", i))
                                    .aria_label(tip.clone())
                                    .w_full()
                                    .h(px(37.))
                                    .px(px(9.))
                                    .rounded(px(10.))
                                    .gap(px(8.))
                                    .when(selected, |d| {
                                        d.bg(tint(brand(p), if p.dark { 49 } else { 26 }))
                                    })
                                    .when(!selected, |d| d.hover(move |x| x.bg(tint(brand(p), 14))))
                                    .child(icon(
                                        glyph(ch.book),
                                        15.,
                                        if selected { color } else { muted(p) },
                                    ))
                                    .child(
                                        text(ch.title.clone(), 13.5, color)
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .when(selected, |d| {
                                                d.font_weight(FontWeight::SEMIBOLD)
                                            }),
                                    )
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(g) = s
                                            .guide
                                            .as_mut()
                                            .filter(|g| g.matches.get(at) == Some(&i))
                                        {
                                            g.select(at);
                                            cx.notify();
                                        }
                                    })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.nav)
        .size_full();
        div().relative().flex_1().min_h_0().child(list).child(
            div()
                .absolute()
                .inset_0()
                .child(Scrollbar::vertical(&self.nav)),
        )
    }

    fn copy_button(&self, index: usize, p: Palette, cx: &Context<Studio>) -> Stateful<Div> {
        let copied = self.copied == Some(index);
        let caption = if copied {
            "已复制"
        } else if index == 0 {
            "复制本节"
        } else {
            "复制代码"
        };
        link(("guide-copy", index), caption, p)
            .child(icon(
                if copied { Icon::Check } else { Icon::Copy },
                14.,
                if copied { teal(p) } else { brand(p) },
            ))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |s, _, _, cx| {
                if let Some(g) = s.guide.as_mut() {
                    g.copy(index, cx)
                }
            }))
    }

    fn paragraph(&self, i: usize, part: &Paragraph, p: Palette, cx: &Context<Studio>) -> Div {
        let label = &part.label;
        let words = div()
            .min_w_0()
            .text_color(rgb(ink(p)))
            .text_size(px(14.5))
            .line_height(px(24.))
            .child(self.marked(&part.text, p));
        if part.code {
            return col()
                .w_full()
                .px(px(14.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(tint(p.muted, 17))
                .child(
                    row()
                        .child(bold(label.clone(), 11., muted(p)))
                        .child(gap())
                        .child(self.copy_button(i + 1, p, cx)),
                )
                .child(
                    words
                        .font_family("Consolas")
                        .text_size(px(13.5))
                        .line_height(px(21.)),
                );
        }
        if label.is_empty() {
            return words;
        }
        if label == "•" || label.parse::<u16>().is_ok() {
            let marker = if label == "•" {
                row()
                    .w(px(15.))
                    .h(px(24.))
                    .justify_center()
                    .child(dot(teal(p)))
            } else {
                row()
                    .size(px(24.))
                    .rounded_full()
                    .justify_center()
                    .bg(tint(brand(p), 25))
                    .child(bold(label.clone(), 12.5, brand(p)))
            };
            return row()
                .items_start()
                .w_full()
                .gap(px(10.))
                .child(marker.flex_shrink_0())
                .child(words.flex_1());
        }
        col()
            .w_full()
            .gap(px(3.))
            .border_t_1()
            .border_color(rgb(line(p)))
            .pt(px(12.))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(rgb(teal(p)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(22.))
                    .child(self.marked(label, p)),
            )
            .child(words)
    }

    fn article(&self, small: bool, p: Palette, cx: &Context<Studio>) -> Div {
        let Some(ch) = self.current() else {
            return blank(
                Icon::TextSearch,
                "没有找到相关章节",
                crate::coach::language::hint(self.page),
                p,
            );
        };
        let pad = if small { 17. } else { 26. };
        let topic =
            crate::coach::language::topic(&self.query).filter(|t| t.reference().0 == ch.title);
        let header = row()
            .gap(px(7.))
            .px(px(pad))
            .flex_shrink_0()
            .h(px(if small { 45. } else { 53. }))
            .child(icon(glyph(ch.book), 16., teal(p)))
            .child(bold(ch.book.label(), 13., teal(p)))
            .child(gap())
            .when_some(topic.filter(|_| self.suggest), |d, topic| {
                d.child(
                    link("guide-action", "查看对应操作", p).on_click(cx.listener(
                        move |s, _, w, cx| {
                            if s.busy.is_none() && s.editor.is_none() && s.files.is_none() {
                                s.close_guide(w, cx);
                                s.coach_question(topic, w, cx);
                            }
                        },
                    )),
                )
            })
            .child(self.copy_button(0, p, cx));
        let body = col()
            .px(px(pad))
            .pb(px(28.))
            .gap(px(if small { 14. } else { 17. }))
            .child(
                div()
                    .text_size(px(if small { 20. } else { 24. }))
                    .line_height(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(ink(p)))
                    .child(self.marked(&ch.title, p)),
            )
            .when_some(topic, |d, topic| {
                d.child(
                    text(topic.reference().1, 14., teal(p))
                        .line_height(px(22.))
                        .flex_shrink_0(),
                )
            })
            .children(
                ch.body
                    .iter()
                    .enumerate()
                    .map(|(i, part)| self.paragraph(i, part, p, cx).flex_shrink_0()),
            );
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(scroll("guide-reader", &self.reader, body))
    }

    pub(crate) fn render(
        &self,
        w: &Window,
        p: Palette,
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Div {
        let size = w.viewport_size();
        let width = (f32::from(size.width) - 44.).min(1000.);
        let height = (f32::from(size.height) - 42.).min(740.);
        let small = width < 825. || height < 580.;
        let left = if width < 825. { 207. } else { 264. };
        let n = self.matches.len();
        let title = if self.words.is_empty() {
            "全部章节"
        } else {
            "搜索结果"
        };
        let count = if n == 0 {
            "0".to_owned()
        } else {
            format!("{}  /  {n}", self.active + 1)
        };
        let top = row()
            .gap(px(12.))
            .px(px(16.))
            .flex_shrink_0()
            .h(px(if small { 62. } else { 74. }))
            .border_b_1()
            .border_color(rgb(line(p)))
            .child(
                row()
                    .w(px(left - 28.))
                    .gap(px(10.))
                    .child(tag_icon(Icon::BookOpenText, brand(p), 34.))
                    .child(bold("使用指南", 18., ink(p))),
            )
            .child(
                div().flex_1().min_w_0().child(
                    search_field(p, &self.input)
                        .cleanable(true)
                        .aria_label("在指南中搜索")
                        .h(px(38.))
                        .text_size(px(14.)),
                ),
            )
            .child(
                mini("close-guide", Icon::X, "关闭使用指南  ·  Esc", p)
                    .map(|b| studio.orb_exclusion(b.relative()))
                    .on_click(cx.listener(|s, _, w, cx| s.close_guide(w, cx))),
            );
        let content = row()
            .flex_1()
            .items_stretch()
            .min_h_0()
            .overflow_hidden()
            .child(
                col()
                    .w(px(left))
                    .pt(px(if small { 10. } else { 15. }))
                    .pb(px(7.))
                    .gap(px(9.))
                    .bg(tint(p.muted, 9))
                    .border_r_1()
                    .border_color(rgb(line(p)))
                    .child(
                        row()
                            .px(px(19.))
                            .child(bold(title, 12.5, muted(p)))
                            .child(gap())
                            .child(tiny(count, p)),
                    )
                    .when(n > 0, |d| d.child(self.navigation(p, cx))),
            )
            .child(self.article(small, p, cx));
        let footer = row()
            .flex_shrink_0()
            .px(px(18.))
            // A full button height leaves a clear spot between the shortcuts
            // and the chapter links, even at fractional desktop scaling.
            .h(px(52.))
            .gap(px(10.))
            .border_t_1()
            .border_color(rgb(line(p)))
            .child(studio.orb_exclusion(
                tiny("↑ ↓  切换章节     PgUp  PgDn  翻页     Ctrl + F  搜索", p).relative(),
            ))
            .child(gap())
            .when(n <= 1, |d| {
                d.child(
                    studio
                        .orb_exclusion(link("guide-reset", "返回全部章节", p).relative())
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Some(g) = s.guide.as_ref() {
                                g.input.update(cx, |t, cx| {
                                    t.set_value("", w, cx);
                                    t.focus(w, cx)
                                });
                            }
                        })),
                )
            })
            .when(n > 1, |d| {
                d.children(
                    [
                        ("guide-back", "上一节", false),
                        ("guide-next", "下一节", true),
                    ]
                    .map(|(id, label, next)| {
                        studio
                            .orb_exclusion(link(id, label, p).relative())
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(g) = s.guide.as_mut() {
                                    g.step(!next);
                                    cx.notify();
                                }
                            }))
                    }),
                )
            });
        let panel = document_sheet(p)
            .id("guide-sheet")
            .role(Role::Dialog)
            .aria_label("离线使用指南")
            .w(px(width))
            .h(px(height))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(top)
            .child(studio.orb_exclusion(content.relative()))
            .child(footer);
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
                    s.close_guide(w, cx);
                    cx.stop_propagation();
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(panel)
    }
}
