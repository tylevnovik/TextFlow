//! Exercise the launch overlay through real GPUI clicks and keystrokes.
use super::*;
mod motion;
mod scales;

impl Host {
    async fn packaged_narration(&self, cx: &mut AsyncApp) -> Result<()> {
        // An unpackaged source replay has an empty user library. A staged
        // worker beside the shipping models must finish the real PCM stream.
        let packaged = std::env::var_os("TEXTFLOW_INFER_BIN")
            .map(std::path::PathBuf::from)
            .is_some_and(|p| p.with_file_name(textflow_models::BUNDLED_DIR).is_dir());
        if packaged {
            for _ in 0..400 {
                self.ready(cx).await?;
                if self.update(cx, |s, _, _| s.speech.rendered())?? {
                    return Ok(());
                }
            }
            anyhow::bail!("speech replay timed out");
        }
        Ok(())
    }
    pub(super) async fn skip_to_choices(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "opening-skip", 0, (24., 20.), cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (16., 16.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-home", cx)?;
        self.ready(cx).await?;
        Ok(())
    }

    async fn slide(&self, tools: bool, step: usize, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        let Some((extra, index, count, subject)) =
            self.update(cx, |s, _, _| s.opening_snapshot())?
        else {
            anyhow::bail!("opening ended before step {step}")
        };
        ensure!(
            extra == tools && index == step && count == (if tools { 9 } else { 12 }),
            "unexpected tour step {extra} {index} {count}"
        );
        let screen = self.visible_target("opening-window", 0, cx)?;
        let title = self.visible_target("opening-text", 2, cx)?;
        let body = self.visible_target("opening-text", 3, cx)?;
        let next = self.visible_target("opening-next", 0, cx)?;
        let skip = self.visible_target("opening-skip", 0, cx)?;
        ensure!(self.update(cx, |s, w, _| s.page == Page::Projects
            && s.editor.is_none()
            && screen == Bounds::new(Point::default(), w.viewport_size()))?);
        ensure!(
            title.top() >= skip.bottom()
                && body.top() >= title.bottom()
                && body.bottom() <= next.top(),
            "opening text overlaps actions: {title:?}, {body:?} vs {skip:?} and {next:?}"
        );
        ensure!(
            (tools || (7..11).contains(&step)) == subject.is_some(),
            "unexpected navigation cue on page {step}"
        );
        if let Some(what) = subject {
            let b = self
                .visible_target("opening-spot", 0, cx)
                .with_context(|| format!("{what:?} did not have a spotlight"))?;
            ensure!(
                b.right() + px(40.) <= title.left() && b.right() + px(40.) <= body.left(),
                "spotlight overlaps text {what:?}: {b:?}"
            );
            let expected = self.update(cx, |s, _, _| {
                s.orb_control_sample(|subject| *subject == what)
            })?;
            ensure!(
                expected.is_some_and(|(_, bounds)| bounds == b),
                "light points to the wrong {what:?}: {b:?}"
            );
        }
        let group = if tools { "tools" } else { "start" };
        let name = format!("{prefix}{group}-{:02}", step + 1);
        ensure!(
            self.update(cx, |s, _, _| s.opening_copy().is_some_and(
                |(_, title, copy)| {
                    !title.contains(['？', '?']) && copy.lines().all(|line| line.ends_with('。'))
                }
            ))?,
            "incomplete explanation at {name}"
        );
        self.frame(&name, cx).await?;
        self.reading_scales(&name, cx)?;
        let (_, pos, max) = self.update(cx, |s, _, _| s.opening_reading())?;
        ensure!(pos.abs() < 1., "scrolled on entry {name}: {pos}");
        if max > 1. && (tools || step > 0) {
            self.key("end", cx)?;
            self.ready(cx).await?;
            let (_, end, _) = self.update(cx, |s, _, _| s.opening_reading())?;
            ensure!((end - max).abs() < 1., "end of {name} is unreachable");
            self.frame(&format!("{name}-bottom"), cx).await?;
            self.key("home", cx)?;
            self.ready(cx).await?;
        }
        Ok(())
    }

    pub(super) async fn opening(&self, cx: &mut AsyncApp) -> Result<()> {
        let before = self.update(cx, |s, _, _| {
            (s.pid().to_owned(), s.ws.recent_projects.len())
        })?;
        ensure!(self.update(cx, |s, _, _| !s.prefs.welcome_seen
            && s.prefs.introductions.is_empty()
            && s.opening_snapshot().is_some())?);
        if let Some(movie) = &self.movie {
            return movie.record(self, before.1, cx).await;
        }
        for (i, (prefix, view)) in [("", (1280., 800.)), ("compact-", (724., 501.))]
            .into_iter()
            .enumerate()
        {
            capture::resize(self.h, view, cx).await?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| !s.prefs.voice.automatic
                && s.prefs.voice.volume == 25
                && s.speech.idle())?);
            capture::checked_click(self.h, "speech-buttons", 1, (12., 12.), cx)?;
            self.frame(&format!("{prefix}speech-level"), cx).await?;
            ensure!(self.update(cx, |s, _, _| s.speech.panel)?);
            use textflow_core::speech::Voice;
            for (model, index, expected) in [
                (2, Some(0), Voice::parse("kokoro_v1_zf_xiaobei").unwrap()),
                (2, Some(35), Voice::parse("kokoro_v1_bm_lewis").unwrap()),
                (0, None, Voice::Lvdou),
                (1, Some(4), Voice::KokoroMichael),
                (1, Some(3), Voice::KokoroSol),
                (1, Some(1), Voice::KokoroMale),
                (1, Some(0), Voice::KokoroFemale),
            ] {
                capture::checked_click(self.h, "guide-voice-model", model, (14., 12.), cx)?;
                self.ready(cx).await?;
                if let Some(index) = index {
                    self.click("guide-voice", 0, cx)?;
                    self.ready(cx).await?;
                    if index == 35 {
                        self.key("end", cx)?;
                        for _ in 0..12 {
                            self.ready(cx).await?;
                        }
                        self.frame(&format!("{prefix}speech-original"), cx).await?;
                    } else {
                        self.key("home", cx)?;
                        for _ in 0..index {
                            self.key("down", cx)?;
                        }
                    }
                    if index == 35 {
                        let option = self.visible_target("sheet-options", index, cx)?;
                        let menu = self.visible_target("sheet-menu", 0, cx)?;
                        ensure!(menu.contains(&option.center()), "last voice outside menu");
                        self.click("sheet-options", index, cx)?;
                    } else {
                        self.key("enter", cx)?;
                    }
                    self.ready(cx).await?;
                }
                ensure!(
                    self.update(cx, |s, _, _| s.speech.panel
                        && s.prefs.voice.speaker == expected
                        && crate::preferences::load().voice.speaker == expected
                        && s.speech.idle())?,
                    "voice selection did not persist {expected:?}"
                );
                if expected == Voice::KokoroSol {
                    self.frame(&format!("{prefix}speech-english"), cx).await?;
                }
            }
            capture::checked_click(self.h, "voice-rail", 0, (77., 14.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| (48..=52).contains(&s.prefs.voice.volume)
                    && s.speech.idle())?,
                "volume rail did not change the local gain"
            );
            let rail = self.visible_target("voice-rail", 0, cx)?;
            self.gesture(
                rail.center(),
                point(rail.left() + px(2.), rail.center().y),
                cx,
            )?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.prefs.voice.volume == 0 && s.speech.idle())?);
            self.key("r", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.speech.panel && s.speech.idle())?,
                "zero volume must not start synthesis"
            );
            self.update(cx, |s, _, cx| s.set_volume(25, cx))?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.key("-", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.prefs.voice.volume == 20
                && crate::preferences::load().voice.volume == 20
                && !s.speech.panel
                && s.speech.idle())?);
            self.key("=", cx)?;
            self.ready(cx).await?;
            capture::checked_click(self.h, "speech-buttons", 0, (12., 12.), cx)?;
            ensure!(self.update(cx, |s, _, _| !s.prefs.voice.automatic && !s.speech.idle())?);
            self.packaged_narration(cx).await?;
            self.key("m", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.prefs.voice.automatic
                && crate::preferences::load().voice.automatic)?);
            self.key("m", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| !s.prefs.voice.automatic
                && !crate::preferences::load().voice.automatic
                && s.speech.idle()
                && s.prefs.voice.volume == 25
                && s.opening_snapshot().is_some_and(|(_, n, _, _)| n == 0))?);
            self.key("ctrl-n", cx)?;
            self.key("f5", cx)?;
            self.key("right", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| {
                s.opening_snapshot().is_some_and(|(_, n, _, _)| n == 1)
                    && s.editor.is_none()
                    && s.busy.is_none()
            })?);
            self.welcome_motion(prefix, cx).await?;
            for n in 0..12 {
                self.slide(false, n, prefix, cx).await?;
                if n == 10 && i == 1 {
                    self.update(cx, |_, w, cx| appearance::set_mode(Mode::Dark, w, cx))?;
                    self.frame("compact-dark-results", cx).await?;
                    self.update(cx, |_, w, cx| appearance::set_mode(Mode::Light, w, cx))?;
                }
                let action = if n == 11 {
                    "opening-tools"
                } else {
                    "opening-next"
                };
                if n == 11 && i == 1 {
                    self.key("shift-tab", cx)?;
                    self.frame("compact-opening-focus", cx).await?;
                    ensure!(
                        self.update(cx, |s, w, cx| s.opening_tools_focused(w, cx))?,
                        "Shift+Tab escaped the last visible tour action"
                    );
                    self.key("tab", cx)?;
                    self.key("shift-tab", cx)?;
                    ensure!(
                        self.update(cx, |s, w, cx| s.opening_tools_focused(w, cx))?,
                        "Tab order did not wrap inside the guide"
                    );
                    self.key("enter", cx)?;
                } else {
                    capture::checked_click(self.h, action, 0, (24., 20.), cx)?;
                }
                self.ready(cx).await?;
            }
            for n in 0..9 {
                self.slide(true, n, prefix, cx).await?;
                if n == 0 {
                    capture::checked_click(self.h, "opening-spot", 0, (12., 12.), cx)?;
                    self.ready(cx).await?;
                    ensure!(self.update(cx, |s, _, _| {
                        s.opening_snapshot().is_some_and(|(_, n, _, _)| n == 0)
                    })?);
                }
                self.key("enter", cx)?;
                self.ready(cx).await?;
            }
            ensure!(self.update(cx, |s, _, _| {
                s.opening_snapshot()
                    .is_some_and(|(extra, n, count, _)| !extra && n + 1 == count)
                    && s.prefs.introductions.is_empty()
                    && before == (s.pid().to_owned(), s.ws.recent_projects.len())
            })?);
            if i == 0 {
                self.key("escape", cx)?;
                self.ready(cx).await?;
                self.coach_collapsed(cx)?;
                self.frame("opening-dismissed", cx).await?;
                ensure!(self.update(cx, |s, _, _| s.prefs.welcome_seen
                    && s.opening_snapshot().is_none())?);
                capture::checked_click(self.h, "coach-open", 0, (18., 18.), cx)?;
                self.ready(cx).await?;
                self.frame("opening-replay", cx).await?;
                self.coach_card_button("opening-replay", cx)?;
            }
        }
        self.open_first_form(cx).await?;
        ensure!(self.update(cx, |s, _, _| {
            s.opening_snapshot().is_none()
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "新建项目")
                && s.ws.recent_projects.len() == before.1
        })?);
        self.frame("opening-to-case", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.editor.is_none()
            && s.coach.welcome
            && s.opening_snapshot().is_none()
            && s.prefs.welcome_seen
            && s.prefs.introductions.is_empty()
            && before == (s.pid().to_owned(), s.ws.recent_projects.len()))?);
        self.frame("opening-cancelled", cx).await?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (18., 18.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("opening-replay", cx)?;
        self.ready(cx).await?;
        // Take the direct route this time. No detours through the exercise list.
        for i in 0..12 {
            ensure!(self.update(cx, |s, _, _| {
                s.opening_snapshot()
                    .is_some_and(|(extra, n, _, _)| !extra && n == i)
            })?);
            self.key("enter", cx)?;
            self.ready(cx).await?;
        }
        self.visit_frame("00-create", None, cx).await?;
        ensure!(self.update(cx, |s, _, _| s.speech.idle() && !s.prefs.voice.automatic)?);
        capture::checked_click(self.h, "speech-buttons", 1, (12., 12.), cx)?;
        self.frame("orb-speech-level", cx).await?;
        ensure!(self.update(cx, |s, _, _| s.speech.panel && s.speech.idle())?);
        capture::checked_click(self.h, "speech-buttons", 1, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| !s.speech.panel)?);
        capture::checked_click(self.h, "speech-buttons", 0, (12., 12.), cx)?;
        ensure!(self.update(cx, |s, _, _| !s.speech.idle())?);
        self.packaged_narration(cx).await?;
        self.click_project_entry(cx).await?;
        self.first_visit_case(before.1, cx).await
    }
}
