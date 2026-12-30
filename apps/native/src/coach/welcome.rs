//! Course selection, the step list, and assistant preferences are all
//! ordinary, bounded card contents. No desktop route is dedicated to them.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, ListRow};
use overview::tutorial::probe;

/// Selecting a manual topic must never change the dataset of a short example
/// or silently pick an unrelated reference project.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    #[default]
    Start,
    Manual,
    Reference(Option<usize>),
}

impl Choice {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Start => "选择练习",
            Self::Manual => "选题手动搭建",
            Self::Reference(_) => "已搭好的参考项目",
        }
    }
}

impl Studio {
    pub(crate) fn reference_navigation(&self) -> bool {
        self.coach.welcome
            && matches!(self.coach.choice, Choice::Reference(Some(_)))
            && self.page != Page::Projects
    }

    pub(super) fn welcome_target(&self) -> Option<&'static str> {
        if !self.coach.welcome
            || !self.coach.orb.expanded
            || !self.orb_on_page()
            || self.page != Page::Projects
            || self.coach.orb.settings
            || self.orb_touring()
        {
            return None;
        }
        let Choice::Reference(Some(n)) = self.coach.choice else {
            return None;
        };
        let target = match n {
            1 => "tutorial-open-1",
            2 => "tutorial-open-2",
            3 => "tutorial-open-3",
            _ => return None,
        };
        Some(self.project_guide_target(target))
    }

    fn choose_exercise(&mut self, choice: Choice, _w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach.welcome || !self.coach_can_act() {
            return;
        }
        if matches!(choice, Choice::Reference(_))
            && self.page != Page::Projects
            && (self.analysis.quick.is_some() || self.import.active || self.graph.dirty)
        {
            self.coach.message =
                "请先保留需要的临时结果、处理导入预览或保存工作流，再到「全部项目」看参考项目。"
                    .into();
            cx.notify();
            return;
        }
        self.coach.choice = choice;
        self.coach.message.clear();
        reset(&self.coach.orb.scroll);
        cx.notify();
    }

    pub(super) fn courses_body(&self, p: Palette, cx: &Context<Self>) -> Div {
        let busy = !self.coach_can_act();
        let mut body = col().w_full().gap(px(4.));
        if !self.coach.message.is_empty() {
            body = body.child(text(self.coach.message.clone(), 13., p.minus).line_height(px(20.)));
        }
        if self.coach.choice == Choice::Start {
            let option = |id: &'static str, title: &'static str, hint: &'static str, glyph| {
                ListRow::new(id, title)
                    .subtitle(hint)
                    .icon(glyph, p.blue)
                    .disclosure()
                    .disabled(busy)
            };
            return body
                .child(probe(
                    "coach-short",
                    option(
                        "coach-short",
                        "查法条里的“退货”",
                        "读《消费者权益保护法》，从词频查到原文。",
                        Icon::TextSearch,
                    )
                    .on_select(cx.listener(|s, _, w, cx| {
                        s.request_lesson_project(short::Launch::Short, w, cx)
                    })),
                ))
                .child(probe(
                    "coach-manual",
                    option(
                        "coach-manual",
                        "从头搭一个工作流",
                        "选题、导入、连线，比较两次运行。",
                        Icon::Network,
                    )
                    .on_select(cx.listener(|s, _, w, cx| s.choose_exercise(Choice::Manual, w, cx))),
                ))
                .child(probe(
                    "coach-reference",
                    option(
                        "coach-reference",
                        "看已搭好的参考项目",
                        "查看已有的论文、专利或融合流程。",
                        Icon::BookCopy,
                    )
                    .on_select(
                        cx.listener(|s, _, w, cx| {
                            s.choose_exercise(Choice::Reference(None), w, cx)
                        }),
                    ),
                ))
                .child(probe(
                    "coach-blank",
                    option(
                        "coach-blank",
                        if self.page == Page::Projects {
                            "用自己的文件"
                        } else {
                            self.my_files_label()
                        },
                        if self.page == Page::Projects {
                            "新建空白项目，核对正文再分析。"
                        } else {
                            "核对正文，分析自己的资料。"
                        },
                        Icon::FolderOpen,
                    )
                    .on_select(
                        cx.listener(|s, _, w, cx| s.coach_choose_path(Track::Personal, w, cx)),
                    ),
                ));
        }
        let back = probe(
            "coach-choices",
            link("coach-choices", "返回选择", p)
                .on_click(cx.listener(|s, _, w, cx| s.choose_exercise(Choice::Start, w, cx))),
        );
        match self.coach.choice {
            Choice::Start => unreachable!(),
            Choice::Manual => {
                let index = self.coach.course.min(COURSES.len() - 1);
                let item = &COURSES[index];
                let labels = Tabs::icon_labels(
                    "coach-courses",
                    p,
                    COURSES
                        .iter()
                        .enumerate()
                        .map(|(i, c)| (c.icon, c.name, index == i, i)),
                    busy,
                    cx.listener(|s, i: &usize, _, cx| {
                        s.coach.course = *i;
                        s.coach.message.clear();
                        cx.notify()
                    }),
                );
                let start = ActionButton::new(
                    "coach-start",
                    format!("搭建 · {}", item.name),
                    cx.listener(|s, _, w, cx| s.start_lesson(w, cx)),
                )
                .small()
                .icon(Icon::Play)
                .style(ButtonStyle::Glass)
                .disabled(busy)
                .busy(self.coach.creating.is_some());
                body.gap(px(11.))
                    .child(div().w_full().flex_shrink_0().child(labels))
                    .child(self.orb_copy(
                        item.question.to_string(),
                        format!(
                            "{} · 在空项目中导入 18 条原文。{}共 18 步，可以随时暂停。",
                            item.topic, item.change
                        ),
                        false,
                        p,
                    ))
                    .child(
                        row()
                            .justify_between()
                            .w_full()
                            .child(back)
                            .child(probe("coach-start", start)),
                    )
            }
            Choice::Reference(selected) => {
                let mut slots = [None; 3];
                for summary in &self.ws.recent_projects {
                    if let Some(lesson) = overview::tutorial::summary(summary) {
                        slots[lesson.number - 1].get_or_insert((lesson, summary));
                    }
                }
                if let Some(n) = selected
                    && let Some((lesson, summary)) =
                        slots.get(n.saturating_sub(1)).copied().flatten()
                {
                    let hint = if self.reference_navigation() {
                        "先点左侧的「全部项目」。项目列表里能看到这份资料，选中练习不会打开它。"
                    } else if self.welcome_target() == Some("project-search") {
                        "先清空项目搜索，再点对应项目的「进入」。"
                    } else {
                        "在「全部项目」里点这份项目的「进入」。会沿用它已有的资料和运行记录。"
                    };
                    body = body.child(self.orb_copy(
                        lesson.question.into(),
                        format!("{}。{hint}", summary.name),
                        false,
                        p,
                    ));
                    let others =
                        link("coach-reselect", "换一份参考项目", p).on_click(cx.listener(
                            |s, _, w, cx| s.choose_exercise(Choice::Reference(None), w, cx),
                        ));
                    return body.child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(back)
                            .child(probe("coach-reselect", others)),
                    );
                }
                if slots.iter().all(Option::is_none) {
                    body = body.child(self.orb_copy(
                        "没有可用的参考项目".into(),
                        "这里只显示工作区已有的参考项目。返回后也能读法条或手动搭建。".into(),
                        false,
                        p,
                    ));
                }
                for (lesson, _) in slots.into_iter().flatten() {
                    let n = lesson.number;
                    let name = lesson.label;
                    let option = ListRow::new(("coach-ref", n), format!("{n:02}  {name}"))
                        .subtitle(lesson.question)
                        .disclosure()
                        .disabled(busy)
                        .on_select(cx.listener(move |s, _, w, cx| {
                            s.choose_exercise(Choice::Reference(Some(n)), w, cx)
                        }));
                    body = body.child(probe(format!("coach-reference-{n}"), option));
                }
                body.child(row().child(back))
            }
        }
    }
    pub(super) fn step_list(&self, book: &Bookmark, p: Palette, cx: &Context<Self>) -> Div {
        let mut list = col().w_full().gap(px(2.));
        for i in 0..book.display_count() {
            let stage = book.step(i);
            let label = format!("{:02}   {}", i + 1, stage.title());
            let mut tile = ListRow::new(("walk-step", i), label);
            if i == book.index {
                tile = tile.icon(Icon::Locate, p.blue);
            }
            if i <= book.index && book.track != Track::Personal {
                tile = tile.on_select(cx.listener(move |s, _, w, cx| {
                    if !s.coach_can_act() {
                        return;
                    }
                    if let Some(b) = &mut s.coach.book
                        && i <= b.index
                    {
                        b.index = i;
                        s.coach.witnessed = false;
                        s.coach.orb.menu = false;
                        s.coach.message.clear();
                        s.coach_store(cx);
                        s.coach_locate(w, cx);
                    }
                }));
            }
            list = list.child(probe(
                format!("coach-step-{i}"),
                div()
                    .w_full()
                    .opacity(if i > book.index { 0.5 } else { 1. })
                    .child(tile),
            ));
        }
        div()
            .relative()
            .w_full()
            .max_h(px((self.height - 215.).clamp(115., 315.)))
            .child(
                div()
                    .id("orb-step-list")
                    .w_full()
                    .max_h(px((self.height - 215.).clamp(115., 315.)))
                    .overflow_y_scroll()
                    .track_scroll(&self.coach.orb.scroll)
                    .pr(px(8.))
                    .child(list),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.coach.orb.scroll)),
            )
    }
    pub(super) fn assistant_preferences(&self, p: Palette, cx: &Context<Self>) -> Div {
        let manual = self.prefs.manual_introductions;
        col().w_full().gap(px(10.))
            .child(text("展开精灵时，第一次进入新页面可逐项了解控件。已经看过的页面可点「认识本页」重看。",13.,ink(p)).line_height(px(20.)))
            .child(Tabs::labels("intro-mode",p,[("首次自动介绍",!manual,false),("只手动查看",manual,true)],false,
                cx.listener(|s,value:&bool,_,cx|{s.prefs.manual_introductions = *value;s.save_preferences(cx);cx.notify();})))
            .child(hairline(p))
            .child(row().w_full().gap(px(6.))
                .child(tiny("可按 F2 重新显示",p)).child(gap())
                .child(probe("orb-hide-ball",button("orb-hide-ball",Icon::EyeOff,"隐藏精灵球",false,cx)
                    .on_click(cx.listener(|s,_,w,cx|{
                        s.prefs.orb_hidden=true;
                        s.orb_close(w,cx);
                    })))))
    }
}
