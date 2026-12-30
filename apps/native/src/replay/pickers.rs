//! Exercise the long, grouped corpus filter on a deterministic animation
//! clock. Settled screenshots alone cannot detect a missing label mid-motion.
use super::*;
use corpus::Scope;
use std::time::Instant;

struct ResetClock;
impl Drop for ResetClock {
    fn drop(&mut self) {
        capture::set_frame_time(None);
    }
}

impl Host {
    fn picker_navigation(&self, cx: &mut AsyncApp) -> Result<()> {
        let ball = self.visible_target("coach-open", 0, cx)?;
        let (_, link) = self
            .update(cx, |s, _, _| {
                s.orb_control_sample(|what| {
                    matches!(what, crate::coach::Subject::Page(Page::Experiments))
                })
            })?
            .context("missing experiments navigation link")?;
        ensure!(
            !ball.intersects(&link),
            "the assistant blocks navigation: {ball:?} vs {link:?}"
        );
        Ok(())
    }

    pub(super) async fn pickers(&self, cx: &mut AsyncApp) -> Result<()> {
        let _clock = ResetClock;
        let start = Instant::now();
        let at = |ms| capture::set_frame_time(Some(start + Duration::from_millis(ms)));
        at(0);
        let newest = self
            .update(cx, |s, _, _| {
                s.ws.corpus
                    .years()
                    .iter()
                    .filter_map(|(y, _)| y.parse::<i64>().ok())
                    .max()
            })?
            .context("no year in the selected project")?;
        self.update(cx, |s, w, cx| {
            appearance::set_mode(Mode::Dark, w, cx);
            appearance::set_material(Surface::Glass, w, cx);
            appearance::set_motion(Motion::Full, w, cx);
            s.go(Page::Corpus, w, cx);
            s.import.scope = Scope::Year(newest);
            s.clear_query(w, cx);
            cx.notify();
        })?;
        capture::resize(self.h, (1296., 832.), cx).await?;
        self.ready(cx).await?;
        // Year choices are the last group in the menu, newest first.
        let (index, adjacent, oldest) = self.update(cx, |s, _, _| -> Result<_> {
            let pr = s.project().context("Missing teaching project")?;
            let choices = s.import.scope.choices(pr, &s.ws.corpus);
            let mut years =
                s.ws.corpus
                    .years()
                    .iter()
                    .filter_map(|(y, _)| y.parse::<i64>().ok())
                    .collect::<Vec<_>>();
            years.sort_unstable();
            ensure!(
                years.last() == Some(&newest) && years.len() > 2 && choices.len() > 12,
                "Missing long year filter"
            );
            Ok((
                choices.len() - years.len(),
                years[years.len() - 2],
                years[0],
            ))
        })??;
        at(1000);
        self.frame("closed", cx).await?;
        self.picker_navigation(cx)?;
        self.click("corpus-view", 0, cx)?;
        self.sample_opening("opening", Some(index), |ms| at(1000 + ms), cx)?;
        self.key("escape", cx)?;
        at(2300);
        self.frame("cancelled", cx).await?;
        self.expect_scope(Scope::Year(newest), cx)?;
        // Cancel in-flight, reopen before the spring settles, then choose
        // the neighbouring year. The checked row and hit target must agree.
        self.click("corpus-view", 0, cx)?;
        at(2350);
        self.key("escape", cx)?;
        at(2390);
        self.click("corpus-view", 0, cx)?;
        at(3000);
        self.frame("reopened", cx).await?;
        self.click("sheet-options", index + 1, cx)?;
        at(3700);
        self.frame("changed", cx).await?;
        self.expect_scope(Scope::Year(adjacent), cx)?;
        self.update(cx, |_, w, cx| {
            appearance::set_mode(Mode::Light, w, cx);
            appearance::set_motion(Motion::Reduced, w, cx);
        })?;
        capture::resize(self.h, (760., 548.), cx).await?;
        self.frame("compact", cx).await?;
        self.picker_navigation(cx)?;
        self.click("corpus-view", 0, cx)?;
        self.frame("compact-open", cx).await?;
        self.key("end", cx)?;
        self.frame("compact-last", cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.expect_scope(Scope::Year(oldest), cx)?;
        self.update(cx, |_, w, cx| {
            appearance::set_mode(Mode::Dark, w, cx);
            appearance::set_motion(Motion::Full, w, cx);
        })?;
        at(4600);
        self.frame("compact-oldest", cx).await?;
        self.click("corpus-view", 0, cx)?;
        self.sample_opening("last", None, |ms| at(4600 + ms), cx)?;
        self.key("escape", cx)?;
        at(5900);
        self.frame("oldest-cancel", cx).await?;
        self.expect_scope(Scope::Year(oldest), cx)?;
        self.update(cx, |_, w, cx| {
            appearance::set_mode(Mode::Light, w, cx);
            appearance::set_motion(Motion::Reduced, w, cx);
            appearance::set_material(Surface::Solid, w, cx)
        })?;
        self.ready(cx).await?;
        self.click("corpus-view", 0, cx)?;
        self.frame("compact-solid", cx).await?;
        self.key("home", cx)?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.expect_scope(Scope::All, cx)
    }

    fn sample_opening(
        &self,
        stem: &str,
        index: Option<usize>,
        at: impl Fn(u64),
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let mut data = String::from(
            "ms,scale,trigger_left,trigger_center_y,menu_left,menu_top,menu_width,menu_height,selected_row_left,selected_row_center_y,progress_width,progress_height,bright_label_pixels\n",
        );
        let mut anchor = None;
        let mut previous = None;
        for ms in (8..=200).step_by(8).chain([225, 260, 300, 360, 450, 650]) {
            at(ms);
            let line = cx.update(|cx| {
                self.h.update(cx, |_, w, cx| -> Result<_> {
                    w.refresh();
                    w.draw(cx).clear(cx);
                    let picture = w.render_to_image()?;
                    picture.save(self.output.join(format!("{stem}-{ms:03}.png")))?;
                    let v = cx.global::<capture::Preview>();
                    let trigger = v.rects["corpus-view"][0];
                    let (menu, progress) = v.menu.context("Missing glass menu")?;
                    let rows = &v.rects["sheet-options"];
                    let row = match index {
                        Some(i) => rows[i],
                        None => *rows.last().context("Missing last menu row")?,
                    };
                    let scale = w.scale_factor();
                    ensure!(
                        trigger == *anchor.get_or_insert(trigger),
                        "Opening changed trigger bounds at {ms} ms"
                    );
                    let drift = f32::from(row.center().y - trigger.center().y) * scale;
                    if index.is_some() {
                        ensure!(
                            drift.abs() <= 1.05,
                            "Filter row shifted {drift} device pixels at {ms} ms"
                        );
                    } else {
                        // The last choice cannot rest on a trigger near the top.
                        // It must track the expanding lower edge, starting at the button.
                        let expected =
                            f32::from(menu.bottom()) - (7. + f32::from(row.size.height) * 0.5);
                        let visual_y = f32::from(row.center().y);
                        ensure!(
                            visual_y <= f32::from(menu.bottom())
                                && visual_y >= f32::from(menu.top()),
                            "Last row escaped the menu at {ms} ms"
                        );
                        if ms == 650 {
                            ensure!(
                                (visual_y - expected).abs() * scale < 1.2,
                                "Wrong last row baseline"
                            );
                        }
                        let last_y = previous
                            .replace(visual_y)
                            .unwrap_or(f32::from(trigger.center().y));
                        ensure!(
                            (visual_y - last_y).abs() < 60.,
                            "Last row jumped at {ms} ms"
                        );
                    }
                    // Exclude adjacent rows, the caption, checkmark and chevron.
                    // The selected value is near white in the forced dark theme.
                    let y = f32::from(row.center().y);
                    let left = ((f32::from(menu.left()) + 36.) * scale) as u32;
                    let right =
                        (((f32::from(menu.left()) + 151.) * scale) as u32).min(picture.width());
                    let mut bright = 0;
                    for j in ((y - 11.) * scale) as u32
                        ..(((y + 11.) * scale) as u32).min(picture.height())
                    {
                        for i in left..right {
                            let pixel = picture.get_pixel(i, j);
                            if pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200 {
                                bright += 1;
                            }
                        }
                    }
                    ensure!(
                        bright as f32 >= 45. * scale * scale,
                        "Selected label disappeared at {ms} ms"
                    );
                    Ok(format!(
                        "{ms},{scale},{},{},{},{},{},{},{},{},{:.4},{:.4},{bright}\n",
                        f32::from(trigger.left()),
                        f32::from(trigger.center().y),
                        f32::from(menu.left()),
                        f32::from(menu.top()),
                        f32::from(menu.size.width),
                        f32::from(menu.size.height),
                        f32::from(row.left()),
                        f32::from(row.center().y),
                        progress.width,
                        progress.height
                    ))
                })
            })??;
            data.push_str(&line);
        }
        let file = if index.is_some() {
            "positions.csv"
        } else {
            "last-positions.csv"
        };
        fs::write(self.output.join(file), data)?;
        Ok(())
    }

    fn expect_scope(&self, expected: Scope, cx: &mut AsyncApp) -> Result<()> {
        let current = self.update(cx, |s, _, _| s.import.scope.clone())?;
        ensure!(
            current == expected,
            "Expected {expected:?}, got {current:?}"
        );
        Ok(())
    }
}
