//! Keep the pointer on the initiating control. Host::frame moves it aside,
//! which hides delayed tooltips that can leak through an overlay.
use super::*;
use shell::Confirm;
use std::fmt::Write as _;

impl Host {
    fn guide_unobscured(&self, cx: &mut AsyncApp) -> Result<()> {
        let ball = self.visible_target("coach-open", 0, cx)?;
        self.update(cx, |_, _, cx| -> Result<()> {
            let rects = &cx.global::<capture::Preview>().rects;
            let protected = rects
                .get("orb-reading-areas")
                .context("missing bounds of guide text")?;
            ensure!(protected.iter().any(|area| area.size.height > px(150.)));
            for area in protected {
                ensure!(
                    !ball.intersects(area),
                    "orb {ball:?} covers guide content {area:?}"
                );
            }
            Ok(())
        })?
    }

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

    pub(super) async fn settle_confirmation(&self, opening: bool, cx: &mut AsyncApp) -> Result<()> {
        // Dialog::active changes at the gesture, before the pixels settle.
        // The pinned glass Dialog uses notice::rise on entry and its own exit.
        if !cx.update(|cx| cx.reduce_motion()) {
            let duration = if opening { 390 } else { 125 };
            cx.background_executor()
                .timer(Duration::from_millis(duration))
                .await;
        }
        // Draw once before modal_probe checks the next frame, keeping the
        // pointer on the initiating control for the tooltip checks.
        self.ready(cx).await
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
                let probes = &mut cx.global_mut::<capture::Preview>().rects;
                probes.remove(key);
                let previous = probes.remove("dialog-actions");
                w.refresh();
                w.draw(cx).clear(cx);
                let probes = &cx.global::<capture::Preview>().rects;
                let actions = probes.get("dialog-actions");
                if state == "confirm" {
                    ensure!(
                        actions.is_some_and(|buttons| buttons.len() == 2)
                            && actions == previous.as_ref(),
                        "Confirmation buttons missing or still moving in {name}"
                    );
                } else if state == "closed" {
                    ensure!(actions.is_none(), "Confirmation still drawn in {name}");
                }
                let rects = probes.get(key).context("Missing modal background")?.clone();
                ensure!(!rects.is_empty(), "Empty background in {name}");
                let check_tip = matches!(state, "hover" | "foreground-tip");
                if check_tip || (screenshots && !state.starts_with("after-")) {
                    let image = w.render_to_image()?;
                    image.save(self.output.join(format!("{name}.png")))?;
                    // The light compact tooltip can flip to the left at the
                    // right window edge. Retain both frames for visual review.
                    if check_tip && name.starts_with("wide-") {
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
                    if compact {
                        self.key("ctrl-shift-m", cx)?;
                    } else {
                        self.click("resource-open", 0, cx)?;
                    }
                    for _ in 0..200 {
                        if self.update(cx, |s, _, _| s.monitor.sampled())? {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await;
                    }
                    ensure!(
                        self.update(cx, |s, _, _| s.monitor.sampled() && !s.accepts_files())?,
                        "Missing live resource readings or workflow projection"
                    );
                    sample("resources", cx)?;
                    self.key("enter", cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.monitor.sampled())?,
                        "Pressing Enter outside the input must not apply a reserve"
                    );
                    self.modal_drop(cx)?;
                    self.update(cx, |s, w, cx| {
                        let panel = s.monitor.panel.as_ref().unwrap();
                        panel.input.update(cx, |i, cx| i.set_value("0", w, cx));
                    })?;
                    self.click("resource-controls", 6, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.prefs.reserve_mib.is_none())?,
                        "Bad reserve persisted"
                    );
                    sample("reserve-error", cx)?;
                    self.update(cx, |s, w, cx| {
                        let panel = s.monitor.panel.as_ref().unwrap();
                        panel.input.update(cx, |i, cx| i.set_value("1.5", w, cx));
                    })?;
                    self.click("resource-controls", 6, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.prefs.reserve_mib == Some(1536))?
                            && preferences::load().reserve_mib == Some(1536),
                        "Custom reserve was not persisted"
                    );
                    sample("reserve-custom", cx)?;
                    // An existing file cannot serve as a workspace directory.
                    // Simulate a failed preference write only for this action.
                    self.update(cx, |s, w, cx| {
                        let directory = s.workspace_dir.clone();
                        s.workspace_dir = directory.join("native-preferences.json");
                        s.reserve_change(true, w, cx);
                        s.workspace_dir = directory;
                    })?;
                    ensure!(
                        self.update(cx, |s, _, _| s.prefs.reserve_mib.is_none()
                            && s.monitor.panel.as_ref().is_some_and(|panel| panel
                                .error
                                .as_deref()
                                .is_some_and(|e| e.contains("仅在当前会话生效"))))?
                            && preferences::load().reserve_mib == Some(1536),
                        "A failed write must be visible in the monitor and leave saved settings intact"
                    );
                    // Exercise a real zero-headroom decision without taking
                    // RAM away from other applications or running a workflow.
                    self.update(cx, |s, w, cx| {
                        let total = s.live_budget().unwrap().memory.unwrap().total_bytes;
                        let reserve = (total / textflow_core::resources::MIB - 1) as f64 / 1024.;
                        let panel = s.monitor.panel.as_ref().unwrap();
                        panel
                            .input
                            .update(cx, |i, cx| i.set_value(reserve.to_string(), w, cx));
                    })?;
                    self.click("resource-controls", 6, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s
                            .live_budget()
                            .is_ok_and(|b| b.usable_bytes == Some(0))
                            && s.monitor.panel.as_ref().is_some_and(|p| p.error.is_none()))?,
                        "Expected no available analysis memory after large reserve"
                    );
                    self.key("escape", cx)?;
                    self.key("f5", cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.monitor.panel.is_some()
                            && s.busy.is_none()
                            && s.graph.checking.is_none())?,
                        "F5 under the reserve should lead directly to the resource monitor without queuing inspection or running"
                    );
                    for _ in 0..200 {
                        if self.update(cx, |s, _, _| s.monitor.sampled())? {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await;
                    }
                    ensure!(
                        self.update(cx, |s, _, _| s.monitor.sampled())?,
                        "Missing low memory forecast"
                    );
                    sample("reserve-blocked", cx)?;
                    self.click("resource-controls", 3, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.prefs.reserve_mib.is_none())?
                            && preferences::load().reserve_mib.is_none(),
                        "Auto reserve was not restored"
                    );
                    self.update(cx, |s, _, cx| {
                        s.monitor
                            .panel
                            .as_mut()
                            .unwrap()
                            .scroll
                            .set_offset(point(px(0.), px(-600.)));
                        cx.notify();
                    })?;
                    sample("resources-plan", cx)?;
                    self.key("escape", cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.monitor.panel.is_none()
                            && s.accepts_files()
                            && s.import.paths.is_empty())?,
                        "Monitor failed to restore overview or accepted a background drop"
                    );
                    sample("after-resources", cx)?;
                }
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
                if page == Page::Overview {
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
                self.guide_unobscured(cx)?;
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
                self.guide_unobscured(cx)?;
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
                self.settle_confirmation(true, cx).await?;
                sample("confirm", cx)?;
                self.key("escape", cx)?;
                self.settle_confirmation(false, cx).await?;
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
        // The saved profile may expect a different set of columns. Our CSV
        // has id/title/text. A zero-row preview must first open field repair.
        if self.update(cx, |s, _, _| s.import.blocked_file().is_some())? {
            self.click("confirm-import", 0, cx)?;
            self.frame("compact-tutorial-import-mapping", cx).await?;
            let slots = self.update(cx, |s, _, _| {
                textflow_core::ingest::mapping_slots(&s.import.template)
            })?;
            self.enter("body", "text", cx)?;
            for (i, slot) in slots.iter().enumerate() {
                let source = match field(slot, "target_field") {
                    "doc_id" => "id",
                    "title" => "title",
                    "raw_text" => "text",
                    "extra_metadata" if field(slot, "source_field") == "source_url" => "",
                    _ => continue,
                };
                self.enter(&format!("source-{i}"), source, cx)?;
            }
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.import.active
                    && s.import.blocked_file().is_none()
                    && !s.confirm.active())?,
                "mapping repair failed to prepare an append preview"
            );
        }
        let (id, documents, preview) = self.update(cx, |s, _, _| -> Result<_> {
            Ok((
                s.pid().to_owned(),
                s.ws.corpus.len(),
                s.import.confirmation()?,
            ))
        })??;
        ensure!(
            documents > 0,
            "append confirmation needs an existing corpus"
        );
        self.click("confirm-import", 0, cx)?;
        self.frame("compact-tutorial-import-warning", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == id
                && s.ws.corpus.len() == documents
                && s.confirm.active()
                && s.import.active
                && s.busy.is_none())?,
            "append to an existing corpus was not held for confirmation"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.confirm.active()
                && s.import.active
                && s.import.confirmation().is_ok_and(|v| v == preview)
                && s.pid() == id
                && s.ws.corpus.len() == documents)?,
            "declining an append changed the project or its preview"
        );
        self.click("back-corpus", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus && !s.import.active)?,
            "could not cancel the import preview"
        );
        self.update(cx, |s, w, cx| {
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
