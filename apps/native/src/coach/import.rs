//! The coach uses the ordinary CSV reader, preview, field mapper and transaction.
//! Only the exact bundled exercise may be imported on the learner's behalf.
use super::{Coach, Stage, Track};
use crate::{Config, Context, Page, Studio, Value, Window, corpus::Import, field, json, rows};
use sha2::{Digest, Sha256};
use std::{fmt::Write as _, sync::LazyLock};
use textflow_core::ingest::{mapping_slots, revise};

struct Example {
    filename: &'static str,
    digest: String,
    records: Vec<[&'static str; 5]>,
}

impl Example {
    fn new(filename: &'static str, csv: &'static [u8]) -> Self {
        let mut digest = String::from("sha256:");
        for b in Sha256::digest(csv) {
            write!(digest, "{b:02x}").unwrap();
        }
        // Only the three fixed, reviewed fixtures use this simple layout.
        // Never read or parse a selected file on the window thread.
        let records = std::str::from_utf8(csv)
            .expect("UTF-8 coach fixture")
            .lines()
            .skip(1)
            .map(|line| {
                line.split(',')
                    .collect::<Vec<_>>()
                    .try_into()
                    .expect("five practice fields")
            })
            .collect();
        Self {
            filename,
            digest,
            records,
        }
    }

    fn preview(&self, draft: &Import) -> bool {
        let [item] = rows(&draft.preview["samples"]) else {
            return false;
        };
        draft.active
            && !draft.stale
            && draft.paths.len() == 1
            && item["reader"]["sha256"] == self.digest
            && item["count"] == self.records.len()
            && draft.confirmation().is_ok()
    }

    fn mapping_issue(&self, draft: &Import) -> Option<&'static str> {
        let examples = rows(&draft.preview["samples"][0]["examples"]);
        if examples.len() != 3 {
            return Some("请核对读取设置，重新预览本课 CSV。");
        }
        for (row, expected) in examples.iter().zip(&self.records) {
            if !rows(&row["missing"]).is_empty() {
                return Some("预览中有必填列缺失。请在「字段映射与正文」核对标为必填的列。");
            }
            if let Some(issue) = record_issue(&row["mapped"], expected) {
                return Some(issue);
            }
        }
        None
    }

    fn mapped(&self, draft: &Import) -> bool {
        self.preview(draft) && self.mapping_issue(draft).is_none()
    }

    fn imported(&self, sources: &[Value], docs: &[Value]) -> bool {
        sources.len() == 1
            && sources[0]["sha256"] == self.digest
            && docs.len() == self.records.len()
            && docs
                .iter()
                .zip(&self.records)
                .all(|(doc, expected)| record_issue(doc, expected).is_none())
    }
}

fn record_issue(
    doc: &Value,
    [id, title, summary, year, institution]: &[&str; 5],
) -> Option<&'static str> {
    if doc["doc_id"] != *id
        || doc["title"] != *title
        || doc["year"].as_u64() != year.parse().ok()
        || doc["institution"] != *institution
    {
        return Some(
            "点「字段映射与正文」。文档编号选「编号」，原始正文选「摘要」，标题、年份、机构选同名列。",
        );
    }
    let joined = field(doc, "raw_text")
        .strip_prefix(*title)
        .and_then(|rest| rest.strip_suffix(*summary))
        .is_some_and(|join| matches!(join, "\n" | "\n\n"));
    (!joined).then_some("点「字段映射与正文」，正文列第一行填「标题」，第二行填「摘要」，分隔符填 \\n，再点「更新预览」。")
}

fn example(course: usize) -> Option<&'static Example> {
    static EXAMPLES: LazyLock<[Example; 3]> = LazyLock::new(|| {
        [
            Example::new(
                "transport.csv",
                include_bytes!("../../../../resources/coach/transport.csv"),
            ),
            Example::new(
                "patents.csv",
                include_bytes!("../../../../resources/coach/patents.csv"),
            ),
            Example::new(
                "institutions.csv",
                include_bytes!("../../../../resources/coach/institutions.csv"),
            ),
        ]
    });
    EXAMPLES.get(course)
}

pub(crate) fn lesson_column(target: &str) -> Option<&'static str> {
    match target {
        "doc_id" => Some("编号"),
        "title" => Some("标题"),
        "raw_text" => Some("摘要"),
        "year" => Some("年份"),
        "institution" => Some("机构"),
        _ => None,
    }
}

// Keep guidance out of the ordinary form. The source-* order follows the
// current template, including user changes and any extra vendor fields.
fn mapping_hint(template: &Value, key: &str) -> Option<String> {
    match key {
        "body" => Some("第一行填「标题」，第二行填「摘要」，再点「更新预览」。".into()),
        "delimiter" => Some("本课用 \\n 让标题和摘要分行。".into()),
        _ => {
            let index = key.strip_prefix("source-")?.parse::<usize>().ok()?;
            let slots = mapping_slots(template);
            let name = lesson_column(field(slots.get(index)?, "target_field"))?;
            Some(format!("本课选「{name}」列。"))
        }
    }
}

// Use the exact form conversion used by “字段映射与正文”. The first preview
// includes metadata but deliberately leaves the title out of the body.
fn mapped_template(template: &Value, include_title: bool) -> anyhow::Result<Value> {
    let mut form = json!({
        "body": if include_title { "标题\n摘要" } else { "摘要" },
        "delimiter": "\\n", "skip_empty": true
    });
    for (i, slot) in mapping_slots(template).iter().enumerate() {
        let Some(source) = lesson_column(field(slot, "target_field")) else {
            continue;
        };
        form[format!("source-{i}")] = source.into();
        form[format!("required-{i}")] = false.into();
    }
    revise(template, &form)
}

impl Coach {
    // Hiding the guide and opening F2 only change presentation. The pending
    // lesson preview stays attached to the same project until committed.
    pub(crate) fn import_lesson(&self, project: &str) -> Option<usize> {
        self.book
            .as_ref()
            .filter(|b| {
                self.project == project
                    && b.track == Track::Example
                    && matches!(b.stage(), Stage::Preview | Stage::Map | Stage::Import)
            })
            .map(|b| b.course)
    }
}

impl Studio {
    // These checks apply only to the coach's advice and delegated actions.
    // The regular preview may be confirmed independently of the lesson.
    pub(crate) fn lesson_needs_mapping(&self) -> bool {
        self.coach
            .import_lesson(self.pid())
            .is_some_and(|c| self.coach_preview_ready(c) && !self.coach_map_ready(c))
    }

    pub(crate) fn coach_mapping_hint(&self, key: &str) -> Option<String> {
        let c = self.coach.import_lesson(self.pid())?;
        if !self.coach_preview_ready(c) {
            return None;
        }
        mapping_hint(&self.import.template, key)
    }

    pub(crate) fn coach_import_issue(&self, course: usize) -> Option<&'static str> {
        if self.coach.import_lesson(self.pid()) != Some(course) || self.busy.is_some() {
            return None;
        }
        if !self.coach_empty_corpus() {
            return (!self.coach_imported(course)).then_some(EXISTING_DATA);
        }
        let stage = self.coach.book.as_ref()?.stage();
        if !self.import.active {
            return (stage != Stage::Preview)
                .then_some("预览已关闭。在精灵里点「打开练习 CSV」，重新核对字段。");
        }
        if self.import.stale {
            return Some("预览已失效。点「重新预览」核对文件和正文。");
        }
        if rows(&self.import.preview["samples"])
            .iter()
            .any(|s| s["error"].is_string())
        {
            return Some("点「修正读取」检查文件，或点「返回语料库」取消预览后重新选文件。");
        }
        let e = example(course)?;
        if !e.preview(&self.import) {
            return Some(OTHER_PREVIEW);
        }
        if stage == Stage::Preview {
            return None;
        }
        e.mapping_issue(&self.import)
    }

    fn coach_empty_corpus(&self) -> bool {
        self.ws.corpus.is_empty()
            && self
                .project()
                .is_some_and(|p| p.source_files.is_empty() && p.corpus_resources.is_empty())
    }

    pub(crate) fn coach_preview_ready(&self, course: usize) -> bool {
        self.coach_empty_corpus() && example(course).is_some_and(|e| e.preview(&self.import))
    }

    pub(crate) fn coach_map_ready(&self, course: usize) -> bool {
        self.coach_empty_corpus() && example(course).is_some_and(|e| e.mapped(&self.import))
    }

    pub(crate) fn coach_imported(&self, course: usize) -> bool {
        self.project().is_some_and(|p| {
            example(course).is_some_and(|e| e.imported(&p.source_files, &self.ws.corpus))
        })
    }

    fn coach_import_guard(&mut self, course: usize, cx: &mut Context<Self>) -> bool {
        let reason = if self.coach.import_lesson(self.pid()) != Some(course) {
            "当前项目或步骤已变化，请重新选择练习。"
        } else if self.busy.is_some() || self.editor.is_some() || self.confirm.active() {
            "请先完成当前操作"
        } else if !self.coach_empty_corpus() {
            EXISTING_DATA
        } else {
            return true;
        };
        self.coach_problem(reason.into(), cx);
        false
    }

    fn coach_keep_preview(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.go(Page::Corpus, w, cx);
        let issue = self.coach_import_issue(course).unwrap_or(OTHER_PREVIEW);
        self.coach_problem(issue.into(), cx);
    }

    pub(crate) fn coach_preview(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = example(course) else { return };
        if !self.coach_import_guard(course, cx) {
            return;
        }
        self.coach.message.clear();
        if self.coach_preview_ready(course) {
            self.go(Page::Corpus, w, cx);
            return;
        }
        if self.import.active || !self.import.paths.is_empty() {
            self.coach_keep_preview(course, w, cx);
            return;
        }
        let setup = (|| -> anyhow::Result<_> {
            let file = Config::detect()?.resources.join("coach").join(e.filename);
            let generic = self
                .ws
                .profiles
                .iter()
                .find(|p| p["source_profile"] == "generic")
                .ok_or_else(|| anyhow::anyhow!("未找到通用导入模板"))?;
            let template = mapped_template(generic, false)?;
            self.preview_sources(vec![file], template, w, cx)
        })();
        if let Err(err) = setup {
            self.coach_problem(format!("无法打开练习文件 · {err:#}"), cx);
        }
    }

    pub(crate) fn coach_map(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_import_guard(course, cx) {
            return;
        }
        if !self.coach_preview_ready(course) {
            self.coach_keep_preview(course, w, cx);
            return;
        }
        match mapped_template(&self.import.template, true) {
            Ok(template) => {
                self.import.template = template;
                self.inspect(w, cx);
            }
            Err(err) => self.coach_problem(format!("请核对字段映射 · {err:#}"), cx),
        }
    }

    pub(crate) fn coach_import(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_import_guard(course, cx) {
            return;
        }
        if !self.coach_map_ready(course) {
            // The learner may have reopened the file after leaving Map.
            // Repair only this exercise's preview, never write it in the same action.
            if self.lesson_needs_mapping() {
                self.coach_map(course, w, cx);
            } else {
                self.coach_keep_preview(course, w, cx);
            }
            return;
        }
        self.confirm_import(w, cx);
    }
}

const EXISTING_DATA: &str = "现有资料与练习要求不一致，已保留原项目。请在空白项目重新开始本课。";
const OTHER_PREVIEW: &str =
    "当前预览与本课文件不符。请自行处理，或点「返回语料库」取消预览后在精灵里打开练习 CSV。";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::{Bookmark, Goal, tasks::Task};
    use crate::{Op, PathBuf, engine::Session};

    #[test]
    fn coach_field_advice_follows_the_actual_form_slots() {
        let template = json!({"field_mappings": [
            {"target_field":"institution"},
            {"target_field":"custom"},
            {"target_field":"raw_text"},
            {"target_field":"doc_id"}
        ]});
        for (key, column) in [
            ("source-0", "机构"),
            ("source-2", "摘要"),
            ("source-3", "编号"),
        ] {
            assert!(mapping_hint(&template, key).unwrap().contains(column));
        }
        let body = mapping_hint(&template, "body").unwrap();
        assert!(body.contains("第一行填「标题」") && body.contains("第二行填「摘要」"));
        assert!(
            mapping_hint(&template, "delimiter")
                .unwrap()
                .contains("\\n")
        );
        for key in [
            "source-1",
            "source-999",
            "source-template",
            "required-0",
            "name",
        ] {
            assert_eq!(mapping_hint(&template, key), None);
        }
    }

    #[test]
    fn pending_import_survives_hiding_and_task_search_only_in_its_own_lesson() {
        let mut coach = Coach {
            project: "exercise".into(),
            book: Some(Bookmark {
                track: Track::Example,
                course: 2,
                closed: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        for step in 0..3 {
            coach.book.as_mut().unwrap().index = step;
            assert_eq!(coach.import_lesson("exercise"), Some(2));
            assert_eq!(coach.import_lesson("other"), None);
        }
        coach.showing = true;
        coach.goal = Some(Goal::Action(Task::ConfirmImport));
        assert_eq!(coach.import_lesson("exercise"), Some(2));
        let book = coach.book.as_mut().unwrap();
        book.index = 3;
        assert_eq!(coach.import_lesson("exercise"), None);
        let book = coach.book.as_mut().unwrap();
        book.index = 1;
        book.track = Track::Personal;
        assert_eq!(coach.import_lesson("exercise"), None);
    }

    #[test]
    fn lessons_use_real_csv_previews_and_preserve_the_reader_digest() -> anyhow::Result<()> {
        let resources = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        let generic: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))?;
        let mut reader = Session::new(Config {
            workspace: PathBuf::new(),
            resources: resources.clone(),
        });
        for course in 0..3 {
            let example = example(course).unwrap();
            assert_eq!(example.records.len(), 18);
            let mut draft = Import {
                active: true,
                paths: vec![resources.join("coach").join(example.filename)],
                template: generic["profiles"][0].clone(),
                ..Default::default()
            };
            for include_title in [false, true] {
                draft.template = mapped_template(&draft.template, include_title)?;
                draft.preview = reader.call(Op::InspectSources,
                    &json!({"file_paths":draft.paths, "import_template":draft.template, "interactive":true}),
                    |_| {})?;
                assert!(example.preview(&draft));
                assert_eq!(example.mapped(&draft), include_title);
                // Even a summary-only draft is a legitimate manual import.
                // Only the coach needs the compound body for the lesson.
                assert_eq!(draft.confirmation()?["import_template"], draft.template);
                assert_eq!(example.mapping_issue(&draft).is_none(), include_title);
                assert_eq!(
                    draft.confirmation()?["readers"][0]["sha256"],
                    example.digest
                );
                if !include_title {
                    assert!(example.mapping_issue(&draft).unwrap().contains("标题"));
                    assert_eq!(
                        draft.preview["samples"][0]["examples"][0]["mapped"]["raw_text"],
                        example.records[0][2]
                    );
                }
            }
            let second = &mut draft.preview["samples"][0]["examples"][1];
            second["mapped"]["institution"] = json!("其他机构");
            assert!(draft.confirmation().is_ok());
            assert!(!example.mapped(&draft));
            assert!(example.mapping_issue(&draft).unwrap().contains("机构"));
            draft.stale = true;
            assert!(!example.preview(&draft));
            assert!(draft.confirmation().is_err());
            draft.stale = false;
            draft.preview["samples"][0]["reader"]["sha256"] = json!("sha256:other");
            assert!(!example.preview(&draft));
        }
        Ok(())
    }

    #[test]
    fn edited_or_mixed_corpora_do_not_unlock_the_following_lesson_steps() {
        let lesson = example(0).unwrap();
        let mut docs = lesson
            .records
            .iter()
            .map(|[id, title, summary, year, institution]| {
                json!({"doc_id":id, "title":title, "raw_text":format!("{title}\n{summary}"),
                "year":year.parse::<u64>().unwrap(), "institution":institution})
            })
            .collect::<Vec<_>>();
        let src = json!({"sha256":lesson.digest});
        assert!(lesson.imported(std::slice::from_ref(&src), &docs));
        assert!(!lesson.imported(&[src.clone(), src.clone()], &docs));
        assert!(!lesson.imported(&[json!({"sha256":"private"})], &docs));
        docs[17]["raw_text"] = json!("修改过的内容");
        assert!(!lesson.imported(&[src], &docs));
        assert!(example(3).is_none());
    }
}
