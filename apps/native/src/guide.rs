//! Searchable, local field manual. Opening it never changes the workbench page,
//! grid query, workflow draft or project. Its input and scroll state are ephemeral.
use super::*;
mod manual;
mod view;
use manual::{chapters, results, topic};

pub struct Guide {
    pub(super) input: Entity<InputState>,
    query: String,
    words: Vec<String>,
    matches: Vec<usize>,
    active: usize,
    landing: usize,
    page: Page,
    suggest: bool,
    nav: UniformListScrollHandle,
    pub(super) reader: ScrollHandle,
    previous: Option<FocusHandle>,
    copied: Option<usize>,
}

impl Guide {
    fn select(&mut self, position: usize) {
        if position >= self.matches.len() {
            return;
        }
        self.active = position;
        self.nav.scroll_to_item(position, ScrollStrategy::Nearest);
        self.copied = None;
        reset(&self.reader);
    }
    fn search(&mut self, value: &str) {
        self.query = value.to_owned();
        self.words = value
            .split_whitespace()
            .take(16)
            .map(|w| w.to_ascii_lowercase())
            .collect();
        self.matches = results(&self.words);
        self.active = 0;
        self.select(if self.words.is_empty() {
            self.landing
        } else {
            0
        });
    }
    fn current(&self) -> Option<&'static manual::Chapter> {
        self.matches.get(self.active).map(|&i| &chapters()[i])
    }
    #[cfg(feature = "capture")]
    pub(super) fn title(&self) -> Option<&'static str> {
        self.current().map(|ch| ch.title.as_str())
    }
    fn step(&mut self, back: bool) {
        let n = self.matches.len();
        if n > 1 {
            self.select((self.active + if back { n - 1 } else { 1 }) % n);
        }
    }
    fn page(&self, forward: bool) {
        let height = f32::from(self.reader.bounds().size.height);
        let delta = (height - 48.).max(32.) * if forward { -1. } else { 1. };
        let y = (self.reader.offset().y + px(delta)).clamp(-self.reader.max_offset().y, px(0.));
        self.reader.set_offset(point(px(0.), y));
    }
    fn copy(&mut self, part: usize, cx: &mut Context<Studio>) {
        if let Some(ch) = self.current() {
            let text = if part == 0 {
                &ch.copy
            } else if let Some(b) = ch.body.get(part - 1).filter(|b| b.code) {
                &b.text
            } else {
                return;
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            self.copied = Some(part);
            cx.notify();
        }
    }
}

impl Studio {
    pub(super) fn open_guide(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.guide.is_some() || self.confirm.active() || self.find.is_some() {
            return;
        }
        let title = topic(
            self.page,
            self.import.active,
            self.analysis.evidence.is_some(),
            self.analysis.comparison.is_some(),
        );
        let node = self.editor.as_ref().and_then(|e| e.form.node_kind());
        let landing = chapters()
            .iter()
            .position(|ch| match node {
                Some(kind) => {
                    ch.book == manual::Book::Parameters && ch.title == manual::parameter_topic(kind)
                }
                None => ch.title == title,
            })
            .unwrap_or(0);
        let previous = w.focused(cx);
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("搜索用法、快捷键或参数"));
        let mut guide = Guide {
            input: input.clone(),
            previous,
            landing,
            page: self.page,
            suggest: self.editor.is_none()
                && self.files.is_none()
                && !self.practice_locked()
                && !self.prefs.orb_hidden,
            matches: (0..chapters().len()).collect(),
            words: Vec::new(),
            query: String::new(),
            active: landing,
            nav: Default::default(),
            copied: None,
            reader: Default::default(),
        };
        guide.select(landing);
        self.guide = Some(guide);
        cx.observe(&input, |s, input, cx| {
            if let Some(g) = s.guide.as_mut().filter(|g| g.input == input) {
                let value = input.read(cx).value();
                if g.query != value.as_str() {
                    g.search(value.as_str());
                    cx.notify();
                }
            }
        })
        .detach();
        input.update(cx, |t, cx| t.focus(w, cx));
        cx.notify();
    }
    fn close_guide(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let previous = self.guide.take().and_then(|g| g.previous);
        w.focus(previous.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }
    pub(super) fn overlay_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.practice_key(e, w, cx) {
            return;
        }
        if self.orb_key(e, w, cx) || self.orb_keys_owned(w, cx) || self.confirm.active() {
            return;
        }
        if self.files.is_some() {
            return self.file_key(e, w, cx);
        }
        if self.find.is_some() {
            return self.finder_key(e, w, cx);
        }
        if self.guide.is_none() && self.chooser_active() {
            return self.choices_key(e, w, cx);
        }
        let k = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        let monitor_key = ctrl && m.shift && k.eq_ignore_ascii_case("m") && !m.alt;
        if let Some(panel) = &self.monitor.panel {
            if k == "escape" || monitor_key {
                if !e.is_held {
                    self.close_monitor(w, cx);
                }
            } else if k == "enter" && !e.is_held && panel.input.focus_handle(cx).is_focused(w) {
                self.reserve_change(false, w, cx);
            } else {
                return;
            }
        } else if k == "f2" && !ctrl && !m.alt && self.guide.is_none() {
            if !e.is_held {
                if self.editor.is_some() {
                    self.find_fields(w, cx)
                } else {
                    self.coach_index(w, cx)
                }
            }
        } else if monitor_key && self.editor.is_none() && self.guide.is_none() {
            if !e.is_held {
                self.open_monitor(w, cx);
            }
        } else if k == "f1" && !ctrl && !m.alt {
            if !e.is_held {
                if self.guide.is_some() {
                    self.close_guide(w, cx)
                } else {
                    self.open_guide(w, cx)
                }
            }
        } else if let Some(g) = &mut self.guide {
            match k {
                "escape" => self.close_guide(w, cx),
                "up" | "down" | "tab" if !ctrl && !m.alt => {
                    let back = k == "up" || (k == "tab" && m.shift);
                    g.step(back);
                }
                "pageup" | "pagedown" => g.page(k == "pagedown"),
                "f" if ctrl => g.input.update(cx, |t, cx| t.focus(w, cx)),
                _ => return,
            }
        } else {
            return;
        }
        cx.notify();
        cx.stop_propagation();
        w.prevent_default();
    }
}
