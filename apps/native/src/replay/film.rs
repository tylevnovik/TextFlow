//! Optional, deterministic native film. Use the existing first-visit actions,
//! assertions and fresh project. Render each frame directly from the window.
//! Only the replay driver advances the reading cursor or dispatches clicks.
use super::*;
use std::{cell::Cell, io::Write as _, time::Instant};

pub(super) struct Movie {
    initial: Instant,
    tick: Cell<u64>,
    fps: u64,
    desktop: bool,
}

impl Drop for Movie {
    fn drop(&mut self) {
        capture::set_frame_time(None);
    }
}

impl Movie {
    pub(super) fn requested() -> Option<Self> {
        let mode = std::env::var("TEXTFLOW_CAPTURE_WELCOME_MOVIE").ok()?;
        if !matches!(mode.as_str(), "1" | "check" | "desktop") {
            return None;
        }
        let initial = Instant::now();
        capture::set_frame_time(Some(initial));
        Some(Self {
            initial,
            tick: Cell::new(0),
            fps: if mode == "check" { 2 } else { 30 },
            desktop: mode == "desktop",
        })
    }

    /// The default movie holds one viewport through import, statistics,
    /// exports and a new analysis without coaching. A separate wide opening
    /// is useful for closely inspecting the writing and button transitions.
    pub(super) async fn record(&self, host: &Host, before: usize, cx: &mut AsyncApp) -> Result<()> {
        let view = if self.desktop {
            (1280., 800.)
        } else {
            (724., 501.)
        };
        capture::resize(host.h, view, cx).await?;
        fs::create_dir_all(host.output.join("welcome-motion"))?;
        host.ready(cx).await?;
        for page in 0..12 {
            let (title, copy) = host.update(cx, |s, _, _| -> Result<_> {
                ensure!(
                    s.opening_snapshot()
                        .is_some_and(|(extra, n, _, _)| !extra && n == page)
                );
                ensure!(s.editor.is_none() && s.ws.recent_projects.len() == before);
                let (_, name, sentence) = s.opening_copy().context("missing tour copy")?;
                Ok((name, sentence))
            })??;
            self.take(
                host,
                &format!("start-{:02}", page + 1),
                reading_time(title, copy) + if page == 0 { 5600 } else { 0 },
                cx,
            )?;
            if host.update(cx, |s, _, _| s.opening_reading().2 > 1.)? {
                host.key("end", cx)?;
                host.ready(cx).await?;
                self.wait(host, 5200, cx)?;
            }
            self.press(host, "opening-next", 0, cx).await?;
        }
        ensure!(host.update(cx, |s, _, _| s.page == Page::Projects
            && s.editor.is_none()
            && s.ws.recent_projects.len() == before)?);
        host.visit_frame("00-create", None, cx).await?;
        host.click_project_entry(cx).await?;
        if self.desktop {
            self.read_case(host, "project-name", cx).await?;
            self.read_case(host, "project-starter", cx).await?;
            self.action(host, "01-name", cx)?;
        } else {
            host.first_visit_case(before, cx).await?;
        }
        self.chapter(host, "end")
    }

    pub(super) async fn read_case(&self, host: &Host, id: &str, cx: &mut AsyncApp) -> Result<()> {
        let (title, copy) = host.update(cx, |s, _, _| s.short_story())?;
        self.take(
            host,
            &format!("reading-{id}"),
            reading_time(&title, &copy),
            cx,
        )?;
        if matches!(id, "text-file" | "nested-list") {
            self.press(host, "short-contrast", 1, cx).await?;
            let (new_title, alternate) = host.update(cx, |s, _, _| s.short_story())?;
            ensure!(title == new_title && copy != alternate);
            self.take(
                host,
                &format!("reading-{id}-alternate"),
                reading_time(&title, &alternate),
                cx,
            )?;
        }
        self.press(host, "short-next", 0, cx).await
    }

    pub(super) fn action(&self, host: &Host, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let time = match name {
            "17-finished" => 3300,
            "09-full-24" | "11-full-25" => 13800,
            _ => {
                let (title, copy) = host.update(cx, |s, _, _| s.short_story())?;
                reading_time(&title, &copy).max(5800)
            }
        };
        self.take(host, &format!("case-{name}"), time, cx)
    }

    fn chapter(&self, host: &Host, label: &str) -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(host.output.join("chapters.tsv"))?;
        writeln!(file, "{}\t{}\t{label}", self.tick.get(), self.fps)?;
        Ok(())
    }

    pub(super) fn take(&self, host: &Host, label: &str, ms: u64, cx: &mut AsyncApp) -> Result<()> {
        self.chapter(host, label)?;
        self.wait(host, ms, cx)
    }

    pub(super) fn wait(&self, host: &Host, ms: u64, cx: &mut AsyncApp) -> Result<()> {
        let dir = host.output.join("welcome-motion");
        for _ in 0..(ms * self.fps).div_ceil(1000) {
            let tick = self.tick.get();
            capture::save_frame(host.h, dir.join(format!("frame-{tick:05}.png")), cx)?;
            self.tick.set(tick + 1);
            capture::set_frame_time(Some(
                self.initial + Duration::from_nanos((tick + 1) * 1_000_000_000 / self.fps),
            ));
        }
        Ok(())
    }

    /// Record the real component's hover, press and release. These pointer
    /// events are only for the isolated test window, never the system mouse.
    async fn press(&self, host: &Host, id: &str, index: usize, cx: &mut AsyncApp) -> Result<()> {
        let at = host.visible_target(id, index, cx)?.center();
        let send = |event: capture::Pointer, position, cx: &mut AsyncApp| {
            cx.update(|cx| {
                host.h.update(cx, |_, w, cx| {
                    event.dispatch(position, w, cx);
                    w.draw(cx).clear(cx);
                })
            })
        };
        send(capture::Pointer::Move, at, cx)?;
        self.wait(host, 330, cx)?;
        send(capture::Pointer::Down, at, cx)?;
        self.wait(host, 210, cx)?;
        send(capture::Pointer::Up, at, cx)?;
        send(capture::Pointer::Move, point(px(1.), px(1.)), cx)?;
        host.ready(cx).await
    }
}

fn reading_time(title: &str, body: &str) -> u64 {
    let length = title
        .chars()
        .chain(body.chars())
        .filter(|c| !c.is_whitespace())
        .count();
    (1600 + 185 * length as u64).clamp(6200, 26500)
}
