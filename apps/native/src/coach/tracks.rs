//! Local progress for different ways of learning. Returning to another
//! exercise never repurposes the active project as an example.
use super::*;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Skip only an unreadable or newer route. Loading a previous release must
/// not turn one unknown enum into a reset of all desktop preferences.
pub(crate) fn read_histories<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, CourseHistory>, D::Error> {
    let mut histories = std::collections::BTreeMap::new();
    if let Value::Object(projects) = Value::deserialize(d)? {
        for (id, history) in projects {
            let mut courses = CourseHistory::default();
            for row in rows(&history["tracks"]).iter().rev() {
                // Missing identity must not silently select the first lesson
                // through the defaults for old preference files.
                if row.get("index").is_some()
                    && row.get("track").is_some()
                    && let Ok(b) = serde_json::from_value::<Bookmark>(row.clone())
                    && (b.track != Track::Example || !b.workflow.trim().is_empty())
                    && b.valid()
                {
                    courses.put(b);
                }
            }
            if courses.current().is_some() {
                histories.insert(id, courses);
            }
        }
    }
    Ok(histories)
}

#[derive(Default, Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Track {
    #[default]
    Example,
    Personal,
    Workshop(workshops::Route),
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CourseHistory {
    // Most recently opened first. Each path has an independent cursor.
    tracks: Vec<Bookmark>,
}
impl CourseHistory {
    pub(crate) fn caption(&self) -> Option<String> {
        let b = self.current()?;
        let name = match b.track {
            Track::Example => COURSES[b.course].name,
            _ => b.track.title(),
        };
        Some(if b.stage() == Stage::Complete {
            format!("{name} · 练习完成")
        } else {
            format!(
                "练习进度  {}    ·    {}",
                b.progress_label(),
                b.stage().title()
            )
        })
    }
    pub(super) fn current(&self) -> Option<&Bookmark> {
        self.tracks.iter().find(|b| b.valid())
    }
    pub(super) fn put(&mut self, b: Bookmark) {
        self.tracks
            .retain(|prior| prior.valid() && prior.track != b.track);
        self.tracks.insert(0, b);
    }
    fn get(&self, track: Track) -> Option<&Bookmark> {
        self.tracks.iter().find(|b| b.track == track && b.valid())
    }
    fn exclude_personal(&mut self) {
        self.tracks.retain(|b| b.track != Track::Personal);
    }
}

impl Track {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Example => "回到示例练习",
            Self::Personal => "分析我自己的资料",
            Self::Workshop(route) => route.title(),
        }
    }
    pub(crate) fn how(self) -> &'static str {
        match self {
            Self::Example => "继续原来的示例，练习导入、编排、运行、查原文和导出。",
            Self::Personal => {
                "用自己的资料做一次词频分析。精灵会指给你看在哪里导入、搭建工作流和核对原文。"
            }
            Self::Workshop(route) => route.description(),
        }
    }
    pub(crate) fn page(self) -> Page {
        match self {
            Self::Example => Page::Projects,
            Self::Personal => Page::Corpus,
            Self::Workshop(r) => r.steps().first().map_or(Page::Overview, |s| s.task.page()),
        }
    }
    pub(crate) fn keywords(self) -> &'static str {
        match self {
            Self::Example => "示例 继续 回到原练习",
            Self::Personal => "导入文件 个人资料 自己的数据 分析自己的文件 从空白开始",
            Self::Workshop(route) => route.keywords(),
        }
    }
}

/// Resolve every entry point from the same live state. In particular, the
/// three warm-up rows are still example data after the quick session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Quick,
    Preview,
    Draft,
    New,
    Resume,
    Empty,
    Documents,
}

impl Entry {
    fn blocked(self) -> bool {
        matches!(self, Self::Quick | Self::Preview | Self::Draft)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Quick => "先保留临时统计",
            Self::Preview => "先处理导入预览",
            Self::Draft => "先处理工作流修改",
            Self::New => "在新项目用我的文件",
            Self::Resume => "继续个人练习",
            Self::Empty => "用我的文件",
            Self::Documents => "分析已有文档",
        }
    }
    fn pending_control(self, reading: bool) -> Option<(Page, &'static str)> {
        match self {
            Self::Quick if reading => Some((Page::Results, "back-results")),
            Self::Quick => Some((Page::Results, "end-quick")),
            Self::Preview => Some((Page::Corpus, "back-corpus")),
            Self::Draft => Some((Page::Workflow, "save-graph")),
            _ => None,
        }
    }
}

impl Studio {
    // Earlier versions could attach a personal cursor to a sample. Only
    // discard that cursor. Preserve every other route and all project data.
    pub(super) fn personal_retain_valid_bookmarks(&mut self) {
        if personal::example(self) {
            let id = self.pid().to_owned();
            if let Some(history) = self.prefs.lessons.get_mut(&id) {
                history.exclude_personal();
                if history.tracks.is_empty() {
                    self.prefs.lessons.remove(&id);
                }
            }
        }
    }
    fn personal_entry(&self) -> Entry {
        if self.analysis.quick.is_some() {
            return Entry::Quick;
        }
        let fresh = self.page == Page::Projects || self.pid().is_empty() || personal::example(self);
        if !fresh && self.remembered(Track::Personal).is_some() && personal::can_resume(self) {
            return Entry::Resume;
        }
        if self.import.active {
            return Entry::Preview;
        }
        if self.graph.dirty {
            return Entry::Draft;
        }
        if fresh || !personal::can_start(self) {
            Entry::New
        } else if self.ws.corpus.is_empty() {
            Entry::Empty
        } else {
            Entry::Documents
        }
    }
    pub(super) fn personal_blocked(&self) -> bool {
        self.personal_entry().blocked()
    }
    pub(super) fn personal_entry_page(&self) -> Option<Page> {
        self.personal_entry()
            .pending_control(self.analysis.evidence.is_some())
            .map(|(page, _)| page)
    }
    pub(super) fn personal_entry_target(&self) -> Option<&'static str> {
        let (page, target) = self
            .personal_entry()
            .pending_control(self.analysis.evidence.is_some())?;
        (self.page == page).then_some(target)
    }
    pub(super) fn my_files_label(&self) -> &'static str {
        self.personal_entry().label()
    }
    pub(super) fn personal_intro(&self) -> String {
        match self.personal_entry() {
            Entry::Quick if self.analysis.evidence.is_some() =>
                "按 Esc 或点「返回结果」回到临时统计。想留一份就先点「导出统计」，再点「返回语料库」。项目文档会保留。".into(),
            Entry::Quick =>
                "临时统计不会存进运行记录。需要留一份时先点「导出统计」，再点「返回语料库」。项目文档会保留。".into(),
            Entry::Preview =>
                "语料库还有导入预览。要把文件加到当前项目，核对正文后点「确认导入」。想换项目，点「返回语料库」放弃本次预览，原文件会保留。".into(),
            Entry::Draft =>
                "工作流有未保存的修改。要保留它们，按 Ctrl+S 保存。想撤销，到「工作流」按 Ctrl+Z。处理好再开始。".into(),
            Entry::New =>
                "在「新建项目」里确认名称，保持「加入基础工作流和内置词表」未勾选。创建后自己选文件，原项目会保留。".into(),
            Entry::Resume =>
                "从当前项目的实际进度继续。想换一批文件，请按 Ctrl+N 新建另一个空白项目。".into(),
            Entry::Empty =>
                "在当前空白项目里选择文件，核对正文，再按提示搭建词频工作流。".into(),
            Entry::Documents => format!(
                "将分析当前项目已有的 {} 篇文档。想换一批文件，请按 Ctrl+N 新建另一个空白项目。",
                self.ws.corpus.len()
            ),
        }
    }
    pub(crate) fn can_use_my_files(&self) -> bool {
        !self.coach.visible() && self.coach.book.is_none() && !self.personal_blocked()
    }
    pub(crate) fn has_example_track(&self) -> bool {
        self.remembered(Track::Example).is_some()
    }
    pub(super) fn remembered(&self, track: Track) -> Option<&Bookmark> {
        self.prefs.lessons.get(self.pid())?.get(track)
    }
    pub(crate) fn coach_paths(&self) -> Vec<(Track, String)> {
        let mut available = vec![Track::Personal];
        if self.remembered(Track::Example).is_some() {
            available.insert(0, Track::Example);
        }
        available.extend(workshops::ROUTES.iter().copied().map(Track::Workshop));
        available
            .into_iter()
            .map(|track| {
                let detail = if let Some(b) = self.remembered(track)
                    && b.stage() == Stage::Complete
                {
                    "已完成".to_owned()
                } else if track == Track::Personal && self.personal_blocked() {
                    self.my_files_label().to_owned()
                } else if track == Track::Personal && self.personal_entry() == Entry::New {
                    "在新项目开始".to_owned()
                } else if let Some(b) = self.remembered(track) {
                    format!("第 {} 步", b.progress_label())
                } else {
                    match track {
                        Track::Personal => self.my_files_label().to_owned(),
                        Track::Workshop(route) if route.blocked(self).is_some() => {
                            "查看准备条件".to_owned()
                        }
                        Track::Workshop(route) => format!("{} 步", route.steps().len()),
                        _ => track.page().label().to_string(),
                    }
                };
                (track, detail)
            })
            .collect()
    }
    pub(crate) fn coach_choose_path(
        &mut self,
        track: Track,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.coach_can_act() {
            return;
        }
        if track == Track::Personal {
            match self.personal_entry() {
                Entry::Quick | Entry::Preview | Entry::Draft => {
                    self.coach_select(Goal::Path(track), w, cx);
                    return;
                }
                Entry::New => {
                    // F2 may have been opened with the card collapsed. Keep
                    // the welcome choices until the user actually submits.
                    self.orb_follow();
                    self.coach.message.clear();
                    self.request_lesson_project(short::Launch::Personal, w, cx);
                    return;
                }
                Entry::Resume | Entry::Documents | Entry::Empty => {}
            }
        }
        if track == Track::Example && self.remembered(track).is_none() {
            self.coach_home(w, cx);
            return;
        }
        let start = self.begin_track(track);
        if let Err(error) = start {
            let reason = format!("{error:#}");
            self.coach_select(Goal::Path(track), w, cx);
            self.coach.message = reason;
            cx.notify();
            return;
        }
        // Choosing or resuming a lesson is not a navigation command. Point
        // at the sidebar first, including on the later workshop handoffs.
        self.coach_resume(w, cx);
    }
    fn begin_track(&mut self, track: Track) -> Result<()> {
        ensure!(!self.pid().is_empty(), "请先创建或打开项目。");
        let mut book = self.remembered(track).cloned().unwrap_or(Bookmark {
            track,
            ..Default::default()
        });
        if matches!(track, Track::Workshop(_)) && book.stage() == Stage::Complete {
            book.index = 0;
        }
        match track {
            Track::Personal => {
                ensure!(
                    matches!(
                        self.personal_entry(),
                        Entry::Resume | Entry::Documents | Entry::Empty
                    ),
                    "请先处理当前项目，再继续个人练习。"
                );
                self.coach.personal = personal::Personal::bind(self);
                book.recover(self);
            }
            Track::Workshop(route) => {
                book.recover(self);
                if book.index == 0
                    && let Some(reason) = route.blocked(self)
                {
                    anyhow::bail!(reason)
                }
                if self.analysis.quick.is_some() && book.stage().page() != Page::Results {
                    anyhow::bail!("请先处理临时统计并返回语料库。")
                }
                if book.index == 0 {
                    self.coach.workshop.reset(route);
                    book.subject.clear();
                }
            }
            Track::Example => {
                ensure!(
                    self.analysis.quick.is_none(),
                    "请先处理临时统计并返回语料库。"
                );
                book.recover(self);
            }
        }
        self.coach.witnessed = false;
        self.coach.book = Some(book);
        Ok(())
    }
    pub(crate) fn coach_witness(&mut self, op: Option<Op>) {
        // Some evidence is intentionally transient (a preview, an audit
        // dialog, or an EditTable response followed by a LoadTable).
        if let Some(Stage::Workshop(route, index)) = self.coach.active_stage()
            && self.coach.project == self.pid()
            && route.steps()[index].ready(self, op)
        {
            if !self.coach.witnessed {
                self.workshop_mark(route, index);
            }
            self.coach.witnessed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Bookmark, CourseHistory, Entry, Page, Track};
    #[test]
    fn pending_work_has_no_start_action() {
        for entry in [Entry::Quick, Entry::Preview, Entry::Draft] {
            assert!(entry.blocked());
            assert!(entry.label().starts_with("先"));
        }
        for entry in [Entry::Empty, Entry::Documents, Entry::New, Entry::Resume] {
            assert!(!entry.blocked());
        }
        assert_ne!(Entry::Documents.label(), Entry::New.label());
    }
    #[test]
    fn pending_work_guides_the_live_page_instead_of_switching_projects() {
        assert_eq!(
            Entry::Quick.pending_control(true),
            Some((Page::Results, "back-results"))
        );
        assert_eq!(
            Entry::Quick.pending_control(false),
            Some((Page::Results, "end-quick"))
        );
        assert_eq!(
            Entry::Preview.pending_control(false),
            Some((Page::Corpus, "back-corpus"))
        );
        assert_eq!(
            Entry::Draft.pending_control(false),
            Some((Page::Workflow, "save-graph"))
        );
        assert_eq!(Entry::New.pending_control(false), None);
        assert_eq!(Entry::Documents.pending_control(false), None);
    }
    #[test]
    fn removing_a_stale_sample_cursor_preserves_other_lessons() {
        let mut h = CourseHistory::default();
        h.put(Bookmark {
            workflow: "example".into(),
            index: 5,
            ..Default::default()
        });
        h.put(Bookmark {
            track: Track::Personal,
            index: 3,
            ..Default::default()
        });
        h.exclude_personal();
        assert!(h.get(Track::Personal).is_none());
        assert_eq!(h.current().unwrap().workflow, "example");
        assert_eq!(h.current().unwrap().index, 5);
    }
    #[test]
    fn independent_positions_keep_only_latest_visit_per_course() {
        let mut h = CourseHistory::default();
        let mut first = Bookmark {
            index: 3,
            ..Default::default()
        };
        h.put(first.clone());
        h.put(Bookmark {
            track: Track::Personal,
            index: 4,
            ..Default::default()
        });
        first.index = 5;
        h.put(first);
        let saved: CourseHistory =
            serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(saved.tracks.len(), 2);
        assert_eq!(saved.current().unwrap().index, 5);
        assert_eq!(saved.get(Track::Personal).unwrap().index, 4);
    }
}
