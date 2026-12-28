use super::*;
pub(crate) mod tutorial;

pub(crate) const SAMPLE_SOURCE: &str = "模拟数据 · 虚构记录";

/// Old versions generated a complete question as the project's description.
/// Do not infer this from a project name, a question mark or a bookmark alone.
pub(crate) fn project_notes(description: &str) -> &str {
    if description
        .trim()
        .ends_with("？ 练习使用模拟数据，可以自由修改。")
    {
        SAMPLE_SOURCE
    } else {
        description
    }
}

/// The list and the overview use a single caption, independent of the
/// project's saved lesson progress. All other project notes stay editable.
pub(crate) fn project_caption(description: &str, reference: bool) -> String {
    let description = project_notes(description).trim();
    if description == SAMPLE_SOURCE {
        return SAMPLE_SOURCE.to_owned();
    }
    let generated = description.starts_with("教学模拟数据，由 TextFlow 生成。");
    let details = if generated {
        description.split_once('\n').map_or("", |(_, text)| text)
    } else {
        description
    };
    let short = details
        .trim()
        .trim_start_matches("目标：")
        .split("处理流程：")
        .next()
        .unwrap_or_default()
        .trim();
    if reference || generated {
        if short.is_empty() {
            return SAMPLE_SOURCE.to_owned();
        }
        return format!("{SAMPLE_SOURCE} · {short}");
    }
    short.to_owned()
}

impl Studio {
    pub fn overview(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(project) = self.project() else {
            return self.projects(p, cx);
        };
        let narrow = self.panel_width < 810.;
        let gutter = if narrow { 18. } else { 26. };
        // Use less vertical whitespace on laptop screens, keeping the plot,
        // text sizes and interaction targets intact. Shorter views scroll.
        let density = ((866. - self.height) / 100.).clamp(0., 1.);
        let cover_pad = if narrow { 18. } else { 24. };
        let graph = self.ws.workflow();
        let sets = project
            .dictionary_set
            .collections
            .values()
            .flat_map(|c| &c.tables)
            .filter(|t| t.enabled)
            .count();
        let metrics = [
            (
                Page::Corpus,
                Icon::Files,
                "语料文档",
                self.ws.corpus.len(),
                brand(p),
            ),
            (
                Page::Dictionary,
                Icon::BookOpen,
                "已启用词表",
                sets,
                teal(p),
            ),
            (
                Page::Workflow,
                Icon::Workflow,
                "流程节点",
                graph.map_or(0, |g| g.nodes.len()),
                if p.dark { 0xaba0ff } else { 0x7057c7 },
            ),
            (
                Page::History,
                Icon::FileClock,
                "运行次数",
                project.run_history.len(),
                p.amber,
            ),
        ];
        let sample = tutorial::project(project).is_some()
            || field(&project.settings["sample_project"], "license_note")
                .starts_with("教学模拟数据");
        let description = project_caption(&project.description, sample);
        let intro = if description.is_empty() {
            "暂无项目备注"
        } else {
            &description
        };
        let name = project.name.clone();
        let cover = col()
            .relative()
            .rounded(px(17.))
            .overflow_hidden()
            .flex_shrink_0()
            .bg(if p.dark {
                gradient(0x202f46, 0x193d4b, 102.)
            } else {
                gradient(0xf1f6ff, 0xd4eefb, 104.)
            })
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(relative(if narrow { 0.29 } else { 0.34 }))
                    .child(stream(p.dark)),
            )
            .child(
                col()
                    .px(px(cover_pad))
                    .py(px((cover_pad - density * 9.).max(12.)))
                    .gap(px(8. - 3. * density))
                    .w(relative(if narrow { 0.72 } else { 0.67 }))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(icon(Icon::FolderOpen, 15., brand(p)))
                            .child(bold("当前项目", 12.5, brand(p)))
                            .child(text(" / ", 12., muted(p)))
                            .child(tiny(
                                format!("更新于 {}", timestamp(&project.updated_at)),
                                p,
                            )),
                    )
                    .child(
                        bold(name.clone(), if narrow { 22. } else { 26. }, ink(p))
                            .line_height(px(36.))
                            .truncate()
                            .id("cover-title")
                            .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                    )
                    .child(
                        text(clip(intro, if narrow { 56 } else { 70 }), 13.5, muted(p))
                            .line_height(px(21.))
                            .max_h(px(43.))
                            .overflow_hidden(),
                    ),
            )
            .child(
                div().absolute().right(px(15.)).top(px(14.)).child(
                    tool("project-brief", Icon::ArrowUpRight, "项目详情", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.project_info(w, cx))),
                ),
            );
        let cover = self.orb_region(cover, "overview-cover");
        let metrics = row()
            .w_full()
            .h(px(
                ((if narrow { 70. } else { 82. }) - 18. * density).max(62.)
            ))
            .flex_shrink_0()
            .children(metrics.into_iter().enumerate().map(
                |(i, (dest, glyph, label, n, color))| {
                    row()
                        .flex_1()
                        .gap(px(if narrow { 4. } else { 12. }))
                        .when(i > 0, |d| {
                            d.child(div().w(px(1.)).h(px(36.)).bg(rgb(line(p))))
                        })
                        .child(
                            tap(("metric", i))
                                .map(|d| {
                                    self.orb_mark(
                                        d.relative(),
                                        crate::coach::Subject::Metric(dest, n),
                                    )
                                })
                                .flex_1()
                                .gap(px(if narrow { 7. } else { 12. }))
                                .p(px(8.))
                                .rounded(px(12.))
                                .hover(move |s| s.bg(rgb(wash(p))))
                                .aria_label(label)
                                .child(tag_icon(glyph, color, if narrow { 30. } else { 39. }))
                                .child(
                                    col().gap(px(3.)).child(tiny(label, p)).child(
                                        bold(count(n), if narrow { 20. } else { 24. }, ink(p))
                                            .line_height(px(28.))
                                            .truncate(),
                                    ),
                                )
                                .on_click(cx.listener(move |s, _, w, cx| s.go(dest, w, cx))),
                        )
                },
            ));
        let year_counts = self.ws.corpus.years();
        let freq = rows(&project.results["frequency_table"]);
        let (rank_label, rank_data) = if !freq.is_empty() {
            (
                "高频词",
                freq.iter()
                    .take(5)
                    .map(|r| (string(&r["term"]), r["tf"].as_u64().unwrap_or(0) as usize))
                    .collect(),
            )
        } else {
            let (column, top) = self.ws.corpus.top_sources();
            let label = match column {
                "source" => "主要来源",
                "institution" => "主要机构",
                _ => "语料来源",
            };
            (label, top.to_vec())
        };
        let sparse = freq.is_empty() && rank_data.len() < 2;
        let chart = if !year_counts.is_empty() {
            self.year_card(year_counts, p, cx)
        } else if !sparse {
            self.coverage(p, cx)
        } else {
            self.sources_card(p, cx)
        };
        let rank_dest = if freq.is_empty() {
            Page::Corpus
        } else {
            Page::Results
        };
        let rank = if sparse {
            self.coverage(p, cx).flex_1()
        } else {
            paper(p)
                .flex_1()
                .h_full()
                .p(px(17.))
                .gap(px(9.))
                .child(
                    row().child(heading(rank_label, p)).child(gap()).child(
                        mini("rank-more", Icon::ArrowUpRight, "查看列表", p)
                            .on_click(cx.listener(move |s, _, w, cx| s.go(rank_dest, w, cx))),
                    ),
                )
                .child(self.rank_list(&rank_data, rank_dest, p, cx))
                .map(|d| {
                    self.orb_mark(
                        d.relative(),
                        crate::coach::Subject::Ranking(rank_dest, rank_label),
                    )
                })
        };
        let mut body = col()
            .px(px(gutter))
            .py(px((gutter - 10. * density).max(12.)))
            .gap(px(12. - 4. * density))
            .child(cover)
            .child(self.orb_region(metrics.relative(), "overview-metrics"));
        if self.ws.corpus.is_empty() {
            body = body.child(
                paper(p)
                    .items_center()
                    .pb(px(20.))
                    .child(blank(
                        Icon::FileUp,
                        "暂无语料",
                        "支持 TXT、CSV、Excel 和 JSON 文件，可拖入或粘贴文件。",
                        p,
                    ))
                    .child(
                        button("add-corpus", Icon::FileUp, "选择文件", true, cx)
                            .on_click(cx.listener(|s, _, w, cx| s.pick_corpus(w, cx))),
                    ),
            );
        } else {
            body = body.child(
                row()
                    .w_full()
                    .h(px(253.))
                    .flex_shrink_0()
                    .gap(px(15.))
                    .child(chart.w(relative(0.565)))
                    .child(rank),
            );
        }
        body = body.child(self.orb_region(
            self.workflow_strip(p, density, cx).relative(),
            "overview-workflow",
        ));
        if let Some(r) = project.latest() {
            body = body.child(
                tap("last-run")
                    .w_full()
                    .h(px(56. - 12. * density))
                    .gap(px(12.))
                    .rounded(px(12.))
                    .px(px(14.))
                    .bg(rgb(wash(p)))
                    .hover(move |s| s.bg(tint(brand(p), 21)))
                    .child(icon(Icon::Clock3, 17., muted(p)))
                    .child(bold("最近运行", 13., ink(p)))
                    .child(tiny(timestamp(field(r, "ended_at")), p))
                    .child(gap())
                    .child(badge(results::status(field(r, "status")), teal(p)))
                    .child(icon(Icon::ChevronRight, 15., p.muted))
                    .on_click(cx.listener(|s, _, w, cx| s.go(Page::History, w, cx))),
            );
        } else if !self.ws.corpus.is_empty() && graph.is_some() {
            body = body.child(
                tap("preview-first-run")
                    .w_full()
                    .flex_shrink_0()
                    .h(px(56. - 12. * density))
                    .gap(px(10.))
                    .rounded(px(12.))
                    .px(px(14.))
                    .bg(rgb(wash(p)))
                    .aria_label("运行前检查输入与执行计划")
                    .hover(move |s| s.bg(tint(brand(p), 21)))
                    .child(icon(Icon::ListChecks, 18., brand(p)))
                    .child(bold("尚无运行记录", 13., ink(p)))
                    .child(gap())
                    .child(bold("检查流程", 13., brand(p)))
                    .child(icon(Icon::ArrowRight, 15., brand(p)))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.go(Page::Workflow, w, cx);
                        s.check_graph(true, w, cx);
                    })),
            );
        }
        #[cfg(feature = "capture")]
        let body = body.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("overview-sections", &bounds, cx)
        });
        scroll("overview", &self.scroll, body)
    }

    fn year_card(&self, years: &[(String, usize)], p: Palette, cx: &Context<Self>) -> Div {
        let capacity = if self.panel_width < 800. { 9 } else { 14 };
        let view = &years[years.len().saturating_sub(capacity)..];
        let ceiling = view.iter().map(|i| i.1).max().unwrap_or(1).max(1) as f32;
        let n = view.len();
        let label = if years.len() > n {
            format!("近 {n} 个年份")
        } else {
            "文档数".to_owned()
        };
        let bars =
            row()
                .w_full()
                .items_end()
                .flex_1()
                .gap(px(3.))
                .children(view.iter().enumerate().map(|(i, (year, v))| {
                    let y = year.clone();
                    let tip = format!("{year} 年 · {v} 篇");
                    let h = (*v as f32 / ceiling * 115.).max(3.);
                    let skip = if self.panel_width < 800. && n > 6 || n > 11 {
                        2
                    } else {
                        1
                    };
                    tap(("year", i))
                        .when(self.orb_inspecting(), |d| {
                            self.orb_mark(
                                d.relative(),
                                crate::coach::Subject::Year(year.clone(), *v),
                            )
                        })
                        .aria_label(tip.clone())
                        .flex_1()
                        .h_full()
                        .flex_col()
                        .justify_end()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(5.))
                        .hover(move |s| s.bg(tint(brand(p), 13)))
                        .child(text(count(*v), 11., muted(p)).truncate())
                        .child(
                            div()
                                .h(px(h))
                                .w(relative(0.69))
                                .max_w(px(42.))
                                .rounded_t(px(5.))
                                .rounded_b(px(2.))
                                .bg(if *v as f32 == ceiling {
                                    gradient(0x1c90fb, 0x225dda, 180.)
                                } else if p.dark {
                                    gradient(0x61c4fe, 0x3f6ab3, 180.)
                                } else {
                                    gradient(0x71b8fb, 0x96c5ff, 180.)
                                }),
                        )
                        .child(
                            text(
                                if i % skip == 0 {
                                    year.clone()
                                } else {
                                    " ".into()
                                },
                                11.,
                                muted(p),
                            )
                            .line_height(px(18.)),
                        )
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Ok(year) = y.parse() {
                                s.jump_to_scope(corpus::Scope::Year(year), w, cx)
                            }
                        }))
                }));
        paper(p)
            .h_full()
            .p(px(17.))
            .gap(px(9.))
            .child(
                row()
                    .child(heading("年度分布", p))
                    .child(gap())
                    .child(tiny(label, p))
                    .child(
                        mini("year-more", Icon::ArrowUpRight, "查看语料", p)
                            .on_click(cx.listener(|s, _, w, cx| s.go(Page::Corpus, w, cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .relative()
                    .child(
                        col()
                            .absolute()
                            .inset_0()
                            .pb(px(24.))
                            .pt(px(15.))
                            .justify_between()
                            .children((0..4).map(|_| div().h(px(1.)).w_full().bg(rgb(line(p))))),
                    )
                    .child(bars.size_full()),
            )
    }

    fn coverage(&self, p: Palette, cx: &Context<Self>) -> Div {
        let docs = &self.ws.corpus;
        let total = docs.len().max(1);
        paper(p)
            .on_children_prepainted(|_bounds, _, _cx| {
                #[cfg(feature = "capture")]
                gpui_liquid_glass::capture::record("coverage", &_bounds, _cx)
            })
            .h_full()
            .p(px(17.))
            .gap(px(7.))
            .child(
                row()
                    .child(heading("字段完整度", p))
                    .child(gap())
                    .child(tiny("点行核对缺失", p)),
            )
            .children(docs.missing().iter().enumerate().map(|(i, &(key, n))| {
                let label = corpus::field_label(key);
                let share = (total - n) as f32 / total as f32;
                let detail = if n > 0 {
                    format!("缺 {} 篇", count(n))
                } else {
                    "齐全".to_string()
                };
                let hint = if key == "year" {
                    "缺失或无效"
                } else {
                    "缺失"
                };
                let name = format!("{label}   ·   {n} 篇{hint}，共 {total} 篇");
                tap(("coverage", i))
                    .flex_1()
                    .rounded(px(6.))
                    .gap(px(8.))
                    .aria_label(name.clone())
                    .child(text(label, 13., ink(p)).w(px(32.)))
                    .child(
                        div()
                            .flex_1()
                            .rounded_full()
                            .h(px(5.))
                            .bg(rgb(wash(p)))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(relative(share))
                                    .bg(rgb(teal(p))),
                            ),
                    )
                    .child(
                        row()
                            .w(px(78.))
                            .justify_end()
                            .gap(px(3.))
                            .child(text(detail, 12., if n > 0 { brand(p) } else { muted(p) }))
                            .when(n > 0, |d| d.child(icon(Icon::ChevronRight, 12., brand(p)))),
                    )
                    .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
                    .when(n > 0, |d| {
                        d.hover(move |s| s.bg(rgb(wash(p)))).on_click(cx.listener(
                            move |s, _, w, cx| s.jump_to_scope(corpus::Scope::Missing(key), w, cx),
                        ))
                    })
                    .when(n == 0, |d| d.cursor_default())
            }))
    }

    fn sources_card(&self, p: Palette, cx: &Context<Self>) -> Div {
        let sources = self
            .project()
            .map(|p| &p.source_files[..])
            .unwrap_or_default();
        if sources.len() <= 1
            && let Some(first) = self.ws.corpus.first()
        {
            let title = field(first, "title").trim();
            let snippet = clip(
                field(first, "raw_text"),
                if self.panel_width < 810. { 68 } else { 122 },
            );
            let sample = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
            let from = sources
                .first()
                .map(|s| field(s, "name"))
                .filter(|s| !s.is_empty());
            return paper(p)
                .h_full()
                .p(px(17.))
                .gap(px(12.))
                .child(row().child(heading("正文预览", p)).child(gap()).child(tiny(
                    format!("第 1 篇   /   {} 篇", count(self.ws.corpus.len())),
                    p,
                )))
                .child(
                    col()
                        .flex_1()
                        .min_h_0()
                        .gap(px(8.))
                        .rounded(px(10.))
                        .p(px(13.))
                        .bg(rgb(wash(p)))
                        .overflow_hidden()
                        .child(
                            bold(
                                if title.is_empty() {
                                    "未填写标题"
                                } else {
                                    title
                                }
                                .to_owned(),
                                14.,
                                ink(p),
                            )
                            .truncate(),
                        )
                        .child(
                            text(
                                if sample.is_empty() {
                                    "未填写正文".to_string()
                                } else {
                                    sample
                                },
                                13.,
                                muted(p),
                            )
                            .line_height(px(20.))
                            .max_h(px(81.))
                            .overflow_hidden(),
                        ),
                )
                .child(
                    row()
                        .gap(px(6.))
                        .child(icon(Icon::FileText, 15., teal(p)))
                        .child(
                            tiny(from.unwrap_or("项目文档").to_string(), p)
                                .flex_1()
                                .truncate(),
                        )
                        .child(
                            link("open-corpus", "查看语料", p)
                                .child(icon(Icon::ArrowRight, 14., brand(p)))
                                .on_click(cx.listener(|s, _, w, cx| {
                                    s.jump_to_scope(corpus::Scope::All, w, cx)
                                })),
                        ),
                );
        }
        let items = sources.iter().take(4).map(|s| {
            row()
                .h(px(30.))
                .gap(px(9.))
                .child(icon(Icon::FileText, 16., teal(p)))
                .child(
                    text(field(s, "name").to_owned(), 13., ink(p))
                        .flex_1()
                        .truncate(),
                )
                .child(tiny(format!("{} 篇", s["row_count"]), p))
        });
        paper(p)
            .h_full()
            .p(px(17.))
            .gap(px(9.))
            .child(row().child(heading("来源文件", p)).child(gap()).child(
                mini("sources-more", Icon::ArrowUpRight, "查看语料", p).on_click(
                    cx.listener(|s, _, w, cx| s.jump_to_scope(corpus::Scope::All, w, cx)),
                ),
            ))
            .children(items)
            .when(sources.is_empty(), |d| {
                d.child(tiny("项目中的文档由手动录入或项目模板提供", p))
            })
    }

    fn rank_list(
        &self,
        items: &[(String, usize)],
        page: Page,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        use gpui_liquid_glass::components::{RankedItem, ranked_bars};
        let bars = items.iter().map(|(label, n)| {
            RankedItem::new(label.clone(), label.clone(), *n as u64, label.clone())
        });
        ranked_bars(
            "top-terms",
            p,
            teal(p),
            bars,
            cx.listener(move |s, label: &String, w, cx| {
                if page == Page::Results {
                    s.analysis.key = "frequency_table".into();
                    s.analysis.full = None;
                }
                if page == Page::Corpus {
                    let (key, _) = s.ws.corpus.top_sources();
                    s.jump_to_scope(corpus::Scope::Exact(key, label.clone()), w, cx);
                    return;
                }
                s.go(page, w, cx);
                s.search
                    .update(cx, |input, cx| input.set_value(label.clone(), w, cx));
            }),
        )
    }

    fn workflow_strip(&self, p: Palette, density: f32, cx: &Context<Self>) -> Div {
        let mut stages = [0usize; 4];
        if let Some(g) = self.ws.workflow() {
            for n in &g.nodes {
                let k = match self
                    .ws
                    .definition(&n.node_type)
                    .map(|d| d.category.as_str())
                {
                    Some("input") => 0,
                    Some("analysis") => 2,
                    Some("output" | "export") => 3,
                    _ => 1,
                };
                stages[k] += 1;
            }
        }
        let stages_ui = [
            ("输入", Icon::Database, teal(p)),
            ("预处理", Icon::SlidersHorizontal, brand(p)),
            ("分析", Icon::ChartColumn, p.card[3]),
            ("输出", Icon::FileDown, p.amber),
        ];
        paper(p)
            .flex_shrink_0()
            .px(px(17.))
            .py(px(17. - 6. * density))
            .gap(px(12. - 4. * density))
            .child(
                row().child(heading("当前工作流", p)).child(gap()).child(
                    link("edit-flow", "编辑流程", p)
                        .child(icon(Icon::ArrowRight, 14., brand(p)))
                        .on_click(cx.listener(|s, _, w, cx| s.go(Page::Workflow, w, cx))),
                ),
            )
            .child(
                row()
                    .gap(px(6.))
                    .children(stages_ui.into_iter().enumerate().map(|(i, (s, g, c))| {
                        row()
                            .flex_1()
                            .gap(px(6.))
                            .child(
                                row()
                                    .flex_1()
                                    .gap(px(8.))
                                    .bg(rgb(wash(p)))
                                    .p(px(10.))
                                    .rounded(px(9.))
                                    .child(icon(g, 17., c))
                                    .child(text(s, 13., ink(p)))
                                    .child(gap())
                                    .child(bold(stages[i].to_string(), 13., muted(p))),
                            )
                            .when(i < 3, |d| d.child(icon(Icon::ChevronRight, 13., p.faint)))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{SAMPLE_SOURCE, project_caption, project_notes};

    #[test]
    fn old_project_questions_become_a_source_notice_in_both_places() {
        let old = "大家在谈论哪些出行问题？ 练习使用模拟数据，可以自由修改。";
        assert_eq!(project_notes(old), SAMPLE_SOURCE);
        assert_eq!(project_caption(old, false), SAMPLE_SOURCE);
        assert_eq!(project_caption(SAMPLE_SOURCE, true), SAMPLE_SOURCE);
        let user = "我的问题是哪些机构在合作？";
        assert_eq!(project_caption(user, false), user);
        assert_eq!(
            project_caption(user, true),
            format!("{SAMPLE_SOURCE} · {user}")
        );
    }

    #[test]
    fn reference_projects_keep_provenance_and_their_research_summary() {
        let full = "教学模拟数据，由 TextFlow 生成。仅供演示。\n目标：稀土趋势报告。处理流程：先导入文档。";
        assert_eq!(
            project_caption(full, true),
            format!("{SAMPLE_SOURCE} · 稀土趋势报告。")
        );
        assert_eq!(project_caption("", true), SAMPLE_SOURCE);
        assert_eq!(project_caption("", false), "");
    }
}
