use super::*;
use textflow_core::concordance::{Concordance, Passage, Spelling, Target};

pub struct Reader {
    pub data: std::sync::Arc<Concordance>,
    pub doc: usize,
    pub occurrence: usize,
    scroll: UniformListScrollHandle,
}
impl Reader {
    fn current(&self) -> &Passage {
        &self.data.documents[self.doc]
    }
    fn offset(&self) -> usize {
        self.current().positions[self.occurrence]
    }
    fn end(&self, at: usize) -> usize {
        self.current().hit_end(at)
    }
    fn word(&self, at: usize) -> &str {
        if self.data.count_unit.is_none() && self.end(at) > at + 1 {
            &self.data.target.term
        } else {
            &self.current().tokens[at]
        }
    }
    fn index_label(&self, at: usize) -> String {
        if self.data.count_unit.is_some() || self.end(at) > at + 1 {
            format!("{}–{}", count(at + 1), count(self.end(at)))
        } else {
            count(at + 1)
        }
    }
    fn window_line(&self, at: usize, p: Palette, cap: usize) -> StyledText {
        let mut text = String::new();
        let mut colors = Vec::new();
        let tokens = &self.current().tokens[at..self.end(at)];
        let (left, right) = if tokens.len() > 64 {
            let a = tokens
                .iter()
                .position(|t| t == &self.data.target.term)
                .unwrap_or(0);
            let b = tokens
                .iter()
                .position(|t| self.data.target.second.as_ref() == Some(t))
                .unwrap_or(0);
            (a.min(b), a.max(b))
        } else {
            (0, 0)
        };
        let mut omitted = false;
        for (i, t) in tokens.iter().enumerate() {
            if tokens.len() > 64 && i.abs_diff(left) > 8 && i.abs_diff(right) > 8 {
                if !omitted {
                    text.push_str(" …");
                }
                omitted = true;
                continue;
            }
            omitted = false;
            if !text.is_empty() {
                text.push_str("    ");
            }
            let first = text.len();
            text.push_str(&clip(t, cap));
            if t == &self.data.target.term {
                colors.push((first..text.len(), style(p, brand(p))));
            } else if self.data.target.second.as_ref() == Some(t) {
                colors.push((first..text.len(), style(p, teal(p))));
            }
        }
        StyledText::new(text).with_highlights(colors)
    }
    fn select(&mut self, i: usize) {
        self.doc = i.min(self.data.documents.len() - 1);
        self.occurrence = 0;
        self.scroll
            .scroll_to_item(self.doc, ScrollStrategy::Nearest);
    }
    fn step(&mut self, next: bool) {
        if next {
            if self.occurrence + 1 < self.current().positions.len() {
                self.occurrence += 1
            } else {
                self.select((self.doc + 1) % self.data.documents.len())
            }
        } else if self.occurrence > 0 {
            self.occurrence -= 1;
        } else {
            self.select(if self.doc == 0 {
                self.data.documents.len() - 1
            } else {
                self.doc - 1
            });
            self.occurrence = self.current().positions.len() - 1;
        }
    }
    fn context(&self, radius: usize) -> (&[String], &str, &[String]) {
        let i = self.offset();
        let words = &self.current().tokens;
        let end = self.end(i);
        (
            &words[i.saturating_sub(radius)..i],
            self.word(i),
            &words[end..(end + radius).min(words.len())],
        )
    }
    fn citation(&self) -> String {
        let d = self.current();
        if self.data.count_unit.is_some() {
            let scope = self.data.unit_description();
            let i = self.offset();
            return format!(
                "{}  ·  {}  ·  {}  ·  {}\n{}  ·  {scope}  ·  词序 {}\n{}",
                d.title,
                d.id,
                self.data.run_id.as_deref().unwrap_or("快速统计"),
                self.data.result_key,
                self.data.target.label(),
                self.index_label(i),
                d.tokens[i..self.end(i)].join(" ")
            );
        }
        let (left, word, right) = self.context(8);
        format!(
            "{}  ·  {}  ·  {}  ·  词序 {}\n{} 【{}】 {}",
            d.title,
            d.id,
            self.data.run_id.as_deref().unwrap_or("快速统计"),
            self.index_label(self.offset()),
            left.join(" "),
            word,
            right.join(" ")
        )
    }
}

fn style(p: Palette, color: u32) -> HighlightStyle {
    HighlightStyle {
        color: Some(rgb(color).into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        background_color: Some(tint(color, if p.dark { 38 } else { 26 }).into()),
        ..Default::default()
    }
}
fn wrap_words(words: &[String], n: usize) -> String {
    words
        .iter()
        .map(|w| clip(w, n))
        .collect::<Vec<_>>()
        .join("   ")
}

impl Studio {
    pub fn evidence_target(&self) -> Option<Target> {
        let target = Target::for_row(&self.analysis.key, self.selected()?.as_ref())?;
        if self.analysis.quick.is_none()
            && !self.project()?.latest().is_some_and(|r| {
                let route = r["execution_plan"]["analysis_outputs"][&self.analysis.key]["route"]
                    .as_u64()
                    .unwrap_or(1);
                let key = textflow_core::result_key("filtered_documents", route as usize);
                rows(&r["artifacts"])
                    .iter()
                    .any(|a| a["result_key"] == key && a["kind"] == "table")
            })
        {
            return None;
        }
        Some(target)
    }
    pub fn open_evidence(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_classification() {
            self.show_classification(w, cx);
            return;
        }
        let left = self
            .grid
            .items
            .selected
            .is_some_and(|i| !self.cell(i, "left_count").is_null());
        self.count_context(left, w, cx)
    }
    pub fn count_context(&mut self, left: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.evidence_target() else {
            self.notice
                .attention("选中词项、关键词或共现词对后可查看语境");
            cx.notify();
            return;
        };
        let mut p = json!({"target":target,"result_key":self.analysis.key});
        if target.second.is_some()
            && let Some(i) = self.grid.items.selected
        {
            let column = if self.analysis.comparison.is_some() {
                if left { "left_count" } else { "right_count" }
            } else {
                "cooccurrence_count"
            };
            p["expected_count"] = self.cell(i, column).clone();
        }
        if let Some(meta) = &self.analysis.quick {
            p["input_sha256"] = meta["input_sha256"].clone()
        } else if let Some(run) = self.project().and_then(Project::latest) {
            p["run_id"] = run["run_id"].clone();
            p["result_key"] = self.analysis.comparison.as_ref().map_or_else(
                || Value::from(self.analysis.key.clone()),
                |v| v.meta[if left { "left" } else { "right" }].clone(),
            );
        }
        self.send(Op::Concordance, p, w, cx)
    }
    pub fn receive_evidence(
        &mut self,
        data: std::sync::Arc<Concordance>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Results
            || self.evidence_target().as_ref() != Some(&data.target)
            || self.analysis.quick.is_some() != data.run_id.is_none()
        {
            return;
        }
        if data.documents.is_empty() {
            self.notice.attention(match result_base(&data.result_key) {
                "semantic_keywords" => "正文分词中未找到连续短语。请核对标题、句段分词或替换规则。",
                "keyword_result" => {
                    "未在保留词项中找到连续短语。请检查过滤规则或 YAKE 的标题和关键词字段。"
                }
                _ => "逐篇分词表中没有保留该词项，请检查聚焦、合并或过滤规则",
            });
            cx.notify();
            return;
        }
        self.analysis.evidence = Some(Reader {
            data,
            doc: 0,
            occurrence: 0,
            scroll: Default::default(),
        });
        w.focus(&self.focus, cx);
        reset(&self.inspector);
        cx.notify()
    }
    pub fn close_evidence(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.analysis.evidence = None;
        w.focus(&self.focus, cx);
        cx.notify()
    }
    pub fn copy_evidence(&mut self, cx: &mut Context<Self>) {
        if let Some(reader) = self.analysis.evidence.as_ref() {
            self.copy(reader.citation(), cx)
        }
    }
    pub fn export_evidence(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = &self.analysis.evidence {
            self.send(
                Op::ExportConcordance,
                json!({"handle":view.data.handle}),
                w,
                cx,
            )
        }
    }
    pub(crate) fn evidence_detail(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(reader) = &self.analysis.evidence {
            let doc = reader.current();
            self.show(
                Form::document(
                    if doc.keyword_source.is_empty() {
                        "原始文档"
                    } else {
                        "候选来源"
                    },
                    &doc.title,
                    &doc.id,
                    Item::note(
                        if doc.keyword_source.is_empty() {
                            "正文"
                        } else {
                            doc.source_at(reader.occurrence)
                        },
                        doc.original_at(reader.occurrence),
                    ),
                ),
                w,
                cx,
            )
        }
    }
    pub fn evidence_key(
        &mut self,
        key: &str,
        ctrl: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.analysis.evidence.as_mut() else {
            return false;
        };
        match (ctrl, key) {
            (true, "c") => self.copy_evidence(cx),
            (true, "e") | (false, "escape") => self.close_evidence(w, cx),
            (false, "enter") => self.evidence_detail(w, cx),
            (false, "up") => view.select(view.doc.saturating_sub(1)),
            (false, "down") => view.select(view.doc + 1),
            (false, "home") => view.select(0),
            (false, "end") => view.select(view.data.documents.len() - 1),
            (false, "right" | "left") => view.step(key == "right"),
            (true, "f") => {
                self.close_evidence(w, cx);
                self.search.update(cx, |s, cx| s.focus(w, cx))
            }
            _ => return false,
        }
        // Compact paging buttons disappear when the document list fits.
        // Keep the reader's shortcuts alive across the layout change.
        if !ctrl && matches!(key, "up" | "down" | "home" | "end" | "right" | "left") {
            w.focus(&self.focus, cx);
        }
        reset(&self.inspector);
        cx.notify();
        true
    }
    fn evidence_documents(&self, reader: &Reader, p: Palette, cx: &Context<Self>) -> Div {
        let n = reader.data.documents.len();
        let list = uniform_list(
            "evidence-docs",
            n,
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        let view = s.analysis.evidence.as_ref()?;
                        let doc = view.data.documents.get(i)?;
                        let selected = view.doc == i;
                        let title = if doc.keyword_source.is_empty() {
                            clip(&doc.title, 120)
                        } else {
                            format!(
                                "{} · {}",
                                clip(&doc.keyword_source, 30),
                                clip(&doc.title, 90)
                            )
                        };
                        Some(
                            div().w_full().h(px(69.)).pb(px(4.)).child(
                                col()
                                    .id(("concordance-doc", i))
                                    .h_full()
                                    .w_full()
                                    .justify_center()
                                    .px(px(12.))
                                    .rounded(px(10.))
                                    .gap(px(5.))
                                    .cursor_pointer()
                                    .aria_label(title.clone())
                                    .bg(if selected {
                                        tint(brand(p), if p.dark { 42 } else { 22 })
                                    } else {
                                        tint(brand(p), 0)
                                    })
                                    .hover(move |d| d.bg(tint(brand(p), 29)))
                                    .child(
                                        text(title, 13., if selected { brand(p) } else { ink(p) })
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate(),
                                    )
                                    .child(
                                        row()
                                            .gap(px(6.))
                                            .child(tiny(
                                                doc.year.map_or("年份未知".to_owned(), |y| {
                                                    y.to_string()
                                                }),
                                                p,
                                            ))
                                            .child(tiny(clip(&doc.id, 44), p).flex_1())
                                            .child(bold(
                                                format!("{} 次", count(doc.positions.len())),
                                                12.,
                                                if selected { brand(p) } else { teal(p) },
                                            )),
                                    )
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if let Some(view) = &mut s.analysis.evidence {
                                            view.select(i)
                                        }
                                        w.focus(&s.focus, cx);
                                        reset(&s.inspector);
                                        cx.notify()
                                    })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&reader.scroll)
        .size_full();
        col()
            .w(px((self.panel_width * 0.30).clamp(224., 338.)))
            .flex_shrink_0()
            .gap(px(10.))
            .min_h_0()
            .child(
                row()
                    .px(px(10.))
                    .child(bold("命中文档", 13., ink(p)))
                    .child(gap())
                    .child(tiny("按命中次数", p)),
            )
            .child(
                div().relative().min_h_0().flex_1().child(list).child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&reader.scroll)),
                ),
            )
    }
    fn hit_lines(&self, reader: &Reader, p: Palette, cx: &Context<Self>) -> Div {
        let doc = reader.current();
        let n = doc.positions.len();
        let first = reader.occurrence.saturating_sub(2).min(n.saturating_sub(5));
        let end = n.min(first + 5);
        let count_label = if n > 5 {
            format!("第 {} 至 {} 处，共 {} 处", first + 1, end, count(n))
        } else {
            "点击一行定位上下文".into()
        };
        col()
            .gap(px(3.))
            .child(
                row()
                    .gap(px(8.))
                    .px(px(3.))
                    .pb(px(4.))
                    .child(bold(
                        if reader.data.count_unit.is_some() {
                            "共现单位"
                        } else if !doc.keyword_source.is_empty() {
                            "本字段命中"
                        } else {
                            "本篇命中"
                        },
                        13.,
                        ink(p),
                    ))
                    .child(tiny(count_label, p)),
            )
            .children((first..end).map(|i| {
                let at = doc.positions[i];
                let before = wrap_words(&doc.tokens[at.saturating_sub(3)..at], 14);
                let stop = reader.end(at);
                let after = wrap_words(&doc.tokens[stop..(stop + 3).min(doc.tokens.len())], 14);
                let word = reader.word(at);
                let color =
                    if reader.data.target.second.is_none() || word == reader.data.target.term {
                        brand(p)
                    } else {
                        teal(p)
                    };
                let selected = i == reader.occurrence;
                if reader.data.count_unit.is_some() {
                    return tap(("window-line", i))
                        .w_full()
                        .h(px(32.))
                        .rounded(px(7.))
                        .px(px(8.))
                        .gap(px(7.))
                        .aria_label(format!("命中窗口 {}", reader.index_label(at)))
                        .bg(tint(brand(p), if selected { 22 } else { 0 }))
                        .hover(move |d| d.bg(tint(brand(p), 29)))
                        .child(tiny(reader.index_label(at), p).w(px(84.)).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(rgb(ink(p)))
                                .truncate()
                                .child(reader.window_line(at, p, 18)),
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(view) = &mut s.analysis.evidence
                                && i < view.current().positions.len()
                            {
                                view.occurrence = i;
                                w.focus(&s.focus, cx);
                                reset(&s.inspector);
                                cx.notify()
                            }
                        }));
                }
                tap(("context-line", i))
                    .w_full()
                    .h(px(31.))
                    .rounded(px(7.))
                    .gap(px(9.))
                    .px(px(8.))
                    .aria_label(format!(
                        "词序 {}，{}",
                        reader.index_label(at),
                        clip(word, 55)
                    ))
                    .bg(tint(color, if selected { 23 } else { 0 }))
                    .hover(move |s| s.bg(tint(color, 28)))
                    .child(
                        tiny(reader.index_label(at), p)
                            .w(px(if stop > at + 1 { 76. } else { 41. }))
                            .flex_shrink_0(),
                    )
                    .child(
                        text(before, 12.5, muted(p))
                            .flex_1()
                            .min_w_0()
                            .text_right()
                            .truncate(),
                    )
                    .child(
                        bold(clip(word, 25), 13., color)
                            .truncate()
                            .text_center()
                            .w(px(94.))
                            .flex_shrink_0(),
                    )
                    .child(text(after, 12.5, muted(p)).flex_1().min_w_0().truncate())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(view) = &mut s.analysis.evidence
                            && i < view.current().positions.len()
                        {
                            view.occurrence = i;
                            w.focus(&s.focus, cx);
                            reset(&s.inspector);
                            cx.notify()
                        }
                    }))
            }))
    }
    pub fn evidence_view(&self, reader: &Reader, p: Palette, cx: &Context<Self>) -> Div {
        let data = &reader.data;
        let doc = reader.current();
        let small = self.panel_width < 727.;
        let compact = self.height < 600.;
        let gap_size = if compact { 9. } else { 16. };
        let (left, word, right) = reader.context(if small { 5 } else { 8 });
        let excerpt = doc.snippet(
            reader.occurrence,
            data.window,
            if small { 142 } else { 310 },
        );
        let explanation = match excerpt.spelling {
            Spelling::Literal => "按字面定位，次数以分词结果为准",
            Spelling::Approximate => "按短语或字面近似定位，位置供参考",
            Spelling::Partial => "仅定位到部分拼写，请核对原文和规则",
            Spelling::Missing => "",
        };
        let found = excerpt.spelling != Spelling::Missing;
        let marks = excerpt
            .highlights
            .into_iter()
            .map(|(span, second)| {
                (
                    span,
                    style(
                        p,
                        if data.count_unit.is_none() || second {
                            teal(p)
                        } else {
                            brand(p)
                        },
                    ),
                )
            })
            .collect::<Vec<_>>();
        let snippet = StyledText::new(excerpt.text).with_highlights(marks);
        let mut near = wrap_words(left, 24);
        let before = if left.is_empty() { "" } else { "    " };
        near.push_str(before);
        let start = near.len();
        near.push_str(&clip(word, 55));
        let end = near.len();
        near.push_str("    ");
        near.push_str(&wrap_words(right, 24));
        let stem = if data.run_id.is_some() {
            "运行快照"
        } else {
            "快速统计"
        };
        let field_hit = !doc.keyword_source.is_empty();
        let subtitle = if field_hit {
            "按单篇入选的实际来源逐字段核对。词序从 1 开始，同一篇可有多个来源。".to_owned()
        } else if data.count_unit.is_some() {
            format!(
                "{} · {}，同一单位内两词同时出现只计一次。{}",
                if data.focused {
                    "聚焦词项"
                } else {
                    "过滤后词项"
                },
                data.unit_description(),
                if data.window.is_some() {
                    "尾部保留短窗口。"
                } else {
                    "长文本显示两词附近片段，导出保留完整词项。"
                }
            )
        } else if data.target.second.is_some() {
            "旧记录没有保存窗口输入。这里列出同篇文档的两词命中，不能逐窗复核。".to_owned()
        } else if result_base(&data.result_key) == "semantic_keywords" {
            "按所属文档的过滤词项查找短语。命中数覆盖整篇文档，可能超过当前句段的词频。".to_owned()
        } else if result_base(&data.result_key) == "keyword_result" {
            "在过滤词项中查找关键词。跨多个词项时显示首尾词序，词序从 1 开始。".to_owned()
        } else {
            "按过滤后的完整词项匹配。词序从 1 开始，原文保留导入时的写法。".to_owned()
        };
        let source = if field_hit {
            format!("   ·   {}", clip(doc.source_at(reader.occurrence), 76))
        } else if doc.source.trim().is_empty() {
            String::new()
        } else {
            format!("   ·   {}", clip(&doc.source, 76))
        };
        let title = row()
            .gap(px(10.))
            .flex_shrink_0()
            .child(tag_icon(Icon::BookOpen, brand(p), 32.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                bold(
                                    if data.count_unit.is_some() {
                                        "共现语境"
                                    } else {
                                        "词项语境"
                                    },
                                    16.,
                                    ink(p),
                                )
                                .flex_shrink_0(),
                            )
                            .child(bold(clip(&data.target.label(), 64), 16., brand(p)).truncate()),
                    )
                    .when(!compact, |d| d.child(tiny(subtitle.clone(), p))),
            )
            .child(
                bold(
                    format!(
                        "{} {}   ·   {} 次",
                        count(data.documents.len()),
                        if field_hit { "个来源" } else { "篇" },
                        count(data.occurrences)
                    ),
                    13.,
                    teal(p),
                )
                .flex_shrink_0(),
            );
        let pager = row()
            .flex_shrink_0()
            .gap(px(7.))
            .child(
                mini(
                    "evidence-doc-up",
                    Icon::ArrowUp,
                    if field_hit {
                        "上一个来源"
                    } else {
                        "上一篇文档"
                    },
                    p,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, w, cx| {
                    s.evidence_key("up", false, w, cx);
                })),
            )
            .child(tiny(
                format!(
                    "{} {} / {}",
                    if field_hit { "来源" } else { "文档" },
                    count(reader.doc + 1),
                    count(data.documents.len())
                ),
                p,
            ))
            .child(
                mini(
                    "evidence-doc-down",
                    Icon::ArrowDown,
                    if field_hit {
                        "下一个来源"
                    } else {
                        "下一篇文档"
                    },
                    p,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, w, cx| {
                    s.evidence_key("down", false, w, cx);
                })),
            );
        let controls = row()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                mini("occurrence-before", Icon::ArrowLeft, "上一处命中  ←", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.evidence_key("left", false, w, cx);
                    })),
            )
            .child(bold(
                format!(
                    "{} / {}",
                    count(reader.occurrence + 1),
                    count(doc.positions.len())
                ),
                13.,
                brand(p),
            ))
            .child(
                mini("occurrence-after", Icon::ArrowRight, "下一处命中  →", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.evidence_key("right", false, w, cx);
                    })),
            );
        let guide = row()
            .gap(px(6.))
            .flex_shrink_0()
            .child(bold(
                if data.count_unit.is_some() {
                    data.unit_description()
                } else {
                    "分词上下文".to_owned()
                },
                13.,
                brand(p),
            ))
            .child(tiny(
                format!("词序 {}", reader.index_label(reader.offset())),
                p,
            ))
            .child(gap())
            .child(controls);
        let text_panel=col().gap(px(gap_size)).pb(px(12.))
            .child(col().gap(px(5.))
            .map(|d| self.orb_region(d.relative(), "reading-full"))
                .child(row().gap(px(7.)).child(heading(clip(&doc.title,160),p).min_w_0().flex_1())
                    .child(link("evidence-full","查看全文",p).guided(self,p).on_click(cx.listener(|s,_,w,cx|s.evidence_detail(w,cx)))))
                .child(tiny(format!("{}   ·   {}{}",clip(&doc.id,60),doc.year.map_or("年份未知".to_owned(),|y|format!("{y} 年")),source),p)))
            .child(col().bg(tint(brand(p),if p.dark{26}else{13})).rounded(px(13.))
                .gap(px(5.)).px(px(15.)).pt(px(9.)).pb(px(16.)).child(guide)
                .map(|d| self.orb_mark(d.relative(),crate::coach::Subject::Reading))
            .map(|d| self.orb_region(d.relative(), "reading-hits"))
                .child(div().w_full().text_color(rgb(ink(p))).text_size(px(15.)).line_height(px(28.))
                   .child(if data.count_unit.is_some(){reader.window_line(reader.offset(),p,55)}else{StyledText::new(near).with_highlights([(start..end,style(p,brand(p)))])})))
            .child(col().gap(px(9.)).px(px(3.))
                .map(|d| self.orb_mark(d.relative(),crate::coach::Subject::Reading))
                .map(|d| self.orb_subregion(d, "reading-original"))
                .child(row().gap(px(8.)).child(dot(teal(p))).child(bold("原文片段",13.,ink(p)))
                    .when(found,|d|d.child(tiny(explanation,p))))
                .when(!found,|d|d.child(text("原文中未逐字找到该词。这里显示开头，请核对规范化、近义词或短语规则。",13.,p.amber).line_height(px(21.))))
                .child(div().w_full().text_color(rgb(ink(p))).text_size(px(14.)).line_height(px(25.)).child(snippet)))
            .when(compact,|d|d.child(text(subtitle,12.,muted(p)).line_height(px(19.))))
            .when(doc.positions.len()>1,|d|d.child(self.hit_lines(reader,p,cx)))
            .child(hairline(p))
            .child(tiny(format!("{stem}   ·   {}",data.run_id.as_deref().unwrap_or("已核对所选文档")),p));
        let right = paper(p)
            .min_h_0()
            .min_w_0()
            .flex_1()
            .p(px(if compact { 12. } else { 19. }))
            .gap(px(9.))
            .when(small, |d| {
                d.child(
                    row()
                        .child(self.orb_region(pager.relative(), "reading-docs"))
                        .child(gap())
                        .child(tiny(stem, p)),
                )
                .child(hairline(p))
            })
            .child(scroll("evidence-text", &self.inspector, text_panel));
        col()
            .flex_1()
            .min_h_0()
            .p(px(if compact { 12. } else { 20. }))
            .gap(px(gap_size))
            .child(self.orb_region(title.relative(), "reading-target"))
            .child(
                row()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .gap(px(14.))
                    .when(!small, |d| {
                        d.child(self.orb_region(
                            self.evidence_documents(reader, p, cx).relative(),
                            "reading-docs",
                        ))
                    })
                    .child(right),
            )
            .when(!compact, |d| {
                d.child(tiny(
                    "↑ ↓ 切换文档    ·    ← → 切换命中    ·    Enter 查看全文    ·    Esc 返回结果",
                    p,
                ))
            })
    }
}
