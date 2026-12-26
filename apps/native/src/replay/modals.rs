//! Keep the pointer on the initiating control. Host::frame moves it aside,
//! which hides delayed tooltips that can leak through an overlay.
use super::*;
use shell::Confirm;
use std::fmt::Write as _;

impl Host {
    fn modal_drop(&self, cx: &mut AsyncApp) -> Result<()> {
        // Outside the dialog but inside the document on both window sizes.
        let position = self.update(cx, |_, w, _| {
            point(w.viewport_size().width - px(46.), px(130.))
        })?;
        let path = self.output.join("modal-drop.csv");
        fs::write(&path, include_str!("../../../../fixtures/native-smoke.csv"))?;
        for event in [
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![path].into()),
            },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
        ] {
            capture::file_drop(self.h, event, cx)?;
        }
        Ok(())
    }

    async fn wait_for_tip(&self, cx: &mut AsyncApp) {
        // GPUI uses a real 500 ms timer, independent of the glass animation clock.
        cx.background_executor()
            .timer(Duration::from_millis(700))
            .await;
    }

    fn modal_probe(
        &self,
        key: &str,
        name: &str,
        state: &str,
        screenshots: bool,
        cx: &mut AsyncApp,
    ) -> Result<(Vec<Bounds<Pixels>>, f32)> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<_> {
                cx.global_mut::<capture::Preview>().rects.remove(key);
                w.refresh();
                w.draw(cx).clear(cx);
                let rects = cx
                    .global::<capture::Preview>()
                    .rects
                    .get(key)
                    .context("Missing modal background")?
                    .clone();
                ensure!(!rects.is_empty(), "Empty background in {name}");
                let check_tip = matches!(state, "hover" | "foreground-tip");
                if check_tip || (screenshots && !state.starts_with("after-")) {
                    let image = w.render_to_image()?;
                    image.save(self.output.join(format!("{name}.png")))?;
                    if check_tip {
                        // These are dark, wide frames. White tooltip text
                        // stands out against both the mask and header.
                        let mouse = w.mouse_position();
                        let scale = w.scale_factor();
                        let x = (f32::from(mouse.x) * scale) as u32;
                        let y = (f32::from(mouse.y) * scale) as u32;
                        let mut white = 0;
                        for j in y..(y + (24. * scale) as u32).min(image.height()) {
                            for i in x..(x + (105. * scale) as u32).min(image.width()) {
                                let p = image.get_pixel(i, j);
                                if p[0].min(p[1]).min(p[2]) > 200 {
                                    white += 1;
                                }
                            }
                        }
                        ensure!(
                            (white > 10) == (state == "foreground-tip"),
                            "Unexpected tooltip in {name} ({white} white pixels)"
                        );
                    }
                }
                Ok((rects, w.scale_factor()))
            })
        })?
    }

    pub(super) async fn modals(&self, screenshots: bool, cx: &mut AsyncApp) -> Result<()> {
        let mut report = String::from("scenario,scale,left,top,width,height,drift_px\n");
        let mut worst = 0_f32;
        for compact in [false, true] {
            let (prefix, dims, mode, material, motion) = if compact {
                (
                    "compact",
                    (760., 548.),
                    Mode::Light,
                    Surface::Solid,
                    Motion::Reduced,
                )
            } else {
                (
                    "wide",
                    (1296., 832.),
                    Mode::Dark,
                    Surface::Glass,
                    Motion::Full,
                )
            };
            self.update(cx, |s, w, cx| {
                appearance::set_mode(mode, w, cx);
                appearance::set_material(material, w, cx);
                appearance::set_motion(motion, w, cx);
                s.go(Page::Overview, w, cx);
            })?;
            capture::resize(self.h, dims, cx).await?;
            self.ready(cx).await?;
            if compact {
                self.update(cx, |s, _, cx| {
                    s.scroll.set_offset(point(px(0.), px(-80.)));
                    cx.notify();
                })?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.scroll.offset().y < px(0.))?,
                    "Compact overview did not scroll"
                );
            }
            for page in [Page::Overview, Page::Corpus] {
                let (key, page_name) = if page == Page::Overview {
                    ("overview-sections", "home")
                } else {
                    self.update(cx, |s, w, cx| s.go(Page::Corpus, w, cx))?;
                    self.ready(cx).await?;
                    ("corpus-view", "corpus")
                };
                let mut baseline: Option<Vec<Bounds<Pixels>>> = None;
                let mut sample = |state: &str, cx: &mut AsyncApp| -> Result<()> {
                    let name = format!("{prefix}-{page_name}-{state}");
                    let (rects, scale) = self.modal_probe(key, &name, state, screenshots, cx)?;
                    let before = baseline.get_or_insert_with(|| rects.clone());
                    ensure!(
                        rects.len() == before.len(),
                        "Background sections changed with {name}"
                    );
                    let mut drift = 0_f32;
                    for (old, new) in before.iter().zip(&rects) {
                        for d in [
                            old.left() - new.left(),
                            old.top() - new.top(),
                            old.right() - new.right(),
                            old.bottom() - new.bottom(),
                        ] {
                            drift = drift.max(f32::from(d).abs() * scale);
                        }
                    }
                    worst = worst.max(drift);
                    let b = rects[0];
                    writeln!(
                        report,
                        "{name},{scale},{},{},{},{},{drift}",
                        f32::from(b.left()),
                        f32::from(b.top()),
                        f32::from(b.size.width),
                        f32::from(b.size.height)
                    )?;
                    Ok(())
                };
                sample("before", cx)?;
                self.update(cx, |s, _, cx| {
                    s.busy = Some(Op::LoadWorkspace);
                    cx.notify();
                })?;
                sample("busy", cx)?;
                ensure!(
                    self.update(cx, |s, _, _| !s.accepts_files())?,
                    "Busy page accepts drops"
                );
                self.update(cx, |s, _, cx| {
                    s.busy = None;
                    cx.notify();
                })?;
                sample("after-busy", cx)?;
                if page == Page::Overview {
                    self.click("page-bar", 3, cx)?;
                } else {
                    self.key("ctrl-p", cx)?;
                }
                ensure!(
                    self.update(cx, |s, _, _| s.find.is_some() && !s.accepts_files())?,
                    "Finder did not block drops"
                );
                sample("find", cx)?;
                if page == Page::Overview && !compact {
                    self.wait_for_tip(cx).await;
                    sample("hover", cx)?;
                    cx.update(|cx| {
                        self.h.update(cx, |_, w, cx| -> Result<()> {
                            let close = capture::check_target("find-header", 1, (12., 12.), w, cx)?;
                            capture::Pointer::Move.dispatch(close.center(), w, cx);
                            w.draw(cx).clear(cx);
                            Ok(())
                        })
                    })??;
                    self.wait_for_tip(cx).await;
                    sample("foreground-tip", cx)?;
                }
                self.modal_drop(cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s.find.is_some()
                        && s.import.paths.is_empty()
                        && !s.import.active
                        && s.busy.is_none())?,
                    "Drop through the finder changed the draft"
                );
                self.key("escape", cx)?;
                sample("after-find", cx)?;
                self.key("f1", cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s.guide.is_some() && !s.accepts_files())?,
                    "Guide did not block drops"
                );
                sample("guide", cx)?;
                self.key("escape", cx)?;
                if page == Page::Overview {
                    self.click("page-bar", 4, cx)?;
                } else {
                    self.key("enter", cx)?;
                }
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_some() && !s.accepts_files())?,
                    "Editor did not block drops"
                );
                sample("edit", cx)?;
                self.key("f1", cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s.guide.is_some() && s.editor.is_some())?,
                    "Guide did not cover editor"
                );
                sample("help", cx)?;
                self.key("escape", cx)?;
                self.key("escape", cx)?;
                sample("after-edit", cx)?;
                if page == Page::Overview {
                    self.update(cx, |s, w, cx| s.project_info(w, cx))?;
                    sample("details", cx)?;
                    self.key("escape", cx)?;
                }
                self.update(cx, |s, w, cx| {
                    s.ask(
                        Question::new("运行工作流？", "请确认当前项目。", "运行"),
                        Confirm::Run,
                        w,
                        cx,
                    )
                })?;
                ensure!(
                    self.update(cx, |s, _, _| s.confirm.active() && !s.accepts_files())?,
                    "Confirmation did not block drops"
                );
                sample("confirm", cx)?;
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.page == page && s.accepts_files())?,
                    "Drop target was not restored"
                );
                sample("closed", cx)?;
            }
        }
        fs::write(self.output.join("modal-layout.csv"), report)?;
        self.modal_drop(cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active && s.import.paths.len() == 1)?,
            "Drop did not open a preview after closing"
        );
        self.update(cx, |s, w, cx| {
            s.import.discard();
            appearance::set_material(Surface::Glass, w, cx);
            s.go(Page::Overview, w, cx);
        })?;
        ensure!(
            worst < 0.01,
            "Modal moved the background by {worst:.3} physical pixels"
        );
        Ok(())
    }
}
