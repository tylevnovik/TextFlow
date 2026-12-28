use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle, Form as GlassForm, Timeline};
use overview::tutorial::probe;

impl Studio {
    // A first visit and a return from another page share one course picker.
    // No example documents or graph are added until the learner asks.
    pub(crate) fn welcome_screen(&self, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let small = width < 890. || self.height < 615.;
        let wide = width >= 980. && self.height >= 646.;
        let chosen = self.coach.course.min(COURSES.len() - 1);
        let item = &COURSES[chosen];
        let labels = Tabs::icon_labels(
            "coach-courses",
            p,
            COURSES
                .iter()
                .enumerate()
                .map(|(i, c)| (c.icon, c.name, chosen == i, i)),
            self.busy.is_some(),
            cx.listener(|s, i: &usize, _, cx| {
                s.coach.course = *i;
                cx.notify()
            }),
        );
        let tabs = div().w_full().flex_shrink_0().child(labels);
        let mut path = Timeline::new(p).date_width(23.);
        for (i, (title, detail)) in [
            ("先试一次导入", "从 18 条模拟资料里选择标题和摘要。"),
            ("编排工作流", "建短语表、添加节点、接好输入输出。"),
            ("找到原文证据", "选中结果行，查看它来自哪篇文档。"),
            ("对比并导出", item.change),
        ]
        .into_iter()
        .enumerate()
        {
            path.push(
                format!("{:02}", i + 1),
                if i == 0 { p.blue } else { teal(p) },
                col()
                    .child(bold(title, 14., ink(p)).line_height(px(23.)))
                    .child(text(detail, 12.5, muted(p)).line_height(px(20.))),
            );
        }
        let can_start = self.busy.is_none()
            && !self.graph.dirty
            && !self.import.active
            && self.analysis.quick.is_none();
        let has_context = self.prefs.welcome_seen;
        let intro = col()
            .flex_1()
            .min_w_0()
            .gap(px(if small { 10. } else { 17. }))
            .child(
                row()
                    .gap(px(7.))
                    .child(icon(Icon::Sparkles, 16., p.blue))
                    .child(bold("操作精灵", 14., p.blue))
                    .child(tiny("·   从空白开始", p)),
            )
            .child(
                bold("亲手做一次文本分析", if small { 26. } else { 32. }, ink(p))
                    .line_height(px(if small { 36. } else { 44. })),
            )
            .child(
                text(
                    "每次从空项目开始。可以自己做，也可以让精灵演示。",
                    14.,
                    muted(p),
                )
                .line_height(px(23.))
                .max_w(px(428.)),
            )
            .child(tabs)
            .child(
                col()
                    .gap(px(4.))
                    .child(
                        row().gap(px(7.)).child(badge(item.topic, teal(p))).child(
                            bold(item.question, if small { 15. } else { 16. }, ink(p))
                                .line_height(px(25.)),
                        ),
                    )
                    .child(
                        text(
                            if wide {
                                match chosen {
                                    0 => "从市民出行调查中，找出常被提到的词。",
                                    1 => "用专利摘要里的词对，观察技术之间的联系。",
                                    _ => "按机构和年份，汇总每篇文档的关键词。",
                                }
                            } else {
                                item.change
                            },
                            13.,
                            muted(p),
                        )
                        .line_height(px(21.)),
                    ),
            )
            .child(
                row()
                    .gap(px(10.))
                    .mt(px(if small { 1. } else { 6. }))
                    .child(probe(
                        "coach-start",
                        ActionButton::new(
                            "coach-start",
                            "开始练习",
                            cx.listener(|s, _, w, cx| s.start_lesson(w, cx)),
                        )
                        .icon(Icon::Play)
                        .style(ButtonStyle::Prominent)
                        .disabled(!can_start)
                        .busy(self.coach.creating.is_some()),
                    ))
                    .child(probe(
                        "coach-blank",
                        ActionButton::new(
                            "coach-blank",
                            "新建空白项目",
                            cx.listener(|s, _, w, cx| s.new_project("", w, cx)),
                        )
                        .icon(Icon::Plus)
                        .style(ButtonStyle::Tinted)
                        .disabled(!can_start),
                    )),
            )
            .when(!can_start && self.busy.is_none(), |d| {
                d.child(text(
                    "请先返回工作区，处理当前导入、临时统计或工作流草稿。",
                    12.5,
                    p.amber,
                ))
            })
            .when_some(self.error.as_ref(), |d, e| {
                d.child(text(clip(e, 94), 12.5, p.minus).line_height(px(18.)))
            });
        let form = GlassForm::new(p);
        let body = form
            .card()
            .relative()
            .overflow_hidden()
            .gap(px(if wide { 44. } else { 12. }))
            .p(px(if wide {
                34.
            } else if small {
                20.
            } else {
                29.
            }))
            .shadow(p.floating_shadow(true))
            .when(wide, |d| d.flex_row().items_center())
            .child(intro)
            .when(wide, |d| {
                d.child(
                    col()
                        .w(px(306.))
                        .flex_shrink_0()
                        .gap(px(19.))
                        .pl(px(24.))
                        .border_l_1()
                        .border_color(p.stroke())
                        .child(bold("这次会学到", 15., ink(p)))
                        .child(path.build()),
                )
            });
        col().size_full().items_center().justify_center().child(
            col()
                .w(px((width - 54.).min(if wide { 920. } else { 640. })))
                .gap(px(if small { 12. } else { 22. }))
                .child(
                    row()
                        .gap(px(11.))
                        .px(px(2.))
                        .child(brand_mark(if small { 34. } else { 40. }))
                        .child(bold("TextFlow", 22., ink(p)))
                        .child(text("Studio", 17., muted(p)))
                        .child(gap())
                        .child(probe(
                            "coach-reference",
                            button(
                                "coach-reference",
                                if has_context {
                                    Icon::ArrowLeft
                                } else {
                                    Icon::BookOpen
                                },
                                if has_context {
                                    "返回工作区"
                                } else {
                                    "查看参考项目"
                                },
                                false,
                                cx,
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.leave_welcome(w, cx))),
                        )),
                )
                .child(body)
                .child(
                    row()
                        .px(px(3.))
                        .gap(px(8.))
                        .child(icon(Icon::TextSearch, 15., muted(p)))
                        .child(tiny("按 F2 找操作，按 F1 看使用指南", p))
                        .child(gap())
                        .child(tiny("本地练习   ·   可随时继续", p)),
                ),
        )
    }
}
