//! All entry points share one small surface. The onboarding track uses the
//! same ball, chooser and dispatch as a suggestion from a day-to-day question.
use super::{
    answers::{self, Answer},
    orb::Card,
    *,
};
use gpui_liquid_glass::{
    ActionButton, ButtonStyle, ListRow, ProgressView, surfaces::elevated_lens,
};
use overview::tutorial::probe;

impl Studio {
    #[cfg(feature = "capture")]
    pub(crate) fn coach_instruction(&self) -> String {
        self.coach_details().1
    }

    fn coach_details(&self) -> (String, String, String, bool) {
        let mut details = if let Some(goal) = &self.coach.goal {
            (
                goal.title(self),
                goal.how(self),
                goal.action_label(self).to_owned(),
                false,
            )
        } else if let Some(book) = &self.coach.book {
            let stage = book.stage();
            let done = stage == Stage::Complete;
            let ready = book.ready(self);
            let label = match stage {
                Stage::Complete => "完成",
                _ if ready => "下一步",
                Stage::Export => "导出四种格式",
                Stage::Personal(step) => step.action_label(),
                _ => "帮我做",
            };
            let detail = if ready
                && !done
                && !matches!(
                    stage,
                    Stage::Personal(personal::Step::Inspect | personal::Step::Evidence)
                ) {
                let next = book.step(book.index + 1).title();
                stage
                    .finding(self, book.course)
                    .unwrap_or_else(|| format!("已完成。下一步是「{next}」。"))
            } else {
                stage.how(self, book.course)
            };
            let detail = if !ready && stage.page() != self.page {
                let note = if stage == Stage::Graph(Step::Tune) {
                    readout::current_evidence(self, book.course).unwrap_or_default()
                } else {
                    String::new()
                };
                format!("{note}打开「{}」。{}", stage.page().label(), detail)
            } else {
                detail
            };
            let title = if let Stage::Workshop(route, index) = stage {
                route.steps()[index].action(self).title()
            } else {
                stage.title()
            };
            (title.into(), detail, label.into(), ready)
        } else {
            Default::default()
        };
        if !self.coach.message.is_empty() {
            details.1.clone_from(&self.coach.message)
        }
        details
    }
    fn coach_menu(&self, book: &Bookmark, cx: &Context<Self>) -> Picker<usize> {
        let options = (0..book.len())
            .map(|i| {
                let stage = book.step(i);
                let title = format!("{:02}    {}", i + 1, stage.title());
                if i > book.index {
                    Choice::disabled(title)
                } else {
                    Choice::new(title, i == book.index, i)
                }
            })
            .collect();
        Picker::new(
            "coach-steps",
            format!("{} / {}", book.index + 1, book.len()),
            options,
            cx.listener(|s, i: &usize, w, cx| {
                if !s.coach_can_act() {
                    return;
                }
                if let Some(b) = &mut s.coach.book
                    && *i <= b.index
                {
                    b.index = *i;
                    s.coach.witnessed = false;
                    s.coach.pause();
                    s.coach.message.clear();
                    s.coach_store(cx);
                    s.coach_locate(w, cx);
                }
            }),
        )
        .style(PickerStyle::Caption)
    }

    fn orb_heading(&self, p: Palette, cx: &Context<Self>) -> Div {
        let card = self.coach.orb.card.as_ref();
        let guiding = self.orb_guiding();
        let book = self
            .coach
            .book
            .as_ref()
            .filter(|_| guiding && self.coach.lesson());
        let back = matches!(
            card,
            Some(Card::Describe(_) | Card::Choices(_) | Card::Reply(_))
        );
        let name = match card {
            Some(Card::Describe(_)) => "控件说明",
            Some(Card::Reply(_)) => "本地解答",
            Some(Card::Choices(_)) => "相关操作",
            _ if book.is_some() => "跟着做",
            _ => "操作精灵",
        };
        let mut head = row().w_full().flex_shrink_0().gap(px(4.));
        if back {
            head = head.child(probe(
                "orb-back",
                mini("orb-back", Icon::ArrowLeft, "返回助手", p)
                    .on_click(cx.listener(|s, _, w, cx| s.orb_home(w, cx))),
            ));
        } else {
            head = head.child(icon(
                if book.is_some() {
                    Icon::GraduationCap
                } else {
                    Icon::Sparkles
                },
                17.,
                p.blue,
            ));
        }
        head = head.child(bold(name, 13., if p.glass { p.ink } else { ink(p) }).flex_shrink_0());
        if let Some(b) = book {
            head = head.child(div().w(px(89.)).ml(px(4.)).child(self.coach_menu(b, cx)));
        }
        head = head.child(gap());
        if guiding {
            if self.coach.active_course().is_some() && !self.coach.completed() {
                let playing = self.coach.playing();
                head = head.child(probe(
                    "coach-play",
                    tool(
                        "coach-play",
                        if playing {
                            Icon::Pause
                        } else {
                            Icon::CirclePlay
                        },
                        if playing {
                            "暂停演示"
                        } else {
                            "连续演示"
                        },
                        playing,
                        cx,
                    )
                    .on_click(cx.listener(|s, _, w, cx| {
                        if s.coach.playing {
                            s.coach.pause()
                        } else if s.coach_can_act() && s.coach.lesson() {
                            s.coach.playing = true;
                            s.coach_do(w, cx);
                        }
                        cx.notify();
                    })),
                ));
            }
            if self.coach.goal.is_some() && self.coach.book.is_some() {
                head = head.child(probe(
                    "coach-back",
                    mini("coach-back", Icon::GraduationCap, "返回练习", p)
                        .on_click(cx.listener(|s, _, w, cx| s.coach_resume(w, cx))),
                ));
            }
            head = head.child(probe(
                "orb-ask",
                mini("orb-ask", Icon::Sparkles, "问精灵或查找操作", p)
                    .on_click(cx.listener(|s, _, w, cx| s.orb_home(w, cx))),
            ));
        } else if self.editor.is_some() && !self.chooser_active() {
            head = head.child(probe(
                "orb-fields",
                mini("orb-fields", Icon::TextSearch, "定位字段 · F2", p).on_click(cx.listener(
                    |s, _, w, cx| {
                        s.orb_follow();
                        s.find_fields(w, cx)
                    },
                )),
            ));
        } else if self.editor.is_none() {
            head = head.child(probe(
                "orb-index",
                mini("orb-index", Icon::List, "全部操作和练习 · F2", p).on_click(cx.listener(
                    |s, _, w, cx| {
                        s.orb_follow();
                        s.coach_index(w, cx)
                    },
                )),
            ));
        }
        head.child(probe(
            "coach-hide",
            mini("coach-hide", Icon::X, "收起操作精灵", p)
                .on_click(cx.listener(|s, _, w, cx| s.orb_close(w, cx))),
        ))
    }
    fn orb_copy(&self, title: String, details: String, problem: bool, p: Palette) -> Div {
        let big = title.chars().count() > 19;
        let title = bold(title.clone(), if big { 14.5 } else { 16. }, ink(p)).line_height(px(22.));
        let color = if problem {
            p.minus
        } else {
            if p.dark { 0xd4dce9 } else { 0x3a4d65 }
        };
        let hint = text(details.clone(), 13., color)
            .line_height(px(20.))
            .min_w_0();
        // Fit complete text lines and leave the actions and input fixed.
        let max = match (self.height < 570., self.editor.is_some()) {
            (true, true) => 146.,
            (true, false) => 126.,
            _ => 186.,
        };
        let body = col()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .child(title)
            .child(hint);
        div()
            .relative()
            .w_full()
            .min_h_0()
            .child(
                div()
                    .id("orb-details")
                    .w_full()
                    .max_h(px(max))
                    .overflow_y_scroll()
                    .track_scroll(&self.coach.orb.scroll)
                    .pr(px(4.))
                    .child(body),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.coach.orb.scroll)),
            )
    }
    fn orb_pick_button(&self, cx: &Context<Self>) -> Div {
        probe(
            "orb-pick",
            ActionButton::new(
                "orb-pick",
                "指着问",
                cx.listener(|s, _, w, cx| s.orb_pick(w, cx)),
            )
            .small()
            .style(ButtonStyle::Tinted)
            .icon(Icon::TextSearch),
        )
    }

    fn orb_guide(&self, p: Palette, cx: &Context<Self>) -> Div {
        let (title, details, action, ready) = self.coach_details();
        let blocked = self.busy.is_some() || self.coach.pending.is_some();
        let complete = self.coach.active_stage() == Some(Stage::Complete);
        let mut actions = row().w_full().gap(px(6.)).flex_shrink_0();
        if complete {
            actions = actions
                .child(probe(
                    "coach-more",
                    button("coach-more", Icon::BookOpen, "进阶练习", false, cx)
                        .on_click(cx.listener(|s, _, w, cx| s.more_lessons(w, cx))),
                ))
                .child(probe(
                    "coach-home",
                    button("coach-home", Icon::GraduationCap, "换个练习", false, cx)
                        .on_click(cx.listener(|s, _, w, cx| s.coach_home(w, cx))),
                ))
                .child(gap());
        } else {
            actions = actions
                .child(self.orb_pick_button(cx))
                .child(gap())
                .child(probe(
                    "coach-locate",
                    ActionButton::new(
                        "coach-locate",
                        "带我去",
                        cx.listener(|s, _, w, cx| s.coach_locate(w, cx)),
                    )
                    .small()
                    .icon(Icon::Locate)
                    .style(ButtonStyle::Tinted)
                    .disabled(blocked),
                ));
        }
        let mut main = ActionButton::new(
            "coach-do",
            action,
            cx.listener(|s, _, w, cx| {
                s.coach.pause();
                s.coach_do(w, cx);
            }),
        )
        .small()
        .style(ButtonStyle::Filled)
        .disabled(blocked)
        .busy(self.coach.pending.is_some());
        if !complete {
            main = main.icon(if ready {
                Icon::Check
            } else {
                Icon::WandSparkles
            })
        }
        actions = actions.child(probe("coach-do", main));
        let mut body = col()
            .w_full()
            .gap(px(11.))
            .child(self.orb_copy(title, details, !self.coach.message.is_empty(), p))
            .child(actions);
        if let Some(book) = self.coach.book.as_ref().filter(|_| self.coach.lesson()) {
            body = body.child(
                ProgressView::new(
                    "coach-progress",
                    "练习进度",
                    Some((book.index + usize::from(complete)) as f32 / book.len().max(1) as f32),
                )
                .height(3.)
                .color(p.blue)
                .track(tint(p.blue, 22)),
            );
        }
        body
    }

    fn orb_question(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(input) = &self.coach.orb.input else {
            return div();
        };
        let submit = ActionButton::new(
            "orb-send",
            "提问或查找操作",
            cx.listener(|s, _, w, cx| s.orb_submit(w, cx)),
        )
        .small()
        .style(ButtonStyle::Filled)
        .symbol_only(Icon::ArrowUp);
        row()
            .w_full()
            .gap(px(7.))
            .flex_shrink_0()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(search_field(p, input))
                    .map(|d| {
                        #[cfg(feature = "capture")]
                        let d = d.on_children_prepainted(|bounds, _, cx| {
                            gpui_liquid_glass::capture::record("orb-input", &bounds, cx)
                        });
                        d
                    }),
            )
            .child(probe("orb-send", submit))
    }

    fn orb_contextual(&self, card: &Card, p: Palette, cx: &Context<Self>) -> Div {
        let mut body = col().w_full().min_w_0().gap(px(11.));
        let mut actions = row().w_full().gap(px(6.)).flex_shrink_0();
        let editing = self.editor.is_some();
        let busy = self.busy.is_some();
        let hint=match card{
            Card::Describe(what)=>self.orb_describe(what),
            Card::Reply(answer)=>Some(answer.clone()),
            Card::Home if !editing=>Some(answers::context(self)),
            Card::Choices(options) if options.len()==1=>{
                let g=&options[0];
                Some(Answer{title:g.title(self),body:g.how(self),next:Some(g.clone())})
            }
            Card::Choices(options)=>{
                let mut rows=col().w_full().gap(px(2.));
                for (i,g) in options.iter().enumerate(){
                    let g=g.clone();
                    let tile=ListRow::new(("orb-choice",i),g.title(self)).icon(g.page().glyph(),p.blue)
                        .detail(g.page().label()).on_select(cx.listener(move |s,_,w,cx|s.coach_select(g.clone(),w,cx)));
                    rows=rows.child(probe(format!("orb-choice-{i}"),tile));
                }
                body=body.child(rows);
                None
            }
            _ if editing=>Some(Answer{
                title:self.editor.as_ref().unwrap().form.title.clone(),
                body:"点「指着问」，再选一个字段查看填写说明。也可以用 F2 搜索字段，已填的内容会保留。".into(),next:None,
            }),
            _=>None,
        };
        if let Some(info) = &hint {
            body = body.child(self.orb_copy(info.title.clone(), info.body.clone(), false, p));
        }
        let next = hint.and_then(|a| a.next);
        let home = matches!(card, Card::Home);
        let mut controlled = false;
        if !editing
            && !home
            && let Some(g) = next.clone()
        {
            let locate = g.clone();
            let label = g.action_label(self);
            actions = actions
                .child(self.orb_pick_button(cx))
                .child(gap())
                .child(probe(
                    "orb-locate",
                    ActionButton::new(
                        "orb-locate",
                        "带我去",
                        cx.listener(move |s, _, w, cx| s.orb_start(locate.clone(), false, w, cx)),
                    )
                    .small()
                    .icon(Icon::Locate)
                    .disabled(busy),
                ))
                .child(probe(
                    "orb-do",
                    ActionButton::new(
                        "orb-do",
                        label,
                        cx.listener(move |s, _, w, cx| s.orb_start(g.clone(), true, w, cx)),
                    )
                    .small()
                    .style(ButtonStyle::Filled)
                    .icon(Icon::WandSparkles)
                    .disabled(busy),
                ));
            controlled = true;
        }
        if !controlled {
            actions = actions.child(self.orb_pick_button(cx)).child(gap());
            if editing && !self.chooser_active() {
                let field = match card {
                    Card::Describe(Subject::Field(key)) if !key.starts_with('@') => {
                        Some(key.clone())
                    }
                    _ => None,
                };
                actions = actions.child(probe(
                    "orb-find-field",
                    button(
                        "orb-find-field",
                        Icon::TextSearch,
                        if field.is_some() {
                            "定位此字段"
                        } else {
                            "查找字段"
                        },
                        false,
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.orb_follow();
                        if !field.as_ref().is_some_and(|key| s.coach_field(key, w, cx)) {
                            s.find_fields(w, cx);
                        }
                    })),
                ));
            } else if editing {
                actions = actions.child(tiny("按 Esc 返回候选列表", p));
            } else if let Card::Describe(what @ Subject::Column(_, row)) = card {
                let target = what.clone();
                let label = if row.is_some() {
                    "选中这行"
                } else {
                    "按此列排序"
                };
                actions = actions.child(probe(
                    "orb-column",
                    ActionButton::new(
                        "orb-column",
                        label,
                        cx.listener(move |s, _, w, cx| s.orb_use_column(&target, w, cx)),
                    )
                    .small()
                    .style(ButtonStyle::Filled)
                    .icon(Icon::Locate)
                    .disabled(busy || self.grid.job.is_some()),
                ));
            } else if let Card::Describe(Subject::Year(year, _)) = card
                && let Ok(y) = year.parse()
            {
                actions = actions.child(probe(
                    "orb-year",
                    ActionButton::new(
                        "orb-year",
                        format!("查看 {year} 年"),
                        cx.listener(move |s, _, w, cx| {
                            if s.page == Page::Overview {
                                s.orb_follow();
                                s.jump_to_scope(crate::corpus::Scope::Year(y), w, cx);
                            }
                        }),
                    )
                    .small()
                    .icon(Icon::Files)
                    .style(ButtonStyle::Filled)
                    .disabled(busy),
                ));
            } else if let Card::Describe(
                Subject::Page(page) | Subject::Metric(page, _) | Subject::Ranking(page, _),
            ) = card
            {
                let page = *page;
                actions = actions.child(probe(
                    "orb-open-page",
                    ActionButton::new(
                        "orb-open-page",
                        format!("进入{}", page.label()),
                        cx.listener(move |s, _, w, cx| {
                            s.orb_follow();
                            if page == Page::Models {
                                s.open_models(w, cx)
                            } else {
                                s.go(page, w, cx)
                            }
                        }),
                    )
                    .small()
                    .icon(page.glyph())
                    .style(ButtonStyle::Filled)
                    .disabled(busy),
                ));
            } else if let Card::Describe(
                Subject::Node(id) | Subject::NodeParams(id) | Subject::Ports(id, _),
            ) = card
            {
                let id = id.clone();
                actions = actions.child(probe(
                    "orb-open-node",
                    ActionButton::new(
                        "orb-open-node",
                        "定位并编辑",
                        cx.listener(move |s, _, w, cx| {
                            if s.page == Page::Workflow && s.graph.draft.node(&id).is_some() {
                                s.orb_follow();
                                s.graph.center(&id);
                                s.edit_node(w, cx);
                            }
                        }),
                    )
                    .small()
                    .icon(Icon::Locate)
                    .style(ButtonStyle::Filled)
                    .disabled(busy),
                ));
            } else if let Card::Describe(Subject::Control(id)) = card
                && id.as_str() == "coach-source"
            {
                actions = actions.child(probe(
                    "orb-preview",
                    ActionButton::new(
                        "orb-preview",
                        "打开练习 CSV",
                        cx.listener(|s, _, w, cx| {
                            if let Some(c) = s.coach.import_lesson(s.pid()) {
                                s.orb_follow();
                                s.coach_preview(c, w, cx);
                            }
                        }),
                    )
                    .small()
                    .icon(Icon::FileText)
                    .style(ButtonStyle::Filled)
                    .disabled(busy),
                ));
            } else if self.coach.visible() {
                let label = if self.coach.goal.is_some() {
                    "返回操作"
                } else {
                    "返回练习"
                };
                actions = actions.child(probe(
                    "orb-continue",
                    button("orb-continue", Icon::ArrowLeft, label, false, cx).on_click(
                        cx.listener(|s, _, w, cx| {
                            s.orb_follow();
                            w.focus(&s.focus, cx);
                            cx.notify()
                        }),
                    ),
                ));
            } else if home && let Some(g) = next {
                let label = clip(&g.title(self), 10);
                actions = actions.child(probe(
                    "orb-suggest",
                    ActionButton::new(
                        "orb-suggest",
                        label,
                        cx.listener(move |s, _, w, cx| s.coach_select(g.clone(), w, cx)),
                    )
                    .small()
                    .icon(Icon::ArrowUpRight)
                    .style(ButtonStyle::Tinted)
                    .disabled(busy),
                ));
            } else {
                actions = actions.child(probe(
                    "orb-catalog",
                    button("orb-catalog", Icon::List, "全部操作", false, cx).on_click(cx.listener(
                        |s, _, w, cx| {
                            s.orb_follow();
                            s.coach_index(w, cx)
                        },
                    )),
                ));
            }
        }
        body = body.child(actions);
        if !editing {
            body = body.child(self.orb_question(p, cx));
        }
        body
    }

    pub(super) fn orb_panel(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Option<Div> {
        let guide = self.orb_guiding();
        let card = self.coach.orb.card.as_ref();
        if !guide && card.is_none() {
            return None;
        }
        let pick = matches!(card, Some(Card::Pick));
        let width = (w.viewport_size().width.as_f32() - 30.).clamp(
            1.,
            if pick {
                275.
            } else if self.compact {
                328.
            } else {
                348.
            },
        );
        let height = (self.height - 103.).max(40.);
        let mut wrap = col()
            .relative()
            .w(px(width))
            .max_h(px(height))
            .rounded(p.radius(12., if pick { 24. } else { 22. }))
            .when(!p.glass, |d| {
                d.shadow(p.floating_shadow(true))
                    .bg(rgb(p.sheet))
                    .border_1()
                    .border_color(p.stroke())
            })
            .occlude()
            .id("orb-panel")
            .role(Role::Dialog)
            .aria_label("操作精灵")
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, w, _| w.refresh());
        if p.glass {
            wrap = wrap
                .child(elevated_lens(p, if pick { 1. } else { 0.22 }, 0.91, 3.25))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(if pick { 24. } else { 22. }))
                        .bg(tint(p.sheet, if p.dark { 205 } else { 184 })),
                );
        }
        let content = if pick {
            row()
                .w_full()
                .px(px(13.))
                .h(px(46.))
                .gap(px(8.))
                .child(icon(Icon::Locate, 17., teal(p)))
                .child(bold("点选控件，只解释不执行", 13., ink(p)))
                .child(gap())
                .child(probe(
                    "orb-cancel",
                    mini("orb-cancel", Icon::X, "取消 · Esc", p)
                        .on_click(cx.listener(|s, _, w, cx| s.orb_cancel_pick(w, cx))),
                ))
        } else {
            let body = if let Some(card) = card {
                self.orb_contextual(card, p, cx)
            } else {
                self.orb_guide(p, cx)
            };
            col()
                .w_full()
                .gap(px(7.))
                .px(px(15.))
                .pt(px(10.))
                .pb(px(15.))
                .child(self.orb_heading(p, cx))
                .child(body)
        };
        Some(div().w(px(width)).child(wrap.child(content)))
    }
}
