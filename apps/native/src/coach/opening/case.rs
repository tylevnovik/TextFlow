//! The lesson uses the same assistant and placement pass as any other help.
//! No modal hit box outside the panel: fields, reader and workbench stay live.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle};
use short::{
    Cue,
    guide::{Position, Turn},
};

impl Studio {
    pub(in super::super) fn case_step(&self) -> Option<usize> {
        let orb = &self.coach.orb;
        if !orb.expanded
            || orb.settings
            || orb.menu
            || (self.orb_blocked() && !self.lesson_browser())
            || self.orb_in_index()
            || self.orb_touring()
            || !matches!(orb.card, None | Some(orb::Card::Home))
            || (self.coach.welcome && self.editor.is_none())
            || !self.short_case()
        {
            return None;
        }
        Some(
            if self.lesson_entry().is_some() || self.short_opening().is_some() {
                1
            } else if self.import.active {
                3
            } else if self.ws.corpus.is_empty() {
                2
            } else if self.short_saving() {
                7
            } else if self.analysis.evidence.is_some() {
                6
            } else if self
                .analysis
                .quick
                .as_ref()
                .is_some_and(|m| m["form_values"]["preview_three"] == true)
            {
                4
            } else if self.analysis.quick.is_some() && self.editor.is_none() {
                5
            } else {
                4
            },
        )
    }
    pub(in super::super) fn case_panel(
        &self,
        step: usize,
        p: Palette,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        // The two preview columns share the remaining space with the
        // navigation rail, which the user may have widened independently.
        let narrow = self.compact || self.height < 610. || (step == 3 && self.panel_width < 935.);
        let (hint, position) = self.short_panel();
        self.speech.describe(&hint.title, &hint.copy);
        let reading = position.and_then(Position::reading);
        let finish = hint.cue == Cue::Finish;
        let band = narrow
            && step == 3
            && self.editor.is_none()
            && reading.is_some()
            && w.viewport_size().width >= px(664.);
        let width: f32 = match (narrow, step) {
            // Above the paired source and mapped cells there is a wide
            // shallow band. Extra width keeps the explanation to two lines.
            _ if band => 590.,
            (true, 3) if self.editor.is_none() && reading.is_some() => 484.,
            (true, 3) => 336.,
            (true, _) => 364.,
            _ => 480.,
        };
        let width = width.min(w.viewport_size().width.as_f32() - 30.);
        let pad = match (narrow, step) {
            (true, 3) => 14.,
            (true, _) => 17.,
            _ => 21.,
        };
        let font = if narrow { 16. } else { 19. };
        let label = position.map_or(
            match step {
                1 => "全部项目",
                2 if self.files.is_some() => "选择文件",
                2 => "语料库",
                3 => "导入预览",
                4 => "快速统计",
                5 => "分析结果",
                7 if finish => "独立练习",
                7 => "导出统计",
                _ => "查语境",
            },
            Position::label,
        );
        let header = row()
            .w_full()
            .flex_shrink_0()
            .gap(px(if narrow { 6. } else { 9. }))
            .child(bold(
                format!("{step} / 7   ·   {label}"),
                if narrow { 14. } else { 16. },
                p.blue,
            ))
            .child(gap())
            .child(self.narration_tools(p, cx))
            .when(!finish, |d| {
                d.child(probe(
                    "short-leave",
                    ActionButton::new(
                        "short-leave",
                        "退出案例",
                        cx.listener(|s, _, w, cx| s.end_short(false, w, cx)),
                    )
                    .small()
                    .style(ButtonStyle::Glass),
                ))
            })
            .child(probe(
                "coach-hide",
                ActionButton::new(
                    "coach-hide",
                    "收起",
                    cx.listener(|s, _, w, cx| s.orb_close(w, cx)),
                )
                .small()
                .style(ButtonStyle::Glass),
            ));

        let demo = match &hint.cue {
            Cue::Target(target)
                if reading.is_none() && !cx.reduce_motion() && orb::pointer::actionable(target) =>
            {
                Some(target.clone())
            }
            _ => None,
        };
        let show_controls = position.is_some() || finish || demo.is_some();
        let controls = row()
            .when(!band, |d| d.w_full())
            .flex_shrink_0()
            .gap(px(if narrow { 5. } else { 9. }))
            .when_some(position.filter(|pos| pos.can_back()), |d, pos| {
                let caption = if reading.is_some() {
                    "上一步"
                } else {
                    "回看讲解"
                };
                d.child(probe(
                    "short-back",
                    ActionButton::new(
                        "short-back",
                        caption,
                        cx.listener(move |s, _, _, cx| s.turn_case(pos, Turn::Back, cx)),
                    )
                    .small()
                    .style(ButtonStyle::Glass),
                ))
            })
            .when_some(reading.filter(|&(_, total)| total > 1), |d, (n, total)| {
                d.child(tiny(
                    if narrow {
                        format!("{n} / {total}")
                    } else {
                        format!("讲解 {n} / {total}")
                    },
                    p,
                ))
            })
            .when(reading == Some((1, 1)) && width >= 280., |d| {
                d.child(tiny("也可直接操作界面", p))
            })
            .when(!band, |d| d.child(gap()))
            .when_some(position.zip(reading), |d, (pos, (n, total))| {
                d.when(n < total, |d| {
                    d.child(probe(
                        "short-skip",
                        ActionButton::new(
                            "short-skip",
                            if narrow { "略过" } else { "直接操作" },
                            cx.listener(move |s, _, _, cx| s.turn_case(pos, Turn::Skip, cx)),
                        )
                        .small()
                        .style(ButtonStyle::Glass),
                    ))
                })
                .child(probe(
                    "short-next",
                    ActionButton::new(
                        "short-next",
                        "继续",
                        cx.listener(move |s, _, _, cx| s.turn_case(pos, Turn::Next, cx)),
                    )
                    .style(ButtonStyle::Glass),
                ))
            })
            .when_some(demo, |d, target| {
                let label = self.coach.orb.pointer.label(&target);
                d.child(probe(
                    "short-pointer",
                    ActionButton::new(
                        "short-pointer",
                        label,
                        cx.listener(move |s, _, _, cx| {
                            s.coach.orb.pointer.toggle(&target);
                            cx.notify();
                        }),
                    )
                    .style(ButtonStyle::Glass)
                    .small(),
                ))
            })
            .when(hint.cue == Cue::Compare, |d| {
                d.child(probe(
                    "short-compare",
                    ActionButton::new(
                        "short-compare",
                        "对照两条原文",
                        cx.listener(|s, _, _, cx| s.reveal_comparison(cx)),
                    )
                    .style(ButtonStyle::Glass),
                ))
            })
            .when(finish, |d| {
                d.child(probe(
                    "short-finish",
                    ActionButton::new(
                        "short-finish",
                        "完成并收起",
                        cx.listener(|s, _, w, cx| s.end_short(true, w, cx)),
                    )
                    .style(ButtonStyle::Glass),
                ))
            });

        let (header, footer) = if band {
            (header.child(controls.ml(px(8.))), None)
        } else {
            (header, show_controls.then_some(controls))
        };
        let aria = format!("{}。{}", hint.title, hint.copy);
        let comparison = position.and_then(|pos| {
            let [left, right] = pos.comparison()?;
            let alternate = self.showing_alternative(pos);
            Some(Tabs::labels(
                "short-contrast",
                p,
                [(left, !alternate, false), (right, alternate, true)],
                false,
                cx.listener(move |s, choice: &bool, _, cx| s.compare_layout(pos, *choice, cx)),
            ))
        });
        let title = probe(
            "short-title",
            text(hint.title, if narrow { 20. } else { 24. }, p.ink)
                .font_weight(FontWeight::MEDIUM)
                .line_height(px(if narrow { 28. } else { 35. })),
        );
        let title = if let Some(controls) = comparison {
            if band {
                row()
                    .w_full()
                    .justify_between()
                    .child(title)
                    .child(controls)
            } else {
                col().w_full().gap(px(6.)).child(title).child(controls)
            }
        } else {
            title.w_full()
        };
        let column = reading::Column {
            window: w,
            family: reader_family(cx),
            width: width - pad * 2.,
        };
        let inset = column.inset(&hint.copy, font);
        let copy = probe(
            "short-copy",
            text(hint.copy, font, p.ink)
                .pr(inset)
                .font_weight(FontWeight::NORMAL)
                .line_height(px(if narrow { 23. } else { 28. })),
        )
        .w_full();
        let card = frosted_sheet(p)
            .font_family(reader_family(cx))
            .w(px(width))
            .occlude()
            .id("case-coach")
            .role(Role::Dialog)
            .aria_label(aria)
            .px(px(pad))
            .pt(px(if narrow { 10. } else { 12. }))
            .pb(px(if narrow { 13. } else { 18. }))
            .gap(px(if narrow { 4. } else { 8. }))
            // The form, search box or reader keeps its keyboard focus while
            // the user turns a page. Outside the card all controls stay live.
            .capture_any_mouse_down(|_, w, _| w.prevent_default())
            .when_some(self.coach.orb.focus.as_ref(), |d, focus| {
                d.track_focus(focus)
            })
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(header);
        let card = if let Some((pos, _)) = position.zip(reading) {
            card.child(super::motion::reveal(("case-title", pos.key()), 0, title))
                .child(super::motion::reveal(("case-copy", pos.key()), 480, copy))
        } else {
            card.child(title).child(copy)
        };
        let card = card.children(footer);
        div().child(card)
    }
}
