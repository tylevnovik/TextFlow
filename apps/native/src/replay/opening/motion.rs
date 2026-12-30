//! Capture time is deterministic, including when rendering is slower than playback.
use super::*;
use crate::coach::Subject;
use std::time::Instant;

struct Clock;
impl Drop for Clock {
    fn drop(&mut self) {
        capture::set_frame_time(None);
    }
}

impl Host {
    // Enter from page two, so the first painted frame is on the controlled
    // clock. Never skip a real key event or a workbench state transition.
    pub(super) async fn welcome_motion(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        let _clock = Clock;
        let base = Instant::now();
        let at = |ms| capture::set_frame_time(Some(base + Duration::from_millis(ms)));
        let draw = |frames: &[(u64, &str)], cx: &mut AsyncApp| -> Result<()> {
            for &(when, name) in frames {
                at(when);
                capture::save_frame(self.h, self.output.join(format!("{prefix}{name}.png")), cx)?;
            }
            Ok(())
        };
        at(0);
        self.update(cx, |_, w, cx| appearance::set_motion(Motion::Full, w, cx))?;
        self.key("left", cx)?;
        self.ready(cx).await?;
        draw(
            &[
                (450, "welcome-0450"),
                (1200, "welcome-1200"),
                (2650, "welcome-2650"),
                (4250, "welcome-4250"),
                (5700, "welcome-5700"),
                (11000, "welcome-complete"),
            ],
            cx,
        )?;
        at(11500);
        self.key("right", cx)?;
        self.ready(cx).await?;
        draw(
            &[
                (11900, "read-title"),
                (13400, "read-first-line"),
                (23000, "read-all"),
            ],
            cx,
        )?;
        // Reading is under the user's control, even while a stroke is
        // unfinished. Click the live button before the first glyph is done.
        at(23200);
        for expected in [true, false] {
            capture::checked_click(self.h, "opening-pace", 0, (21., 15.), cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.opening_reading().0)? == expected);
        }
        at(23500);
        self.key("left", cx)?;
        self.ready(cx).await?;
        at(23600);
        capture::checked_click(self.h, "opening-next", 0, (24., 20.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                s.opening_snapshot().is_some_and(|(_, n, _, _)| n == 1)
            })?,
            "a running entrance swallowed the next button"
        );
        at(24500);
        self.update(cx, |_, w, cx| {
            appearance::set_motion(Motion::Reduced, w, cx)
        })?;
        self.key("left", cx)?;
        self.ready(cx).await?;
        self.frame(&format!("{prefix}welcome-still"), cx).await?;
        // The two glass buttons at the edges reflect the pointer and animate
        // separately. Compare every pixel across the word, title and copy.
        let read = |name: &str| -> Result<_> {
            let path = self.output.join(format!("{prefix}{name}.png"));
            let mut image = ::image::open(path)?;
            let (width, height) = (image.width(), image.height());
            Ok(image.crop(0, height * 15 / 100, width, height * 64 / 100))
        };
        ensure!(
            read("welcome-0450")? != read("welcome-1200")?
                && read("welcome-1200")? != read("welcome-2650")?
                && read("read-title")? != read("read-first-line")?
                && read("read-first-line")? != read("read-all")?,
            "handwriting or staggered text did not advance"
        );
        ensure!(
            read("welcome-complete")? == read("welcome-still")?,
            "reduced motion should show the complete welcome on entry"
        );
        Ok(())
    }
    pub(super) async fn open_first_form(&self, cx: &mut AsyncApp) -> Result<()> {
        let _clock = Clock;
        let base = Instant::now();
        capture::set_frame_time(Some(base));
        self.update(cx, |_, w, cx| appearance::set_motion(Motion::Full, w, cx))?;
        capture::checked_click(self.h, "opening-next", 0, (24., 20.), cx)?;
        self.ready(cx).await?;
        for ms in [40, 190, 700, 1300, 1950, 2600, 3220, 3820] {
            capture::set_frame_time(Some(base + Duration::from_millis(ms)));
            self.frame(&format!("compact-handoff-{ms:03}"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_none()
                    && s.page == Page::Projects
                    && s.short_current_target()
                        == Some(Subject::Control("create".into())))?,
                "the opening must stop at the visible new project button"
            );
        }
        let pointer = |cx: &mut AsyncApp| {
            self.update(cx, |_, _, cx| {
                cx.global::<capture::Preview>()
                    .rects
                    .get("coach-pointer")
                    .and_then(|v| v.first())
                    .copied()
            })
        };
        ensure!(
            pointer(cx)?.is_none(),
            "settled guide must clear the moving pointer"
        );
        self.coach_card_button("short-pointer", cx)?;
        self.ready(cx).await?;
        capture::set_frame_time(Some(base + Duration::from_millis(4970)));
        self.frame("compact-pointer-replay", cx).await?;
        self.coach_card_button("short-pointer", cx)?;
        self.frame("compact-pointer-paused", cx).await?;
        let frozen = pointer(cx)?.context("missing pointer in paused replay")?;
        capture::set_frame_time(Some(base + Duration::from_millis(8500)));
        self.frame("compact-pointer-still", cx).await?;
        ensure!(pointer(cx)? == Some(frozen), "pointer moved while paused");
        self.coach_card_button("short-pointer", cx)?;
        self.ready(cx).await?;
        capture::set_frame_time(Some(base + Duration::from_millis(9670)));
        self.frame("compact-pointer-arrival", cx).await?;
        let button = self
            .update(cx, |s, _, _| s.orb_control_bounds("create"))?
            .context("new project button")?;
        ensure!(
            pointer(cx)?.is_some_and(|p| button.contains(&p.origin))
                && self.update(cx, |s, _, _| s.editor.is_none())?,
            "location hint missed or submitted the real button"
        );
        self.update(cx, |_, w, cx| {
            appearance::set_motion(Motion::Reduced, w, cx)
        })?;
        self.ready(cx).await?;
        ensure!(pointer(cx)?.is_none());
        self.click_project_entry(cx).await
    }
}
