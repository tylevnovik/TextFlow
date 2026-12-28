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

    fn mapped(&self, draft: &Import) -> bool {
        if !self.preview(draft) {
            return false;
        }
        let examples = rows(&draft.preview["samples"][0]["examples"]);
        examples.len() == 3
            && examples.iter().zip(&self.records).all(|(row, expected)| {
                rows(&row["missing"]).is_empty() && matches_record(&row["mapped"], expected)
            })
    }

    fn imported(&self, sources: &[Value], docs: &[Value]) -> bool {
        sources.len() == 1
            && sources[0]["sha256"] == self.digest
            && docs.len() == self.records.len()
            && docs
                .iter()
                .zip(&self.records)
                .all(|(doc, expected)| matches_record(doc, expected))
    }
}

fn matches_record(doc: &Value, [id, title, summary, year, institution]: &[&str; 5]) -> bool {
    doc["doc_id"] == *id
        && doc["title"] == *title
        && doc["year"].as_u64() == year.parse().ok()
        && doc["institution"] == *institution
        && field(doc, "raw_text")
            .strip_prefix(*title)
            .and_then(|rest| rest.strip_suffix(*summary))
            .is_some_and(|join| matches!(join, "\n" | "\n\n"))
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
    // Check the reader digest too. An ordinary file keeps its own mapping.
    pub(crate) fn lesson_needs_mapping(&self) -> bool {
        self.coach
            .import_lesson(self.pid())
            .is_some_and(|c| self.coach_preview_ready(c) && !self.coach_map_ready(c))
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

    fn coach_import_guard(&mut self, cx: &mut Context<Self>) -> bool {
        if self.busy.is_some() || self.editor.is_some() || self.confirm.active() {
            self.notice.attention("请先完成当前操作");
        } else if !self.coach_empty_corpus() {
            self.notice
                .attention("已保留当前资料。请按 Ctrl+N 新建空项目，再开始练习。");
        } else {
            return true;
        }
        cx.notify();
        false
    }

    fn coach_keep_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.go(Page::Corpus, w, cx);
        self.notice
            .attention("已保留当前导入。请手动核对，或点「返回语料库」取消预览后再选本课文件。");
        cx.notify();
    }

    pub(crate) fn coach_preview(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = example(course) else { return };
        if !self.coach_import_guard(cx) {
            return;
        }
        if self.coach_preview_ready(course) {
            self.go(Page::Corpus, w, cx);
            return;
        }
        if self.import.active || !self.import.paths.is_empty() {
            self.coach_keep_preview(w, cx);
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
            Ok((file, mapped_template(generic, false)?))
        })();
        match setup {
            Ok((file, template)) => {
                self.import = Import {
                    paths: vec![file],
                    template,
                    ..Default::default()
                };
                self.inspect(w, cx);
            }
            Err(err) => {
                self.notice.attention(format!("无法打开练习文件 · {err:#}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn coach_map(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_import_guard(cx) {
            return;
        }
        if !self.coach_preview_ready(course) {
            self.coach_keep_preview(w, cx);
            return;
        }
        match mapped_template(&self.import.template, true) {
            Ok(template) => {
                self.import.template = template;
                self.inspect(w, cx);
            }
            Err(err) => {
                self.notice.attention(format!("请核对字段映射 · {err:#}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn coach_import(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_import_guard(cx) {
            return;
        }
        if !self.coach_map_ready(course) {
            self.coach_keep_preview(w, cx);
            return;
        }
        self.confirm_import(w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::{Bookmark, Goal, tasks::Task};
    use crate::{Op, PathBuf, engine::Session};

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
                assert_eq!(
                    draft.confirmation()?["readers"][0]["sha256"],
                    example.digest
                );
                if !include_title {
                    assert_eq!(
                        draft.preview["samples"][0]["examples"][0]["mapped"]["raw_text"],
                        example.records[0][2]
                    );
                }
            }
            draft.stale = true;
            assert!(!example.mapped(&draft));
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
