//! Render at other pixel densities using GPUI's test-only scale override.
//! Use only scales that fit in the real display's render target. Restore the
//! native scale, hitboxes and text layout before continuing the interaction.
use super::*;

impl Host {
    pub(in crate::replay) fn reading_scales(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let key = name.strip_prefix("compact-").unwrap_or(name);
        if !matches!(
            key,
            "start-01"
                | "start-02"
                | "start-08"
                | "start-10"
                | "start-12"
                | "reading-07-nested-list"
                | "reading-11-preview-text"
                | "reading-16-segmented"
                | "reading-21-documents"
                | "reading-29-export-format"
        ) || std::env::var("TEXTFLOW_CAPTURE_SCALE").as_deref() != Ok("1")
        {
            return Ok(());
        }
        let out = self.output.join("scales");
        fs::create_dir_all(&out)?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                let native = w.scale_factor();
                let viewport = w.viewport_size();
                let draw = |scale: f32, w: &mut Window, cx: &mut App| {
                    w.set_scale_factor(scale);
                    for _ in 0..3 {
                        w.draw(cx).clear(cx);
                    }
                };
                let result = (|| -> Result<()> {
                    for pct in [100, 125, 150] {
                        let scale = pct as f32 / 100.;
                        if scale >= native {
                            continue;
                        }
                        draw(scale, w, cx);
                        ensure!(
                            w.scale_factor() == scale && viewport == w.viewport_size(),
                            "invalid scale override for {name} at {pct}%"
                        );
                        let image = w.render_to_image()?;
                        let width = (f32::from(viewport.width) * scale).round() as u32;
                        let height = (f32::from(viewport.height) * scale).round() as u32;
                        ensure!(width <= image.width() && height <= image.height());
                        image::imageops::crop_imm(&image, 0, 0, width, height)
                            .to_image()
                            .save(out.join(format!("{name}-{pct}.png")))?;
                        // Evaluate adjacent padded text boxes at their actual
                        // device-pixel edge. E.g. 221.6 + 43.2 and 264.8 can
                        // differ in f32 despite painting on the same pixel.
                        let edge = |at: Pixels| (f32::from(at) * scale).round();
                        let rect = |key, index| capture::check_target(key, index, (8., 8.), w, cx);
                        if key.starts_with("start") {
                            let title = rect("opening-text", 2)?;
                            let body = rect("opening-text", 3)?;
                            ensure!(
                                rect("opening-skip", 0)?.bottom() <= title.top()
                                    && edge(title.bottom()) <= edge(body.top())
                                    && body.bottom() <= rect("opening-next", 0)?.top(),
                                "opening overlaps at {name}, {pct}%: {title:?} {body:?}"
                            );
                        } else {
                            let panel = rect("coach-panel", 0)?;
                            let ball = rect("coach-open", 0)?;
                            let focus = if matches!(
                                key,
                                "reading-07-nested-list" | "reading-11-preview-text"
                            ) {
                                rect("case-preview-row", 0)?
                            } else {
                                rect("case-focus", 0)?
                            };
                            let title = rect("short-title", 0)?;
                            let copy = rect("short-copy", 0)?;
                            let next = rect("short-next", 0)?;
                            ensure!(
                                !panel.intersects(&focus)
                                    && !ball.intersects(&focus)
                                    && title.is_contained_within(&panel)
                                    && copy.is_contained_within(&panel)
                                    && next.is_contained_within(&panel)
                                    && edge(title.bottom()) <= edge(copy.top())
                                    && !next.intersects(&copy)
                                    && !next.intersects(&title),
                                "case overlaps at {name}, {pct}%: {panel:?} {ball:?} {focus:?} {title:?} {copy:?} {next:?}"
                            );
                        }

                    }
                    Ok(())
                })();
                draw(native, w, cx);
                result
            })
        })?
    }
}
