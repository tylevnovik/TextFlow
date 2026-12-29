//! Course selection, the step list, and assistant preferences are all
//! ordinary, bounded card contents. No desktop route is dedicated to them.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, ListRow};
use overview::tutorial::probe;

impl Studio {
    pub(super) fn courses_body(&self, p: Palette, cx: &Context<Self>) -> Div {
        let index = self.coach.course.min(COURSES.len() - 1);
        let item = &COURSES[index];
        let busy = !self.coach_can_act();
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
        let sub = if self.coach.message.is_empty() {
            format!(
                "{} · 短练习用三句交通短评看词频和原句。手动搭建从空项目开始，18 篇资料分 18 阶段，按 Esc 可暂停。",
                item.topic
            )
        } else {
            self.coach.message.clone()
        };
        let explanation = self.orb_copy(
            item.question.to_string(),
            sub,
            !self.coach.message.is_empty(),
            p,
        );
        col()
            .w_full()
            .gap(px(11.))
            .child(div().w_full().flex_shrink_0().child(labels))
            .child(explanation)
            .child(
                row()
                    .gap(px(7.))
                    .w_full()
                    .justify_between()
                    .child(probe(
                        "coach-short",
                        ActionButton::new(
                            "coach-short",
                            "三句短练习",
                            cx.listener(|s, _, w, cx| {
                                s.request_lesson_project(short::Launch::Short, w, cx)
                            }),
                        )
                        .small()
                        .icon(Icon::Play)
                        .style(ButtonStyle::Filled)
                        .disabled(busy),
                    ))
                    .child(probe(
                        "coach-start",
                        ActionButton::new(
                            "coach-start",
                            "手动搭建",
                            cx.listener(|s, _, w, cx| s.start_lesson(w, cx)),
                        )
                        .small()
                        .icon(Icon::Play)
                        .style(ButtonStyle::Tinted)
                        .disabled(busy)
                        .busy(self.coach.creating.is_some()),
                    )),
            )
            .child(
                row()
                    .justify_between()
                    .w_full()
                    .child(probe(
                        "coach-blank",
                        link("coach-blank", "新建空白项目", p).on_click(cx.listener(
                            |s, _, w, cx| {
                                if s.coach_can_act() {
                                    s.new_project("", w, cx);
                                }
                            },
                        )),
                    ))
                    .child(probe(
                        "coach-reference",
                        link(
                            "coach-reference",
                            if !self.prefs.welcome_seen
                                && self.teaching_project()
                                && self.page == Page::Projects
                            {
                                "查看已搭好的参考项目"
                            } else {
                                "收起，继续工作"
                            },
                            p,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.leave_welcome(w, cx))),
                    )),
            )
    }

    pub(super) fn step_list(&self, book: &Bookmark, p: Palette, cx: &Context<Self>) -> Div {
        let mut list = col().w_full().gap(px(2.));
        for i in 0..book.display_count() {
            let stage = book.step(i);
            let label = format!("{:02}   {}", i + 1, stage.title());
            let mut tile = ListRow::new(("walk-step", i), label);
            if i <= book.index {
                if i == book.index {
                    tile = tile.icon(Icon::Locate, p.blue);
                }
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
