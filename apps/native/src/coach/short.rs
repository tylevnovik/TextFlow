//! Observe the same controls and data that remain available when the orb is
//! closed. Only the user's workbench actions may create, import, run or export.
use super::*;
use std::sync::LazyLock;

mod evidence;
pub(super) mod guide;
mod material;
mod transfer;
use guide::Scene;

const SAMPLE: &str = include_str!("../../../../resources/coach/consumer.csv");
static DIGEST: LazyLock<String> = LazyLock::new(|| import::fixture_digest(SAMPLE.as_bytes()));
// Recognize earlier completed exercises so the personal track cannot reuse
// their project. The retired material itself is no longer bundled.
const PREVIOUS_DIGEST: &str =
    "sha256:907277bbac85f5a63a0fc61f3b62dd845867759a25526a5b955020d99bdc233e";
const ARTICLES: usize = 63;
const TABLE: &str = "frequency_table";
const TERM: &str = "退货";

// Fixed bundled file only. The workbench's actual reader handles user files.
// Each natural paragraph boundary is a full-width space, not a CSV newline.
static RECORDS: LazyLock<Vec<[&str; 3]>> = LazyLock::new(|| {
    SAMPLE
        .lines()
        .skip(1)
        .map(|line| {
            line.split(',')
                .collect::<Vec<_>>()
                .try_into()
                .expect("three consumer fields")
        })
        .collect()
});

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Launch {
    Short,
    Personal,
}

/// Local to this activation. Only the project ID survives a restart.
#[derive(Default)]
pub(super) struct Reading {
    pub(super) opening: Option<(FocusHandle, Launch)>,
    return_home: bool,
    missing_name: bool,
    body_is_text: bool,
    file_revealed: Option<usize>,
    place: Option<Option<PathBuf>>,
    resume_reader: Option<(String, bool)>,
    visits: evidence::Visits,
    delivery: Option<u64>,
    pages: guide::Pages,
    alternate: Option<guide::Position>,
}

#[derive(PartialEq, Eq)]
pub(super) enum Cue {
    Target(Subject),
    Compare,
    Finish,
    Wait,
}

pub(super) struct Hint {
    pub(super) cue: Cue,
    pub(super) title: SharedString,
    pub(super) copy: String,
    scene: Option<Scene>,
}

impl Hint {
    fn new(cue: Cue, title: impl Into<SharedString>, copy: impl Into<String>) -> Self {
        Self {
            cue,
            title: title.into(),
            copy: copy.into(),
            scene: None,
        }
    }

    fn explain(mut self, scene: Scene) -> Self {
        self.scene = Some(scene);
        self
    }

    fn control(id: &'static str, title: impl Into<SharedString>, copy: impl Into<String>) -> Self {
        Self::new(Cue::Target(Subject::Control(id.into())), title, copy)
    }
}

fn sample<'a>(docs: impl Iterator<Item = &'a Value>, count: usize) -> bool {
    docs.map(|d| [field(d, "doc_id"), field(d, "title"), field(d, "raw_text")])
        .eq(RECORDS.iter().take(count).copied())
}

fn from_sample(draft: &corpus::Import) -> bool {
    matches!(rows(&draft.preview["samples"]), [src] if src["reader"]["sha256"] == *DIGEST)
}

fn ready(draft: &corpus::Import) -> bool {
    let [src] = rows(&draft.preview["samples"]) else {
        return false;
    };
    draft.active
        && !draft.stale
        && draft.paths.len() == 1
        && from_sample(draft)
        && src["count"] == ARTICLES
        // The ordinary file inspector returns only the first three records.
        && sample(rows(&src["examples"]).iter().map(|r| &r["mapped"]), 3)
        && draft.confirmation().is_ok()
}

fn checked(editor: &Editor, key: &str) -> bool {
    editor
        .form
        .fields
        .iter()
        .any(|field| field.key == key && field.value == "true")
}

impl Studio {
    pub(super) fn request_lesson_project(
        &mut self,
        kind: Launch,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.coach_can_act() {
            return;
        }
        let blocked = if self.analysis.quick.is_some() {
            Some(if self.analysis.evidence.is_some() {
                "快速统计的结果只会临时显示。要保存表格，先点「返回结果」，再点「导出统计」。点「返回语料库」后可以新建项目。"
            } else {
                "快速统计的结果只会临时显示。要保存表格，先点「导出统计」。点「返回语料库」后可以新建项目。"
            })
        } else if self.import.active {
            Some("预览中的文件还没有导入。请先确认导入，或点「返回语料库」取消预览，再新建项目。")
        } else if self.graph.dirty {
            Some("工作流的修改还没有保存。回到「工作流」按 Ctrl+S 保存，再新建项目。")
        } else {
            None
        };
        if let Some(copy) = blocked {
            self.notice.attention(copy);
            cx.notify();
            return;
        }
        self.orb_follow();
        self.coach.short_read = Reading {
            return_home: self.coach.welcome,
            ..Default::default()
        };
        self.coach.launch = Some(kind);
        self.coach_leave_courses(cx);
        self.coach.orb.orientation.interrupt();
        self.coach.showing = false;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn lesson_entry(&self) -> Option<Launch> {
        self.coach.launch.filter(|_| {
            self.editor.is_none()
                && self.pending.is_none()
                && self.busy.is_none()
                && self.coach.short_read.opening.is_none()
        })
    }

    // Bind to the ordinary, blank Ctrl+N form. A template, a different
    // window or a cancelled form cannot enrol another project by accident.
    pub(super) fn observe_lesson_input(&mut self, cx: &App) {
        let state = &mut self.coach.short_read;
        if let Some(e) = &self.editor {
            if let Some(kind) = self.coach.launch
                && state.opening.is_none()
                && e.form.has_role(FormRole::NewProject)
                && e.form.fields.iter().any(|f| f.key == "starter")
            {
                state.opening = Some((e.identity().clone(), kind));
            }
            if state
                .opening
                .as_ref()
                .is_some_and(|(id, _)| id == e.identity())
            {
                state.missing_name = e
                    .guide_value("name", cx)
                    .is_none_or(|name| name.trim().is_empty());
            }
            if e.form.has_role(FormRole::Mapping) {
                state.body_is_text = e
                    .guide_value("body", cx)
                    .is_some_and(|v| v.trim() == "text");
            }
        }
        self.observe_material();
    }

    pub(super) fn short_opening(&self) -> Option<Launch> {
        let (id, kind) = self.coach.short_read.opening.as_ref()?;
        (self.coach.launch == Some(*kind) && self.editor.as_ref()?.identity() == id)
            .then_some(*kind)
    }

    /// Return to the choice that opened this form. A cancelled project must
    /// neither queue an unrelated tour nor mark that page as already seen.
    pub(super) fn leaving_guided_creation(&mut self) -> bool {
        if self.editor.is_none()
            && self.pending.is_none()
            && self.busy.is_none()
            && self.coach.short_read.opening.take().is_some()
        {
            if self.coach.launch.take().is_some() {
                self.coach.welcome = self.coach.short_read.return_home;
            }
            return true;
        }
        false
    }

    pub(super) fn short_active(&self) -> bool {
        self.ready
            && self.prefs.short_lessons.contains(self.pid())
            && self.coach.book.is_none()
            && matches!(self.page, Page::Corpus | Page::Overview | Page::Results)
            && self.graph.draft.nodes.is_empty()
            && self.project().is_some_and(|p| {
                p.run_history.is_empty()
                    && !p
                        .source_files
                        .iter()
                        .any(|file| file["sha256"] == PREVIOUS_DIGEST)
            })
    }

    // A completed sample is still a sample. Removing its coach bookmark
    // must never turn it into the target for an unrelated personal import.
    pub(super) fn short_project(&self) -> bool {
        self.prefs.short_lessons.contains(self.pid())
            || self.project().is_some_and(|p| {
                p.source_files
                    .iter()
                    .any(|f| f["sha256"] == *DIGEST || f["sha256"] == PREVIOUS_DIGEST)
            })
    }

    fn short_data(&self) -> bool {
        self.ws.corpus.len() == ARTICLES
            && self
                .project()
                .is_some_and(|p| matches!(p.source_files.as_slice(), [f] if f["sha256"] == *DIGEST))
            && sample(self.ws.corpus.iter(), ARTICLES)
    }

    pub(super) fn short_context(&self) -> bool {
        self.lesson_entry().is_some()
            || self.short_opening().is_some()
            || self.short_active()
                && self.editor.as_ref().is_none_or(|e| {
                    ((matches!(
                        e.form.role(),
                        FormRole::QuickOptions | FormRole::TrialWithFullRun
                    ) || self.short_export_editor(e))
                        && self.short_data())
                        || (e.form.has_role(FormRole::Mapping)
                            && self.import.active
                            && from_sample(&self.import))
                })
    }

    pub(super) fn short_case(&self) -> bool {
        self.short_context()
            && self.short_opening().or(self.lesson_entry()) != Some(Launch::Personal)
    }

    pub(super) fn short_target(&self) -> Option<Subject> {
        if (self.orb_blocked() && !self.lesson_browser()) || !self.short_context() {
            return None;
        }
        match self.short_hint().cue {
            Cue::Target(subject) => Some(subject),
            _ => None,
        }
    }

    pub(crate) fn short_story(&self) -> (String, String) {
        let hint = self.short_hint();
        (hint.title.to_string(), hint.copy)
    }

    pub(super) fn short_finishable(&self) -> bool {
        self.short_active() && self.short_hint().cue == Cue::Finish
    }
    pub(super) fn short_comparison_ready(&self) -> bool {
        self.short_active() && self.short_hint().cue == Cue::Compare
    }

    #[cfg(feature = "capture")]
    pub(crate) fn short_instruction(&self) -> String {
        let (title, copy) = self.short_story();
        format!("{title}。{copy}")
    }

    fn short_editor_hint(&self, e: &Editor) -> Hint {
        if e.error.is_some() {
            return Hint::new(
                Cue::Wait,
                "表单还没有提交成功",
                "请按表单中的提示修改，再提交一次。按 Esc 可以取消并返回上一页。",
            );
        }
        if let Some(kind) = self.short_opening() {
            if checked(e, "starter") {
                return Hint::new(
                    Cue::Target(Subject::Field("starter".into())),
                    "你已勾选项目预设",
                    "要继续案例，请取消勾选「加入基础工作流和内置词表」。保留勾选会创建带预设的普通项目。",
                );
            }
            if self.coach.short_read.missing_name {
                let hint = Hint::new(
                    Cue::Target(Subject::Field("name".into())),
                    "给项目起一个容易辨认的名字",
                    if kind == Launch::Short {
                        "在「项目名称」里输入“退货条款”或你喜欢的名称。下方的备注可以留空。"
                    } else {
                        "在「项目名称」里输入这批资料的名称。例如，可以用调查的主题和日期来命名。"
                    },
                );
                return if kind == Launch::Short {
                    hint.explain(Scene::Project)
                } else {
                    hint
                };
            }
            return match kind {
                Launch::Short => Hint::new(
                    Cue::Target(Subject::Action),
                    "现在可以创建空项目",
                    "核对「项目名称」后，点「创建项目」。接下来就能在新项目里预览法条。",
                )
                .explain(Scene::Project),
                Launch::Personal => Hint::new(
                    Cue::Target(Subject::Action),
                    "用新项目分析自己的资料",
                    "点「创建项目」后，就能把自己的文件导入新语料库。原项目中的资料会保留。",
                ),
            };
        }
        if self.short_export_editor(e) {
            return self.saving_hint(e);
        }
        if e.form.has_role(FormRole::Mapping) {
            return self.mapping_hint();
        }
        if e.form.has_role(FormRole::TrialWithFullRun) {
            return Hint::new(
                Cue::Target(Subject::Action),
                "试切只统计了前 3 条",
                "点「统计全部」，这次会按相同设置重新分析全部 63 条。要改设置，可以先关闭这个窗口。",
            ).explain(Scene::Trial);
        }
        let n = if self.analysis.quick.is_some() {
            self.quick_session.indices.len()
        } else {
            self.grid.items.visible.len()
        };
        if n != ARTICLES {
            return Hint::new(
                Cue::Wait,
                "当前统计范围不完整",
                format!("当前列表有 {n} 篇。要统计全部 63 条，请先取消，再回语料库清除筛选。"),
            );
        }
        if checked(e, "preview_three") {
            return Hint::new(
                Cue::Target(Subject::Action),
                "先看前 3 条的处理结果",
                "点「开始统计」。结果页会注明这是试切。检查过分词以后，再点「统计全部」。",
            );
        }
        Hint::new(
            Cue::Target(Subject::Field("preview_three".into())),
            "先用 3 条法条检查分词",
            "勾选「先试切前 3 篇」。其他设置可以保留默认值。若想直接统计全部，可以不勾选。",
        )
        .explain(Scene::Options)
    }

    fn short_action(&self) -> Hint {
        if self.lesson_entry().is_some() {
            return if self.page != Page::Projects {
                Hint::new(
                    Cue::Target(Subject::Page(Page::Projects)),
                    "回到项目列表",
                    "点左侧的「全部项目」。也可以直接按 Ctrl+N 打开新建项目窗口，当前项目仍会保留。",
                )
            } else {
                Hint::control(
                    "create",
                    "先给这批资料建一个空项目",
                    "点右上方的「新建项目」，打开填写名称的窗口。此时还没有创建项目。",
                )
            };
        }
        if let Some(browser) = self.files.as_ref().filter(|_| self.lesson_browser()) {
            return self.material_hint(browser);
        }
        if let Some(e) = &self.editor {
            return self.short_editor_hint(e);
        }
        if self.busy.is_some() || self.grid.job.is_some() || self.analysis.loading.is_some() {
            return Hint::new(
                Cue::Wait,
                "软件正在处理数据",
                "处理完成后，精灵会根据页面显示下一步操作。",
            );
        }
        if self.page == Page::Overview {
            return Hint::new(
                Cue::Target(Subject::Page(Page::Corpus)),
                "法条保存在项目的语料库里",
                "点「语料库」查看原文。要重新计算词频，可以在语料库里打开「快速统计」。",
            );
        }
        if self.import.active {
            if self.page != Page::Corpus {
                return Hint::new(
                    Cue::Target(Subject::Page(Page::Corpus)),
                    "预览中的文件还没有导入",
                    "点「语料库」核对文件内容。点「确认导入」后，文档才会写入项目。",
                );
            }
            if self.ws.corpus.is_empty() && from_sample(&self.import) {
                if self.import.stale {
                    return Hint::control(
                        "confirm-import",
                        "文件有变化，原预览已失效",
                        "点「重新预览」读取最新内容，核对条号和正文后再导入。",
                    );
                }
                if ready(&self.import) {
                    return Hint::control(
                        "confirm-import",
                        "预览只显示前 3 条",
                        "核对正文来自 text 列，底部显示导入 63 篇，再点「确认导入」。",
                    )
                    .explain(Scene::Checked);
                }
                return Hint::control(
                    "mapping",
                    "选择要分析的文字",
                    "点「字段映射与正文」，检查软件从哪几列取文字。这次只统计法条原文，避免把条号也算进去。",
                ).explain(Scene::Preview);
            }
            return Hint::control(
                "back-corpus",
                "当前预览与案例资料不符",
                "点「返回语料库」可以取消预览。要继续处理当前文件，先收起精灵即可。",
            );
        }
        if self.page == Page::Corpus && self.ws.corpus.is_empty() {
            return Hint::control(
                "import",
                "从文件导入这部法律的原文",
                "点「选择文件」打开文件窗口。案例用的 consumer.csv 就在「示例数据」里。",
            )
            .explain(Scene::Empty);
        }
        if !self.short_data() {
            return Hint::new(
                Cue::Wait,
                "项目资料与案例原文不同",
                "案例需要完整的 63 条原文，讲解已暂停。收起精灵后仍可继续分析当前资料。",
            );
        }
        if self.page == Page::Corpus {
            if self.grid.items.visible.len() != ARTICLES {
                return if self.query.is_empty() {
                    Hint::control(
                        "corpus-view",
                        "快速统计只用列表里的条文",
                        "在「语料范围」中选「全部语料」，让 63 条法条都参与统计。",
                    )
                } else {
                    Hint::control(
                        "grid-search",
                        "快速统计只用列表里的条文",
                        "清空搜索框，确认列表恢复到 63 篇文档后再统计。",
                    )
                };
            }
            return Hint::control(
                "quick",
                "先统计「退货」出现的次数",
                "点「快速统计」打开设置。软件会统计列表中全部 63 条法条的用词。",
            )
            .explain(Scene::Imported);
        }
        let Some(meta) = &self.analysis.quick else {
            return Hint::new(
                Cue::Target(Subject::Page(Page::Corpus)),
                "临时统计已关闭",
                "原文仍在项目里。点「语料库」，再点「快速统计」就能重新计算词频。",
            );
        };
        self.short_results(meta)
    }

    pub(super) fn end_short(&mut self, finish: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !finish && self.coach.launch == Some(Launch::Short) {
            self.coach.launch = None;
            self.coach.short_read = Reading::default();
            self.orb_close(w, cx);
            return;
        }
        if !self.short_active() || (finish && !self.short_finishable()) {
            return;
        }
        let id = self.pid().to_owned();
        self.prefs.short_lessons.remove(&id);
        self.coach.short_read = Reading::default();
        // Closing the coach also saves its preferences. Keep the original
        // reader, table and project intact and suppress unsolicited tours.
        self.orb_close(w, cx);
    }

    // A personal project still uses the regular coach card above the standard form.
    pub(super) fn short_body(&self, p: Palette, _cx: &Context<Self>) -> Div {
        let (title, copy) = self.short_story();
        self.orb_copy(title, copy, false, p)
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Intent, Op, PathBuf, Studio, Value, corpus, json, ready};
    use crate::engine::Session;

    #[test]
    fn project_suggestions_do_not_change_the_form_or_opt_into_a_workflow() {
        let empty = Studio::new_project_form("", "", "");
        let guided = Studio::new_project_form("", "法条", "看原文");
        assert_eq!(guided.title, empty.title);
        assert_eq!(guided.confirm, empty.confirm);
        assert!(matches!(guided.intent, Intent::Edit(_)));
        assert!(
            guided
                .fields
                .iter()
                .map(|f| &f.key)
                .eq(empty.fields.iter().map(|f| &f.key))
        );
        assert_eq!(guided.fields[0].value, "法条");
        assert_eq!(guided.fields[1].value, "看原文");
        assert!(
            guided
                .fields
                .iter()
                .any(|f| f.key == "starter" && f.value == "false")
        );
        assert!(empty.fields[0].value.is_empty() && empty.fields[1].value.is_empty());
    }

    #[test]
    fn preview_checks_the_first_three_rows_total_count_and_file_digest() -> anyhow::Result<()> {
        let resources = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        let blank: Value = serde_json::from_str(include_str!(
            "../../../../resources/bundled_sample_workspace/blank/project.json"
        ))?;
        let mut draft = corpus::Import {
            active: true,
            paths: vec![resources.join("coach/consumer.csv")],
            template: {
                let mut t = blank["import_template"].clone();
                t["text_build"] = json!({"fields":["text"],"source_columns":["text"]});
                t
            },
            ..Default::default()
        };
        let mut reader = Session::new(Config {
            workspace: PathBuf::new(),
            resources,
        });
        draft.preview = reader.call(
            Op::InspectSources,
            &json!({"file_paths":draft.paths,"import_template":draft.template,"interactive":true}),
            |_| {},
        )?;
        assert!(ready(&draft), "{}", draft.preview);
        draft.stale = true;
        assert!(!ready(&draft));
        draft.stale = false;
        draft.active = false;
        assert!(!ready(&draft));
        draft.active = true;
        draft.preview["samples"][0]["count"] = json!(3);
        assert!(!ready(&draft));
        draft.preview["samples"][0]["count"] = json!(63);
        let original = draft.preview["samples"][0]["examples"][2]["mapped"]["raw_text"].take();
        draft.preview["samples"][0]["examples"][2]["mapped"]["raw_text"] = json!("不同");
        assert!(!ready(&draft));
        draft.preview["samples"][0]["examples"][2]["mapped"]["raw_text"] = original;
        assert!(ready(&draft));
        draft.preview["samples"][0]["reader"]["sha256"] = json!("another");
        assert!(!ready(&draft));
        Ok(())
    }
    #[test]
    fn full_sample_matches_only_complete_ordered_articles() {
        let mut docs = super::RECORDS
            .iter()
            .map(|[id, title, body]| json!({"doc_id":id,"title":title,"raw_text":body}))
            .collect::<Vec<_>>();
        assert_eq!(docs.len(), super::ARTICLES);
        assert!(super::sample(docs.iter(), super::ARTICLES));
        assert!(!super::sample(docs.iter().take(3), super::ARTICLES));
        docs[62]["raw_text"] = json!("节选");
        assert!(!super::sample(docs.iter(), super::ARTICLES));
    }
}
