//! Read-only guidance for the ordinary file picker, mapping form and import preview.
use super::{Coach, Stage, Track};
use crate::{
    Context, Op, Question, Studio, Value, Window, corpus::Import, field, json, rows, shell::Confirm,
};
use sha2::{Digest, Sha256};
use std::{fmt::Write as _, sync::LazyLock};
use textflow_core::ingest::mapping_slots;

pub(super) fn matches_field(key: &str, actual: &str, expected: &str) -> bool {
    use textflow_core::ingest::selected_fields;
    if key == "body" {
        selected_fields(actual) == selected_fields(expected)
    } else if key == "delimiter" && expected == "\\n" {
        // The default blank line and a single line break are both accepted
        // by the lesson's actual document checks.
        matches!(actual, "\\n" | "\\n\\n")
    } else {
        actual.replace("\r\n", "\n") == expected
    }
}

struct Example {
    filename: &'static str,
    digest: String,
    records: Vec<[&'static str; 5]>,
}

pub(super) fn fixture_digest(csv: &[u8]) -> String {
    let mut digest = String::from("sha256:");
    for b in Sha256::digest(csv) {
        write!(digest, "{b:02x}").unwrap();
    }
    digest
}

impl Example {
    fn new(filename: &'static str, csv: &'static [u8]) -> Self {
        let digest = fixture_digest(csv);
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

    fn same_source(&self, sources: &[Value]) -> bool {
        matches!(sources, [source] if source["sha256"] == self.digest)
    }

    fn imported(&self, sources: &[Value], docs: &[Value]) -> bool {
        self.same_source(sources)
            && docs.len() == self.records.len()
            && docs
                .iter()
                .zip(&self.records)
                .all(|(doc, expected)| record_issue(doc, expected).is_none())
    }

    // Only offer remapping when the whole original file is still present, in
    // order. The worker also checks every previously mapped value under lock.
    fn missing(&self, sources: &[Value], docs: &[Value]) -> Option<String> {
        let [source] = sources else {
            return None;
        };
        if source["sha256"] != self.digest
            || docs.len() != self.records.len()
            || source["row_count"] != docs.len()
        {
            return None;
        }
        let mut mismatch = [false; 5];
        for (i, (doc, record)) in docs.iter().zip(&self.records).enumerate() {
            let [id, title, summary, year, institution] = *record;
            let extra = &doc["extra_metadata"];
            if extra["_source_row_index"] != i + 1
                || extra["_source_relative_path"] != source["relative_path"]
            {
                return None;
            }
            mismatch[0] |= doc["doc_id"] != id;
            mismatch[1] |= doc["title"] != title;
            mismatch[2] |= !field(doc, "raw_text")
                .strip_prefix(title)
                .and_then(|rest| rest.strip_suffix(summary))
                .is_some_and(|join| matches!(join, "\n" | "\n\n"));
            mismatch[3] |= doc["year"].as_u64() != year.parse().ok();
            mismatch[4] |= doc["institution"] != institution;
        }
        let fields = ["编号", "标题", "正文拼接", "年份", "机构"]
            .into_iter()
            .zip(mismatch)
            .filter_map(|(label, missing)| missing.then_some(label))
            .collect::<Vec<_>>();
        (!fields.is_empty()).then(|| {
            format!(
                "已导入 {} 条，{}与课程要求不符。可按原文件修复，保留项目，不会重复导入。",
                docs.len(),
                fields.join("、")
            )
        })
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

fn repair_template(template: &Value) -> anyhow::Result<Value> {
    let mut form = json!({});
    for (i, rule) in mapping_slots(template).iter().enumerate() {
        form[format!("source-{i}")] = rule["source_field"].clone();
        form[format!("required-{i}")] = (rule["required"] == true).into();
    }
    for (key, value) in mapping_fields(template) {
        form[key.as_str()] = if key == "skip_empty" {
            true.into()
        } else {
            value.into()
        };
    }
    textflow_core::ingest::revise(template, &form)
}

fn example(course: usize) -> Option<&'static Example> {
    static EXAMPLES: LazyLock<[Example; 3]> = LazyLock::new(|| {
        [
            Example::new(
                "transport.csv",
                include_bytes!("../../../../resources/coach/transport.csv"),
            ),
            Example::new(
                "batteries.csv",
                include_bytes!("../../../../resources/coach/batteries.csv"),
            ),
            Example::new(
                "institutions.csv",
                include_bytes!("../../../../resources/coach/institutions.csv"),
            ),
        ]
    });
    EXAMPLES.get(course)
}

pub(crate) fn file_name(course: usize) -> Option<&'static str> {
    example(course).map(|e| e.filename)
}

/// Only used after checking the preview against these exact source bytes.
/// Count literal appearances here, before tokenization or filtering.
pub(super) fn first_row_note(course: usize) -> Option<String> {
    let sample = example(course)?;
    let [id, title, excerpt, ..] = sample.records.first()?;
    let word = super::lexicon::phrase(course);
    let title_count = title.matches(word).count();
    let body_count = excerpt.matches(word).count();
    Some(format!(
        "{id} 的标题里有 {title_count} 处「{word}」，条文里有 {body_count} 处。合起来算一份文档，共导入 {} 条。",
        sample.records.len()
    ))
}

fn lesson_column(target: &str) -> Option<&'static str> {
    match target {
        "doc_id" => Some("编号"),
        "title" => Some("标题"),
        "raw_text" => Some("摘要"),
        "year" => Some("年份"),
        "institution" => Some("机构"),
        _ => None,
    }
}

// The general importer can also suggest a single column or a custom profile.
// Only point at that action when it would produce the intended combination.
fn matches_suggestion(template: &Value) -> bool {
    let build = &template["text_build"];
    build["fields"] == json!(["标题", "摘要"])
        && matches!(field(build, "delimiter"), "\n" | "\n\n")
        && ["doc_id", "title", "raw_text", "year", "institution"]
            .into_iter()
            .all(|target| {
                rows(&template["field_mappings"]).iter().any(|rule| {
                    rule["target_field"] == target
                        && rule["source_field"].as_str() == lesson_column(target)
                })
            })
}

// Compare the live controls in display order. The body is multiline, but the
// separator is typed literally into a single-line field. No draft is changed.
pub(crate) fn mapping_fields(template: &Value) -> Vec<(String, String)> {
    let mut fields = vec![
        ("body".into(), "标题\n摘要".into()),
        ("delimiter".into(), "\\n".into()),
        ("skip_empty".into(), "true".into()),
    ];
    for (i, slot) in mapping_slots(template).iter().enumerate() {
        if let Some(name) = lesson_column(field(slot, "target_field")) {
            fields.push((format!("source-{i}"), name.into()));
        }
    }
    fields
}

fn mapping_hint(template: &Value, key: &str) -> Option<String> {
    match key {
        "body" => Some("把原来的列名替换为两行，第一行填「标题」，第二行填「摘要」。".into()),
        "delimiter" => {
            Some("可保留默认分隔符。一个 \\n 换行，两个 \\n 在标题和摘要之间留一行。".into())
        }
        "skip_empty" => Some("勾选「跳过空字段」，缺少某一列内容时就不会多出空行。".into()),
        _ => {
            let index = key.strip_prefix("source-")?.parse::<usize>().ok()?;
            let slots = mapping_slots(template);
            let name = lesson_column(field(slots.get(index)?, "target_field"))?;
            Some(format!("本课选「{name}」列。"))
        }
    }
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
    pub(crate) fn coach_suggestion_ready(&self, course: usize) -> bool {
        self.coach_preview_ready(course)
            && self
                .import_suggestion()
                .as_ref()
                .is_some_and(matches_suggestion)
    }

    // The regular preview may be confirmed independently of the lesson.
    pub(crate) fn lesson_needs_mapping(&self) -> bool {
        self.practice_active()
            && self
                .coach
                .import_lesson(self.pid())
                .is_some_and(|c| self.coach_preview_ready(c) && !self.coach_map_ready(c))
    }

    pub(crate) fn coach_mapping_hint(&self, key: &str) -> Option<String> {
        if !self.practice_active() {
            return None;
        }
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
                .then_some("预览已关闭。请在语料库点「选择文件」，重新选中本课 CSV 并核对字段。");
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
        if self.coach_suggestion_ready(course) {
            return Some("点「使用建议」预览标题和摘要合成的正文，核对后再确认导入。");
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

    pub(super) fn lesson_source_matches(&self, course: usize) -> bool {
        self.project()
            .is_some_and(|p| example(course).is_some_and(|e| e.same_source(&p.source_files)))
    }

    pub(super) fn coach_repair_issue(&self, course: usize) -> Option<String> {
        let project = self.project()?;
        if self.busy.is_some()
            || self.import.active
            || self.graph.dirty
            || self.coach.import_lesson(self.pid()) != Some(course)
            || !project.run_history.is_empty()
            || !project.corpus_views.is_empty()
            || !project.review_tasks.is_empty()
            || !project.experiment_specs.is_empty()
            || project
                .workflow_definitions
                .iter()
                .any(|flow| !flow.nodes.is_empty())
        {
            return None;
        }
        example(course)?.missing(&project.source_files, &self.ws.corpus)
    }

    pub(super) fn confirm_coach_repair(
        &mut self,
        course: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(issue) = self.coach_repair_issue(course) else {
            return;
        };
        if !self.practice_visible() {
            return;
        }
        let Some(project) = self.project() else {
            return;
        };
        let Ok(template) = repair_template(&project.import_template) else {
            self.practice_failed(
                "导入模板不完整。请到「语料库」核对字段映射，已导入的文档会保留。",
            );
            cx.notify();
            return;
        };
        let command = json!({"project_id":project.id, "remap_source":{
            "sha256":project.source_files[0]["sha256"],
            "previous_template":project.import_template,
            "template":template
        }});
        self.ask(
            Question::new("修复现有练习资料？", format!("{issue} 将按「编号」更新文档编号，映射标题、年份、机构，用标题和摘要构造正文。若待修复的字段已改过，将保留改动并取消本次修复。"), "修复并继续"),
            Confirm::Submit(Op::UpdateCorpusDocument, command), w, cx
        );
    }
}

const EXISTING_DATA: &str = "现有资料与练习要求不一致，已保留原项目。请在空白项目重新开始本课。";
const OTHER_PREVIEW: &str = "当前预览与本课文件不符。可继续处理当前文件，或点「返回语料库」取消预览，再点「选择文件」选中本课 CSV。";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::{Bookmark, Goal, tasks::Task};
    use crate::{Config, Op, PathBuf, engine::Session, json};
    use textflow_core::ingest::revise;

    #[test]
    fn practice_compares_the_fields_the_reader_will_use() {
        for value in ["标题\n摘要\n", "\r\n标题\r\n摘要\r\n", " 标题 \n \n摘要 \n"] {
            assert!(matches_field("body", value, "标题\n摘要"));
        }
        for other in ["摘要\n标题", "标题", "标题\n摘要\n年份"] {
            assert!(!matches_field("body", other, "标题\n摘要"));
        }
        assert!(!matches_field("delimiter", "\\n ", "\\n"));
        assert!(matches_field("delimiter", "\\n", "\\n"));
        assert!(matches_field("delimiter", "\\n\\n", "\\n"));
        assert!(!matches_field("delimiter", "\\n\\n\\n", "\\n"));
    }

    #[test]
    fn only_an_intact_course_import_can_offer_repair_and_lists_exact_mismatches() {
        let ex = Example::new(
            "one.csv",
            "编号,标题,摘要,年份,机构\nT1,标题,内容,2026,机构\n".as_bytes(),
        );
        let mut source = json!({"sha256":ex.digest,"relative_path":"saved","row_count":1});
        let one = json!({"doc_id":"auto","title":"one","raw_text":"标题\n内容","year":null,"institution":"机构","extra_metadata":{"_source_row_index":1,"_source_relative_path":"saved"}});
        let docs = [one];
        let missing = ex.missing(std::slice::from_ref(&source), &docs).unwrap();
        assert!(
            missing.contains("编号、标题、年份")
                && !missing.contains("正文拼接")
                && !missing.contains("机构")
        );
        assert_eq!(ex.missing(std::slice::from_ref(&source), &[]), None);
        source["sha256"] = json!("other");
        assert_eq!(ex.missing(&[source], &docs), None);
    }

    // Reproduce a complete form submission in tests, including untouched
    // optional columns. Production guidance can only read the current form.
    fn mapped_template(template: &Value, include_title: bool) -> anyhow::Result<Value> {
        let mut form = json!({});
        for (i, rule) in mapping_slots(template).iter().enumerate() {
            form[format!("source-{i}")] = rule["source_field"].clone();
            form[format!("required-{i}")] = (rule["required"] == true).into();
        }
        for (key, value) in mapping_fields(template) {
            form[&key] = match key.as_str() {
                "skip_empty" => (value == "true").into(),
                "body" if !include_title => "摘要".into(),
                _ => value.into(),
            };
        }
        revise(template, &form)
    }

    #[test]
    fn coach_field_advice_follows_the_actual_form_slots() {
        let template = json!({"field_mappings": [
            {"target_field":"institution"},
            {"target_field":"custom"},
            {"target_field":"raw_text"},
            {"target_field":"doc_id"}
        ]});
        assert_eq!(
            mapping_fields(&template),
            [
                ("body", "标题\n摘要"),
                ("delimiter", "\\n"),
                ("skip_empty", "true"),
                ("source-0", "机构"),
                ("source-2", "摘要"),
                ("source-3", "编号"),
                ("source-4", "标题"),
                ("source-5", "年份"),
            ]
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
        );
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
        assert!(
            mapping_hint(&template, "skip_empty")
                .unwrap()
                .contains("勾选")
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
    fn file_picker_describes_the_actual_order_and_sources_in_each_csv() {
        let groups: [&[&str]; 3] = [
            &["《城市轨道交通运营管理规定》", "《城市公共交通条例》"],
            &["《新能源汽车废旧动力电池回收和综合利用管理暂行办法》"],
            &["杭州", "遂宁", "平凉"],
        ];
        for (course, names) in groups.into_iter().enumerate() {
            let records = &example(course).unwrap().records;
            let note = crate::coach::COURSES[course].source;
            assert_eq!(records.len(), 18);
            assert!(note.contains("18 条"));
            for (source, block) in names.iter().zip(records.chunks(18 / names.len())) {
                assert!(note.contains(*source));
                assert!(block.iter().all(|row| row[1].contains(*source)));
            }
        }
    }

    #[test]
    fn lessons_use_real_csv_previews_and_preserve_the_reader_digest() -> anyhow::Result<()> {
        let resources = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))?;
        let blank: Value = serde_json::from_str(include_str!(
            "../../../../resources/bundled_sample_workspace/blank/project.json"
        ))?;
        let generic = &blank["import_template"];
        assert_eq!(*generic, catalog["profiles"][0]);
        let mut reader = Session::new(Config {
            workspace: PathBuf::new(),
            resources: resources.clone(),
        });
        assert_eq!(file_name(3), None);
        for (course, filename) in ["transport.csv", "batteries.csv", "institutions.csv"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(file_name(course), Some(filename));
            let example = example(course).unwrap();
            assert_eq!(example.records.len(), 18);
            let mut draft = Import {
                active: true,
                paths: vec![resources.join("coach").join(filename)],
                template: generic.clone(),
                ..Default::default()
            };
            // The untouched English profile can read all 18 records, even
            // though the Chinese columns still need mapping by the learner.
            draft.preview = reader.call(Op::InspectSources,
                &json!({"file_paths":draft.paths, "import_template":draft.template, "interactive":true}),
                |_| {})?;
            assert!(example.preview(&draft));
            assert!(!example.mapped(&draft));
            assert_eq!(
                draft.preview["samples"][0]["examples"][0]["mapped"]["raw_text"],
                ""
            );
            assert_eq!(draft.confirmation()?["import_template"], *generic);
            let suggested = draft.preview["samples"][0]["suggested_template"].clone();
            assert!(matches_suggestion(&suggested), "{filename} {suggested}");
            assert!(!matches_suggestion(&draft.template));
            let mut incomplete = suggested.clone();
            incomplete["text_build"]["fields"] = json!(["摘要"]);
            assert!(!matches_suggestion(&incomplete));
            incomplete = suggested.clone();
            incomplete["field_mappings"][0]["source_field"] = json!("未知列");
            assert!(!matches_suggestion(&incomplete));
            // Follow the same explicit opt-in as the preview button. The
            // reader, not the assistant, constructs the actual document.
            draft.template = suggested;
            draft.preview = reader.call(Op::InspectSources,
                &json!({"file_paths":draft.paths, "import_template":draft.template, "interactive":true}),
                |_| {})?;
            assert!(example.mapped(&draft));
            assert_eq!(
                draft.confirmation()?["readers"][0]["sha256"],
                example.digest
            );
            let first = &draft.preview["samples"][0]["examples"][0]["mapped"];
            let [id, title, excerpt, ..] = example.records[0];
            let term = crate::coach::lexicon::phrase(course);
            let in_title = title.matches(term).count();
            let in_body = excerpt.matches(term).count();
            assert_eq!(
                field(first, "raw_text").matches(term).count(),
                in_title + in_body
            );
            let note = first_row_note(course).unwrap();
            assert!(note.contains(id) && note.contains(term));
            assert!(note.contains(&format!("标题里有 {in_title} 处")));
            assert!(note.contains(&format!("条文里有 {in_body} 处")));
            for include_title in [false, true] {
                draft.template = mapped_template(generic, include_title)?;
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
        assert!(lesson.same_source(std::slice::from_ref(&src)));
        assert!(!lesson.same_source(&[json!({"sha256":"other","filename":lesson.filename})]));
        assert!(!lesson.same_source(&[src.clone(), src.clone()]));
        assert!(lesson.imported(std::slice::from_ref(&src), &docs));
        assert!(!lesson.imported(&[src.clone(), src.clone()], &docs));
        assert!(!lesson.imported(&[json!({"sha256":"private"})], &docs));
        docs[17]["raw_text"] = json!("修改过的内容");
        assert!(!lesson.imported(&[src], &docs));
        assert!(example(3).is_none());
    }
}
