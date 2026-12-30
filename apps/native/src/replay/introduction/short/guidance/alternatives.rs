//! Real controls remain usable while the coach is describing the page.
use super::*;

impl Host {
    pub(super) async fn try_project_preset(&self, before: &Value, cx: &mut AsyncApp) -> Result<()> {
        let preset = "form-switch-starter";
        self.assistant_clear(true, &[(preset, 0)], cx)?;
        capture::checked_click(self.h, preset, 0, (12., 12.), cx)?;
        self.frame("compact-short-preset-checked", cx).await?;
        self.intro_absent(&["short-next", "short-skip"], cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.short_reading_step().is_none()
                && s.short_current_target()
                    == Some(Subject::Field("starter".into()))
                && s.short_instruction().contains("预设")
                && s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(|f| f.key == "starter" && f.value == "true")))?,
            "choosing the preset must explain the consequences instead of continuing the blank case"
        );
        self.assistant_clear(true, &[(preset, 0)], cx)?;
        capture::checked_click(self.h, preset, 0, (12., 12.), cx)?;
        self.frame("compact-short-preset-restored", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.short_reading_step() == Some((2, 2))
                && s.short_current_target() == Some(target("project-starter", true))
                && position(s) == *before)?,
            "unchecking the preset must restore the same editor and explanation"
        );
        Ok(())
    }

    pub(super) async fn try_dictionary(&self, before: &Value, cx: &mut AsyncApp) -> Result<()> {
        let toggle = "form-switch-dictionary";
        for (value, wording, shot) in [
            ("false", "未勾选", "compact-short-dictionary-off"),
            ("true", "已勾选", "compact-short-dictionary-restored"),
        ] {
            self.assistant_clear(true, &[(toggle, 0)], cx)?;
            capture::checked_click(self.h, toggle, 0, (12., 12.), cx)?;
            self.frame(shot, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.short_reading_step() == Some((1, 2))
                    && s.short_current_target()
                        == Some(Subject::Field("dictionary".into()))
                    && s.short_instruction().contains(wording)
                    && s.analysis.quick.is_none()
                    && s.editor.as_ref().is_some_and(|e| e
                        .form
                        .fields
                        .iter()
                        .any(|f| f.key == "dictionary" && f.value == value)))?,
                "the tokenization explanation must follow the real dictionary preference in {shot}"
            );
        }
        ensure!(
            self.update(cx, |s, _, _| position(s) == *before)?,
            "toggling the dictionary changed another statistic option"
        );
        Ok(())
    }

    pub(super) async fn try_compact_chart(&self, before: &Value, cx: &mut AsyncApp) -> Result<()> {
        let button = "chart-switch";
        ensure!(
            self.update(cx, |s, _, _| s.chart_alone()
                && !s.showing_chart()
                && s.short_instruction().contains("切换到图表"))?,
            "the compact frequency table must initially show the rows"
        );
        self.short_highlight(button, cx)?;
        capture::checked_click(self.h, button, 0, (12., 12.), cx)?;
        self.frame("compact-short-reading-chart-visible", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.showing_chart()
                && s.analysis.plot_size() > 1
                && s.short_reading_step() == Some((1, 2))
                && s.short_current_target() == Some(Subject::Region("term-chart"))
                && position(s) == *before)?,
            "displaying the chart moved the selected result or skipped its explanation"
        );
        self.assistant_clear(true, &[("case-focus", 0)], cx)?;
        check_copy(
            "term-chart",
            &self.update(cx, |s, _, _| s.short_instruction())?,
        )?;

        // Turning the page only changes what is explained. The coach must
        // let the reader use the same toggle to bring the actual table back.
        self.coach_card_button("short-next", cx)?;
        self.frame("compact-short-reading-chart-return", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.showing_chart()
                && s.short_reading_step() == Some((2, 2))
                && s.short_current_target() == Some(Subject::Control(button.into()))
                && s.short_instruction().contains("返回结果表")
                && position(s) == *before)?,
            "the table explanation should point to the chart toggle without switching views"
        );
        self.short_highlight(button, cx)?;
        capture::checked_click(self.h, button, 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, _| !s.showing_chart()
                && s.focus.is_focused(w)
                && s.short_reading_step() == Some((2, 2))
                && s.short_current_target() == Some(Subject::Region("first-terms"))
                && position(s) == *before)?,
            "returning from the chart must focus the table and resume its second explanation"
        );
        Ok(())
    }

    fn collapsed_result_dock(&self, cx: &mut AsyncApp) -> Result<Bounds<Pixels>> {
        // coach_collapsed redraws. Inspect the real controls and the snapped
        // launcher from that same frame, without assuming a fixed DPI.
        self.coach_collapsed(cx)?;
        self.update(cx, |s, w, cx| -> Result<_> {
            let ball = capture::check_target("coach-open", 0, (51., 51.), w, cx)?;
            let search = s
                .orb_control_bounds("grid-search")
                .context("missing result search")?;
            let row = capture::check_target("result-selected-row", 0, (48., 18.), w, cx)?;
            ensure!(
                ball.bottom() <= search.top() && search.bottom() <= row.top(),
                "expected the launcher above search and the selected row: {ball:?}, {search:?}, {row:?}"
            );
            for id in ["quick-adjust", "quick-draft", "quick-details"] {
                let button = s
                    .orb_control_bounds(id)
                    .with_context(|| format!("missing {id}"))?;
                ensure!(
                    !ball.intersects(&button),
                    "launcher {ball:?} covers {id} {button:?}"
                );
            }
            let heading = cx
                .global::<capture::Preview>()
                .rects
                .get("page-bar")
                .filter(|r| !r.is_empty())
                .context("missing result heading")?;
            ensure!(
                heading.iter().all(|b| !ball.intersects(b)),
                "launcher {ball:?} covers the heading"
            );
            Ok(ball)
        })?
    }

    /// Repeat the chart and keyboard interaction with personal material,
    /// without a coach card that could accidentally take or restore focus.
    pub(in crate::replay::introduction::short) async fn unassisted_chart_navigation(
        &self,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        capture::resize(self.h, SMALL, cx).await?;
        self.ready(cx).await?;
        let before = self.update(cx, |s, _, _| position(s))?;
        let toggle = "chart-switch";
        ensure!(
            self.update(cx, |s, _, _| s.chart_alone()
                && !s.showing_chart()
                && s.selected().is_some_and(|r| notes::first_frequency(&r)))?,
            "the compact view should open on the first personal frequency row"
        );
        self.assistant_clear(false, &[(toggle, 0)], cx)?;
        capture::checked_click(self.h, toggle, 0, (12., 12.), cx)?;
        self.frame("compact-independent-notes-chart", cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.showing_chart()
                && s.analysis.plot_size() > 1
                && position(s) == before)?,
            "the independent chart changed the table or selected a new word"
        );
        self.assistant_clear(false, &[(toggle, 0)], cx)?;
        capture::checked_click(self.h, toggle, 0, (12., 12.), cx)?;
        self.frame("compact-independent-notes-table-focused", cx)
            .await?;
        let parked = self.collapsed_result_dock(cx)?;
        ensure!(
            self.update(cx, |s, w, _| !s.showing_chart()
                && s.focus.is_focused(w)
                && position(s) == before)?,
            "the chart toggle must give keyboard focus back to the independent table"
        );
        self.key("down", cx)?;
        self.frame("compact-independent-notes-next-word", cx)
            .await?;
        ensure!(
            self.collapsed_result_dock(cx)? == parked,
            "launcher followed Down"
        );
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected
                == s.grid.items.visible.get(1).copied()
                && s.selected().is_some_and(|r| !notes::first_frequency(&r))
                && s.query.is_empty())?,
            "Down should immediately select the second personal frequency row"
        );
        self.key("up", cx)?;
        self.frame("compact-independent-notes-first-word", cx)
            .await?;
        ensure!(
            self.collapsed_result_dock(cx)? == parked,
            "launcher followed Up"
        );
        ensure!(
            self.update(cx, |s, _, _| position(s) == before
                && s.selected().is_some_and(|r| notes::first_frequency(&r)))?,
            "Up did not return to the first personal frequency row"
        );
        for (key, shot) in [
            ("end", "compact-independent-notes-last-word"),
            ("home", "compact-independent-notes-returned"),
        ] {
            self.key(key, cx)?;
            self.frame(shot, cx).await?;
            ensure!(
                self.collapsed_result_dock(cx)? == parked,
                "launcher moved on {key}"
            );
            ensure!(
                self.update(cx, |s, _, _| if key == "end" {
                    s.grid.items.selected == s.grid.items.visible.last().copied()
                        && position(s) != before
                } else {
                    position(s) == before
                })?,
                "{key} did not navigate the independent results"
            );
        }
        capture::resize(self.h, DESKTOP, cx).await?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| position(s) == before
                && !s.chart_alone()
                && s.showing_chart())?,
            "compact chart navigation changed the desktop table or chart preference"
        );
        Ok(())
    }
}
