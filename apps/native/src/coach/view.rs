//! All entry points share one small surface. The onboarding track uses the
//! same ball, chooser and dispatch as a suggestion from a day-to-day question.
use super::{
    answers::{self, Answer},
    orb::Card,
    *,
};
use gpui_liquid_glass::{ActionButton, ButtonStyle, ListRow, ProgressView};
use overview::tutorial::probe;

impl Studio {
    #[cfg(feature = "capture")]
    pub(crate) fn coach_instruction(&self) -> String {
        self.practice_caption()
            .unwrap_or_else(|| self.coach_details().1)
    }

    pub(super) fn coach_details(&self) -> (String, String, String, bool) {
        let mut details = if let Some(goal) = &self.coach.goal {
            let mut explanation = goal.how(self);
            if let Some(topic) = self.coach.question {
                let answer = answers::plain_help(self, topic);
                let requested = topic.on(self);
                if &requested == goal || answer.next.as_ref() == Some(goal) {
                    let title = goal.title(self);
                    explanation = if &requested != goal {
                        format!("先做「{title}」。{}", answer.body)
                    } else if matches!(goal, Goal::Parameter(..) | Goal::Add(_)) {
                        format!("{} {explanation}", answer.body)
                    } else {
                        answer.body
                    };
                }
            }
            (
                goal.title(self),
                explanation,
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
                Stage::Personal(step) => step.available_label(self),
                Stage::Workshop(..) => "下一步",
                _ => "查看提示",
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
                if let Stage::Workshop(route, _) = stage {
                    format!(
                        "先从左侧打开「{}」。{}",
                        stage.page().label(),
                        route.description()
                    )
                } else if self.coach.active_course().is_some() {
                    let why = match stage.page() {
                        Page::Dictionary => "在这里保存需要完整保留的词组。",
                        Page::Workflow if stage == Stage::Graph(Step::Tune) => {
                            "接下来只改一个参数，便于看清它的影响。"
                        }
                        Page::Workflow => "在这里把输入、处理和输出连接起来。",
                        Page::History => "这里保留了每次运行的参数和结果，可以前后对照。",
                        Page::Results if stage == Stage::Export => {
                            "导出会使用当前运行的结果，先核对表名和行数。"
                        }
                        Page::Results => "在这里选中一行，和原文对照。",
                        Page::Corpus => "在这里查看原始材料，再确认哪些文字要参与分析。",
                        _ => "",
                    };
                    format!("{note}先从左侧打开「{}」。{why}", stage.page().label())
                } else {
                    format!("{note}打开「{}」。{}", stage.page().label(), detail)
                }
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
        if let Some(c) = self.coach.active_course()
            && let Some(problem) = self.coach_import_issue(c)
        {
            details.1 = problem.into();
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.form.has_role(FormRole::RunComparison))
            && let Some(note) = self.lesson_comparison()
        {
            details.1 = note;
        }
        if !self.coach.message.is_empty() {
            details.1.clone_from(&self.coach.message);
        }
        details
    }
    pub(super) fn orb_copy(
        &self,
        title: String,
        details: String,
        problem: bool,
        p: Palette,
    ) -> Div {
        self.speech.describe(&title, &details);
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
        let max = if self.intro_column().is_some() {
            166.
        } else if self.page == Page::Results
            && self.height < 620.
            && self.orb_guiding()
            && self.coach.active_course().is_none()
        {
            // Leave a top dock above compact charts and numeric columns.
            // Manual lessons (including the final receipt) need room for
            // the evidence. Let those cards use the usual content limit.
            66.
        } else if self.editor.is_some()
            && (self.coach.orb.focused_field.is_some()
                || matches!(self.coach.orb.card, Some(Card::Describe(Subject::Field(_)))))
            && !self.coach.orb.scope.is_some_and(|s| s.id == "add-node")
        {
            // Reserve a third of the window for field help, including the
            // fixed controls. Grow by one full line at a time so a resize
            // cannot suddenly put a long explanation over the field label.
            let text_room = self.height / 3. - 103. - 26.;
            26. + (text_room / 20.).floor().clamp(3., 8.) * 20.
        } else {
            match (self.height < 570., self.editor.is_some()) {
                (true, true) => 146.,
                (true, false) => 126.,
                _ => 186.,
            }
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
    pub(super) fn orb_pick_button(&self, cx: &Context<Self>) -> Div {
        probe(
            "orb-pick",
            ActionButton::new(
                "orb-pick",
                "指着问",
                cx.listener(|s, _, w, cx| s.orb_pick(w, cx)),
            )
            .small()
            .style(ButtonStyle::Glass)
            .icon(Icon::TextSearch),
        )
    }

    fn orb_guide(&self, p: Palette, cx: &Context<Self>) -> Div {
        let (title, details, action, ready) = self.coach_details();
        let blocked = self.busy.is_some() || self.coach.pending.is_some();
        let complete = self.coach.active_stage() == Some(Stage::Complete);
        let personal = matches!(self.coach.active_stage(), Some(Stage::Personal(_)));
        let navigating = self.workshop_navigation().is_some();
        let workshop = matches!(self.coach.active_stage(), Some(Stage::Workshop(..)));
        let handoff = matches!(self.coach.goal, Some(Goal::Path(Track::Personal)));
        let blocked_handoff = handoff && self.personal_blocked();
        let confirmation = if personal {
            self.personal_confirmation()
        } else {
            None
        };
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
        } else if personal
            || handoff
            || navigating
            || (workshop && (ready || !matches!(self.page, Page::Models | Page::Settings)))
        {
            actions = actions.child(self.orb_pick_button(cx)).child(gap());
        } else {
            actions = actions
                .child(self.orb_pick_button(cx))
                .child(gap())
                .child(probe(
                    "coach-locate",
                    ActionButton::new(
                        "coach-locate",
                        if workshop {
                            "定位控件"
                        } else {
                            "带我去"
                        },
                        cx.listener(|s, _, w, cx| s.coach_locate(w, cx)),
                    )
                    .small()
                    .icon(Icon::Locate)
                    .style(ButtonStyle::Glass)
                    .disabled(blocked),
                ));
        }
        let mut main = ActionButton::new(
            "coach-do",
            confirmation.map(str::to_owned).unwrap_or(action),
            cx.listener(|s, _, w, cx| {
                s.coach_do(w, cx);
            }),
        )
        .small()
        .style(ButtonStyle::Glass)
        .disabled(blocked)
        .busy(self.coach.pending.is_some());
        if !complete && !personal {
            main = main.icon(if ready {
                Icon::Check
            } else {
                Icon::WandSparkles
            })
        }
        if (!workshop || ready) && !blocked_handoff && (!personal || confirmation.is_some()) {
            actions = actions.child(probe("coach-do", main));
        }
        let mut body = col()
            .w_full()
            .gap(px(11.))
            .child(self.orb_copy(title, details, !self.coach.message.is_empty(), p))
            .child(actions);
        if complete
            && self
                .coach
                .book
                .as_ref()
                .is_some_and(|b| b.track == Track::Example)
        {
            body = body.child(probe(
                "coach-own",
                link("coach-own", self.my_files_label(), p).on_click(
                    cx.listener(|s, _, w, cx| s.coach_choose_path(Track::Personal, w, cx)),
                ),
            ));
        }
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
        .style(ButtonStyle::Glass)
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

    fn orb_contextual(&self, card: &Card, p: Palette, w: &Window, cx: &Context<Self>) -> Div {
        let mut body = col().w_full().min_w_0().gap(px(11.));
        let mut actions = row().w_full().gap(px(6.)).flex_shrink_0();
        let editing = self.editor.is_some();
        if matches!(card, Card::Home) && !self.orb_blocked() && self.short_context() {
            return self.short_body(p, cx);
        }
        let busy = self.busy.is_some() || self.orb_blocked();
        let hint = match card {
            Card::Describe(what) => self.orb_describe(what),
            Card::Reply(answer) => Some(answer.clone()),
            Card::Home if !editing => Some(answers::context(self)),
            Card::Choices(options) if options.len() == 1 => {
                let g = &options[0];
                Some(Answer {
                    title: g.title(self),
                    body: g.how(self),
                    next: Some(g.clone()),
                })
            }
            Card::Choices(options) => {
                let mut rows = col().w_full().gap(px(2.));
                for (i, g) in options.iter().enumerate() {
                    let g = g.clone();
                    let tile = ListRow::new(("orb-choice", i), g.title(self))
                        .icon(g.page().glyph(), p.blue)
                        .detail(g.page().label())
                        .on_select(
                            cx.listener(move |s, _, w, cx| s.coach_select(g.clone(), w, cx)),
                        );
                    rows = rows.child(probe(format!("orb-choice-{i}"), tile));
                }
                body = body.child(rows);
                None
            }
            _ if editing => self.orb_field_copy(w, cx).map(|(title, body)| Answer {
                title,
                body,
                next: None,
            }),
            _ => None,
        };
        if matches!(card, Card::Home)
            && let Some(reference) = self.orb_reference(p, cx)
        {
            if (self.page == Page::Results && !editing)
                || (editing && self.reference_active() && self.reference_note().is_some())
            {
                return reference;
            }
            body = body.child(reference);
        } else if let Some(info) = &hint {
            body = body.child(self.orb_copy(info.title.clone(), info.body.clone(), false, p));
        }
        if self.orb_blocked() {
            // The monitor and a field chooser can be inspected. Keep actions
            // above the modal local to that layer, including after a hit.
            return body.child(row().child(self.orb_pick_button(cx)));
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
                    .style(ButtonStyle::Glass)
                    .icon(Icon::WandSparkles)
                    .disabled(busy),
                ));
            controlled = true;
        }
        if !controlled {
            actions = actions.child(self.orb_pick_button(cx)).child(gap());
            if editing
                && !self.chooser_active()
                && self.editor.as_ref().is_some_and(|e| e.form.searchable())
            {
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
                        if s.orb_blocked() {
                            return;
                        }
                        s.orb_follow();
                        if !field.as_ref().is_some_and(|key| s.coach_field(key, w, cx)) {
                            s.find_fields(w, cx);
                        }
                    })),
                ));
            } else if editing && self.chooser_active() {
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
                    .style(ButtonStyle::Glass)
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
                            if s.orb_on_page() && s.page == Page::Overview {
                                s.orb_follow();
                                s.jump_to_scope(crate::corpus::Scope::Year(y), w, cx);
                            }
                        }),
                    )
                    .small()
                    .icon(Icon::Files)
                    .style(ButtonStyle::Glass)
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
                            if !s.orb_on_page() {
                                return;
                            }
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
                    .style(ButtonStyle::Glass)
                    .disabled(busy),
                ));
            } else if let Card::Describe(
                Subject::Node(id) | Subject::NodeParams(id) | Subject::Port(id, _, _),
            ) = card
            {
                let id = id.clone();
                actions = actions.child(probe(
                    "orb-open-node",
                    ActionButton::new(
                        "orb-open-node",
                        "定位并编辑",
                        cx.listener(move |s, _, w, cx| {
                            if s.orb_on_page()
                                && s.page == Page::Workflow
                                && s.graph.draft.node(&id).is_some()
                            {
                                s.orb_follow();
                                s.graph.center(&id);
                                s.edit_node(w, cx);
                            }
                        }),
                    )
                    .small()
                    .icon(Icon::Locate)
                    .style(ButtonStyle::Glass)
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
            } else if home && self.reference_active() {
                actions = actions.child(tiny("Shift+F1 指着问", p));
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
                    .style(ButtonStyle::Glass)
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
        if home && !editing {
            body = body.child(self.orb_home_actions(p, cx));
        }
        if !editing {
            body = body.child(self.orb_question(p, cx));
        }
        body
    }

    pub(super) fn orb_panel(
        &self,
        p: Palette,
        w: &Window,
        cx: &Context<Self>,
        practice: Option<&practice::Prompt>,
    ) -> Option<Div> {
        let orb = &self.coach.orb;
        if !orb.expanded {
            return None;
        }
        if let Some(step) = self.case_step() {
            return Some(self.case_panel(step, p, w, cx));
        }
        let card = orb.card.as_ref();
        let pick = matches!(card, Some(Card::Pick));
        let width = (w.viewport_size().width.as_f32() - 30.).clamp(
            1.,
            if pick {
                275.
            } else if let Some(column) = self.intro_column() {
                column
            } else if self.compact && orb.scope.is_some_and(|s| s.id == "add-node") {
                // Leave the preview column intact even with search focused.
                296.
            } else if self.compact {
                328.
            } else {
                348.
            },
        );
        let height = (self.height - 103.).max(40.);
        let wrap = frosted_sheet(p)
            .w(px(width))
            .max_h(px(height))
            .occlude()
            .id("orb-panel")
            // Field help follows the editor's focused input. Moving focus on
            // mouse-down would change the card's height and move its buttons
            // before mouse-up. The field finder keeps its own input focus.
            .when(
                self.editor.is_some() && !self.orb_in_index() && !orb.settings,
                |d| d.capture_any_mouse_down(|_, w, _| w.prevent_default()),
            )
            .when_some(self.coach.orb.focus.as_ref(), |d, focus| {
                d.track_focus(focus)
            })
            .role(Role::Dialog)
            .aria_label("操作精灵")
            .on_scroll(|_, _, cx| cx.stop_propagation());
        let content = if let Some(prompt) = practice {
            self.practice_body(prompt, p, cx)
        } else if self.practice_active() {
            // No lesson controls above a native confirmation or memory monitor.
            let hint = if self.confirm.active() {
                "点「取消」可以回到刚才那一步。"
            } else {
                "关闭资源监控后继续练习。"
            };
            row()
                .w_full()
                .px(px(14.))
                .py(px(10.))
                .child(text(hint, 13., p.ink))
        } else if pick {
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
            let body = if let Some(find) = self.find.as_ref().filter(|f| f.in_orb()) {
                find.orb_body(w, p, cx)
            } else if orb.settings {
                self.assistant_preferences(p, cx)
            } else if let Some(intro) = self.intro_body(p, cx) {
                intro
            } else if self.orb_blocked() && !matches!(card, Some(Card::Describe(_))) {
                self.orb_modal_body(p, cx)
            } else if self.editor.is_some() {
                self.orb_contextual(card.unwrap_or(&Card::Home), p, w, cx)
            } else if self.coach.welcome {
                self.courses_body(p, cx)
            } else if orb.menu
                && let Some(book) = self.coach.book.as_ref()
            {
                self.step_list(book, p, cx)
            } else if let Some(card) = card {
                self.orb_contextual(card, p, w, cx)
            } else if self.orb_guiding() || self.coach.visible() {
                self.orb_guide(p, cx)
            } else {
                self.orb_contextual(&Card::Home, p, w, cx)
            };
            let tour = self.orb_touring();
            col()
                .w_full()
                .gap(px(if tour { 5. } else { 7. }))
                .px(px(15.))
                .pt(px(if tour { 7. } else { 10. }))
                .pb(px(if tour { 9. } else { 15. }))
                .child(self.orb_heading(p, cx))
                .child(body)
        };
        Some(div().w(px(width)).child(wrap.child(content)))
    }
}
