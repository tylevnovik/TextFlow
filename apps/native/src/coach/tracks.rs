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
                "使用当前空白项目。自己选择资料、核对字段，精灵可以帮你搭出一条词频分析流程。"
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

impl Studio {
    pub(crate) fn can_use_my_files(&self) -> bool {
        !self.coach.visible() && self.coach.book.is_none() && personal::can_start(self)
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
                let detail = if let Some(b) = self.remembered(track) {
                    if b.stage() == Stage::Complete {
                        "已完成".to_owned()
                    } else {
                        format!("第 {} 步", b.progress_label())
                    }
                } else {
                    match track {
                        Track::Personal if !personal::can_start(self) => {
                            "需要空白工作流".to_owned()
                        }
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
        self.coach_resume(w, cx);
        if let Some(stage) = self.coach.active_stage()
            && stage != Stage::Complete
            && self.analysis.quick.is_none()
        {
            let dest = stage.page();
            if self.page != dest {
                self.go(dest, w, cx)
            }
        }
    }
    fn begin_track(&mut self, track: Track) -> Result<()> {
        ensure!(!self.pid().is_empty(), "请先创建或打开项目。");
        let mut book = self.remembered(track).cloned().unwrap_or(Bookmark {
            track,
            ..Default::default()
        });
        if track != Track::Example && book.stage() == Stage::Complete {
            book.index = 0;
        }
        match track {
            Track::Personal => {
                ensure!(
                    self.analysis.quick.is_none(),
                    "请先处理临时统计并返回语料库。"
                );
                ensure!(
                    self.remembered(track).is_some() || personal::can_start(self),
                    "请先新建空白项目，不勾选基础工作流。当前项目和已有草稿会保留。"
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
    use super::{Bookmark, CourseHistory, Track};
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
