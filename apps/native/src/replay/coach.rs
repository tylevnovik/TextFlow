//! Verify the first-run guide through its visible buttons in a clean workspace.
use super::*;
use std::fmt::Write as _;

mod recovery;

pub(super) const CHECKPOINT_COLUMNS: &str =
    "course,step,action,page,documents,nodes,edges,runs,table,rows\n";

const LESSON: [&str; 18] = [
    "preview",
    "mapping",
    "import",
    "sheet",
    "phrase",
    "inputs",
    "preparation",
    "statistics",
    "links",
    "layout",
    "saved",
    "run",
    "selection",
    "evidence",
    "tuned",
    "rerun",
    "comparison",
    "export",
];

pub(super) struct Practice {
    name: &'static str,
    first_id: &'static str,
    pub(super) title: &'static str,
    excerpt: &'static str,
    year: u64,
    pub(super) institution: &'static str,
    pub(super) dictionary: &'static str,
    pub(super) phrase: &'static str,
    first_mentions: usize,
    analysis: &'static str,
    pub(super) table: &'static str,
    pub(super) sizes: [usize; 2],
    nodes: usize,
    parameter: &'static str,
    initial: u64,
    trial: u64,
}

// Keep these expectations separate from the guide's own row lookup. The
// first article, selected result, comparison and exported table must agree.
pub(super) const PRACTICES: [Practice; 3] = [
    Practice {
        name: "transport",
        first_id: "T01",
        title: "《城市轨道交通运营管理规定》第三条",
        excerpt: "城市轨道交通运营管理应当遵循以人民为中心",
        year: 2018,
        institution: "交通运输部",
        dictionary: "交通短语",
        phrase: "轨道交通",
        first_mentions: 2,
        analysis: "frequency_statistics",
        table: "frequency_table",
        sizes: [238, 31],
        nodes: 9,
        parameter: "min_term_frequency",
        initial: 1,
        trial: 3,
    },
    Practice {
        name: "batteries",
        first_id: "P01",
        title: "《新能源汽车废旧动力电池回收和综合利用管理暂行办法》第五条",
        excerpt: "国家建立和完善废旧动力电池综合利用标准体系",
        year: 2025,
        institution: "工业和信息化部、国家发展改革委、生态环境部、交通运输部、商务部、市场监管总局",
        dictionary: "回收短语",
        phrase: "综合利用",
        first_mentions: 4,
        analysis: "cooccurrence_analysis",
        table: "cooccurrence_table",
        sizes: [1023, 55],
        nodes: 9,
        parameter: "cooccurrence_window",
        initial: 5,
        trial: 2,
    },
    Practice {
        name: "institutions",
        first_id: "R01",
        title: "《杭州市海绵城市建设管理办法》第二十五条第一款",
        excerpt: "城乡建设主管部门应当统筹开展海绵城市建设的宣传活动",
        year: 2023,
        institution: "杭州市人民政府",
        dictionary: "海绵城市短语",
        phrase: "海绵城市",
        first_mentions: 4,
        analysis: "institution_keyword_analysis",
        table: "institution_keyword_cooccurrence",
        sizes: [172, 51],
        nodes: 10,
        parameter: "top_k_per_doc",
        initial: 10,
        trial: 3,
    },
];

impl Practice {
    fn first_record(&self, row: &Value) -> bool {
        let text = field(row, "raw_text");
        row["doc_id"] == self.first_id
            && row["title"] == self.title
            && row["year"] == self.year
            && row["institution"] == self.institution
            && text.strip_prefix(self.title).is_some_and(|body| {
                body.starts_with('\n') && body.trim_start().starts_with(self.excerpt)
            })
            && text.matches(self.phrase).count() == self.first_mentions
    }

    pub(super) fn sample(&self, document: bool, row: &Value) -> bool {
        match self.table {
            "frequency_table" => row["term"] == self.phrase && row["tf"] == 21 && row["df"] == 10,
            "cooccurrence_table" => {
                let pair = [field(row, "term_a"), field(row, "term_b")];
                pair.contains(&"动力电池")
                    && pair.contains(&self.phrase)
                    && row["cooccurrence_count"] == 98
                    && row["document_support"] == 18
            }
            "institution_keyword_cooccurrence" if document => {
                row["scope"] == "doc"
                    && row["doc_id"] == self.first_id
                    && row["keyword"] == self.phrase
                    && row["rank"] == 1
            }
            "institution_keyword_cooccurrence" => {
                row["keyword"] == self.phrase
                    && row["institution"] == self.institution
                    && row["year"] == self.year
                    && row["cooccurrence_count"] == 2
            }
            _ => false,
        }
    }

    pub(super) fn comparison(&self, caption: &str) -> bool {
        match self.name {
            "transport" => {
                caption.contains("仍出现 21 次，覆盖 10 条")
                    && caption.contains("21/546")
                    && caption.contains("21/294")
            }
            "batteries" => {
                caption.contains("从 98 次变为 6 次") && caption.contains("从 18 条变为 3 条")
            }
            "institutions" => {
                caption.contains("从 3 行变为 2 行")
                    && caption.contains("从 9 条变为 4 条")
                    && caption.contains("R01 原排第 1")
            }
            _ => false,
        }
    }
}

fn table_rows(run: &Value, table: &str) -> Option<u64> {
    rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == table && a["kind"] == "table")?["row_count"]
        .as_u64()
}

pub(super) fn blank_project(s: &Studio) -> bool {
    s.page == Page::Corpus
        && s.ws.corpus.is_empty()
        && s.graph.draft.nodes.is_empty()
        && s.graph.draft.edges.is_empty()
        && !s.graph.dirty
        && s.project().is_some_and(|p| {
            overview::tutorial::project(p).is_none()
                && p.source_files.is_empty()
                && p.run_history.is_empty()
                && p.result_counts.values().all(|count| *count == 0)
                && p.dictionary_set.collections.len() == 8
                && p.dictionary_set
                    .collections
                    .values()
                    .all(|group| group.tables.is_empty())
        })
}

pub(super) fn blank_form(s: &Studio) -> bool {
    s.editor.as_ref().is_some_and(|e| {
        e.form.title == "新建项目"
            && e.line_input("name").is_some()
            && e.form
                .fields
                .iter()
                .any(|item| item.key == "starter" && item.value == "false")
    })
}

fn selected_example(s: &Studio, course: &Practice) -> bool {
    let Some(row) = s.selected() else {
        return false;
    };
    if s.page != Page::Results || s.analysis.key != course.table || s.analysis.quick.is_some() {
        return false;
    }
    course.sample(false, &row)
}

fn evidence(s: &Studio, course: &Practice, selected: &Value) -> bool {
    let Some(reader) = s.analysis.evidence.as_ref() else {
        return false;
    };
    let data = &reader.data;
    if data.occurrences == 0 || data.documents.is_empty() || data.result_key != s.analysis.key {
        return false;
    }
    let note = s.coach_instruction();
    if !note.contains(&data.documents[reader.doc].id) {
        return false;
    }
    match course.table {
        "frequency_table" => {
            data.target.term == course.phrase
                && selected["tf"] == data.occurrences
                && selected["df"] == data.documents.len()
        }
        "cooccurrence_table" => {
            data.window == Some(course.initial as usize)
                && selected["term_a"] == data.target.term
                && data.target.second.as_deref() == selected["term_b"].as_str()
                && selected["cooccurrence_count"] == data.occurrences
        }
        _ => {
            data.result_key == "keyword_result"
                && data.documents.len() == 1
                && selected["keyword"] == data.target.term
                && s.selected().is_some_and(|row| {
                    course.sample(true, &row) && row["doc_id"] == data.documents[0].id
                })
                && s.ws.corpus.iter().any(|doc| {
                    doc["doc_id"] == data.documents[0].id
                        && doc["institution"] == selected["institution"]
                        && doc["year"] == selected["year"]
                })
        }
    }
}

pub(super) fn check_export(export: &Value) -> Result<()> {
    ensure!(
        rows(&export["missing_formats"]).is_empty(),
        "missing export format"
    );
    let [table] = rows(&export["tables"]) else {
        anyhow::bail!("expected the selected analysis table only")
    };
    ensure!(
        export["scope"] == "current"
            && !field(export, "current_table").is_empty()
            && table["key"] == export["current_table"],
        "wrong table in CSV receipt"
    );
    let file = rows(&export["files"])
        .iter()
        .find(|f| f["format"] == "csv")
        .context("missing CSV export")?;
    let path = std::path::Path::new(field(file, "path"));
    ensure!(
        path.extension().is_some_and(|ext| ext == "csv") && path.metadata()?.len() > 0,
        "no data in CSV export"
    );
    Ok(())
}

pub(super) fn playback_checkpoint(
    s: &Studio,
    step: usize,
    project: &str,
    selected: &mut Value,
    report: &mut String,
) -> Result<()> {
    let practice = s
        .coach
        .active_course()
        .and_then(|i| PRACTICES.get(i))
        .context("missing course at playback checkpoint")?;
    checkpoint(s, step, project, practice, selected, report)?;
    if step == 13 {
        *selected = s
            .selected()
            .context("missing selected lesson row")?
            .into_owned();
    }
    Ok(())
}

/// Verify the effects of the ordinary project operations, independently of
/// the guide's own criteria for advancing to the next step.
fn checkpoint(
    s: &Studio,
    step: usize,
    project: &str,
    course: &Practice,
    selected: &Value,
    report: &mut String,
) -> Result<()> {
    let p = s.project().context("coach lost the active project")?;
    ensure!(p.id == project, "the coach switched projects");
    let draft = &s.graph.draft;
    let sheets = || {
        p.dictionary_set
            .collections
            .get("phrase_lexicon")
            .and_then(|group| group.tables.first())
    };
    let has = |kind: &str| draft.nodes.iter().any(|node| node.node_type == kind);
    let count = |run: &Value| table_rows(run, course.table);
    let passed = match step {
        1 => {
            s.import.active
                && s.import.preview["samples"][0]["count"] == 18
                && s.ws.corpus.is_empty()
                && s.project()
                    .is_some_and(|p| p.import_template == s.import.template)
        }
        2 => {
            s.import.active
                && s.ws.corpus.is_empty()
                && rows(&s.import.template["text_build"]["fields"]).len() == 2
                && rows(&s.import.preview["samples"][0]["examples"][0]["text_sources"]).len() == 2
                && course.first_record(&s.import.preview["samples"][0]["examples"][0]["mapped"])
        }
        3 => {
            !s.import.active
                && s.ws.corpus.len() == 18
                && s.ws
                    .corpus
                    .first()
                    .is_some_and(|doc| course.first_record(doc))
        }
        4 => sheets().is_some_and(|sheet| sheet.entry_count == 0 && sheet.editable),
        5 => {
            sheets().is_some_and(|sheet| sheet.entry_count == 1)
                && rows(&s.dict.loaded["entries"])
                    .iter()
                    .any(|entry| entry["source"] == course.phrase && entry["enabled"] == true)
        }
        6 => draft.nodes.len() == 2 && has("corpus_input") && has("dictionary_input"),
        7 => draft.nodes.len() == 7 && has("clean_text") && has("tokenize") && has("filter_terms"),
        8 => draft.nodes.len() == course.nodes && has(course.analysis) && has("save_csv"),
        9 => draft.edges.len() == course.nodes - 1 && s.graph.dirty,
        10 => {
            draft.edges.len() == course.nodes - 1
                && draft.edges.iter().all(|edge| {
                    draft
                        .node(&edge.from_node)
                        .zip(draft.node(&edge.to_node))
                        .is_some_and(|(a, b)| a.position.x < b.position.x)
                })
        }
        11 => !s.graph.dirty && s.ws.workflow() == Some(draft) && p.run_history.is_empty(),
        12 | 16 => {
            let run = p.latest().context("missing saved run")?;
            let n = count(run).with_context(|| format!("missing {}", course.table))?;
            let correct_run = if step == 12 {
                p.run_history.len() == 1
            } else {
                p.run_history.len() == 2
                    && count(&p.run_history[0]).is_some_and(|old| old > n)
                    && p.run_history[0]["workflow_hash"] != run["workflow_hash"]
            };
            correct_run
                && run["status"] == "completed"
                && run["processed_document_count"] == 18
                && n == course.sizes[usize::from(step == 16)] as u64
                && !s.graph.dirty
        }
        13 => selected_example(s, course),
        14 => evidence(s, course, selected),
        15 => {
            s.graph.dirty
                && draft
                    .nodes
                    .iter()
                    .any(|n| n.config[course.parameter] == course.trial)
        }
        17 => s.editor.as_ref().is_some_and(|editor| {
            let summary = s.coach_instruction();
            let fields = &editor.form.fields;
            editor.form.title == "运行对比"
                && p.run_history.len() == 2
                && fields.iter().all(|f| f.label != "这次改动的影响")
                && fields.iter().any(|f| {
                    f.label == "执行统计"
                        && f.value
                            .lines()
                            .any(|line| line.starts_with("处理文档") && line.contains("18 → 18"))
                })
                && fields
                    .iter()
                    .any(|f| f.label == "流程配置" && f.value == "流程版本有变化")
                && course.comparison(&summary)
                && count(&p.run_history[0])
                    .zip(count(&p.run_history[1]))
                    .is_some_and(|(a, b)| summary.contains(&format!("上次 {a}，本次 {b}")))
                && fields.last().is_some_and(|field_pair| {
                    let a = field(&p.run_history[0], "run_id");
                    let b = field(&p.run_history[1], "run_id");
                    !a.is_empty() && !b.is_empty() && field_pair.value == format!("{a}\n{b}")
                })
        }),
        18 => {
            let receipt = s.export.as_ref().context("no saved export")?;
            check_export(receipt)?;
            let latest = p.latest().context("missing run for export")?;
            ensure!(
                receipt["current_table"] == course.table
                    && receipt["run_id"] == latest["run_id"]
                    && receipt["tables"][0]["rows"]
                        .as_u64()
                        .is_some_and(|n| n > 0 && Some(n) == count(latest)),
                "receipt does not match the target table of the second run"
            );
            s.editor
                .as_ref()
                .is_some_and(|editor| editor.form.title.starts_with("导出完成"))
        }
        _ => false,
    };
    ensure!(
        passed,
        "{} step {step} did not produce the expected result on {:?}, notice {:?}, editor {:?}",
        course.name,
        s.page,
        s.notice.failure(),
        s.editor.as_ref().map(|e| &e.form.title)
    );
    writeln!(
        report,
        "{},{step},{},{:?},{},{},{},{},{},{}",
        course.name,
        LESSON[step - 1],
        s.page,
        s.ws.corpus.len(),
        draft.nodes.len(),
        draft.edges.len(),
        p.run_history.len(),
        course.table,
        p.latest().and_then(count).unwrap_or_default()
    )?;
    Ok(())
}

impl Host {
    /// Controls on the card must be reachable within its own bounds, not
    /// merely present somewhere in the window's off-screen layout.
    pub(super) fn coach_card_button(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        let card = self.visible_target("coach-panel", 0, cx)?;
        let button = self.visible_target(id, 0, cx)?;
        ensure!(
            card.contains(&button.center()),
            "{id} {button:?} is outside card {card:?}"
        );
        capture::checked_click(self.h, id, 0, (12., 12.), cx)
    }

    pub(super) fn coach_collapsed(&self, cx: &mut AsyncApp) -> Result<()> {
        // visible_target redraws first, so a dismissed card cannot leave an old probe.
        self.visible_target("coach-open", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, cx| !s.coach.visible()
                && !s.coach.welcome
                && !cx
                    .global::<capture::Preview>()
                    .rects
                    .contains_key("coach-panel"))?,
            "expected only the floating assistant button"
        );
        Ok(())
    }

    pub(super) async fn open_reference(&self, cx: &mut AsyncApp) -> Result<()> {
        let origin = self.update(cx, |s, _, _| s.page)?;
        self.coach_card_button("coach-reference", cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-reference-1", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.page == origin && s.editor.is_none())?);
        if origin != Page::Projects {
            self.frame("reference-projects-entry", cx).await?;
            self.press_tour_target(crate::coach::Subject::Page(Page::Projects), cx)
                .await?;
        }
        let enter = self.visible_target("tutorial-open-1", 0, cx)?;
        ensure!(
            self.visible_target("orb-highlight", 0, cx)?
                .contains(&enter.center()),
            "the reference guide should point to the actual project Enter control"
        );
        capture::checked_click(self.h, "tutorial-open-1", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        self.visible_target("coach-open", 0, cx)?;
        self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.orb_reference_hint().is_some())?,
            "choosing a reference project should keep the assistant open on this overview"
        );
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.welcome
                && !s.coach.visible()
                && s.page == Page::Overview
                && s.project().and_then(overview::tutorial::project).is_some()
                && !s.ws.corpus.is_empty())?,
            "the welcome screen did not open a teaching project"
        );
        Ok(())
    }

    // The import, dictionary and semantic regressions deliberately use the
    // optional starter workflow. A normal Ctrl+N must start with it off.
    pub(super) async fn select_starter(&self, cx: &mut AsyncApp) -> Result<()> {
        let selection = |cx: &mut AsyncApp| {
            self.update(cx, |s, _, _| {
                let form = &s.editor.as_ref()?.form;
                let flag = form.fields.iter().find(|item| item.key == "starter")?;
                Some(flag.value == "true")
            })
        };
        ensure!(
            selection(cx)? == Some(false),
            "Ctrl+N should default to a blank project"
        );
        capture::checked_click(self.h, "form-switch-starter", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            selection(cx)? == Some(true),
            "the starter checkbox did not turn on"
        );
        Ok(())
    }

    // Inspect the rendered text, including the completion card. A complete
    // caption in the model alone does not prove that its last line fits.
    pub(super) fn check_practice_copy(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, _| {
            if s.coach.active_course().is_some() && (s.practice_visible() || s.coach.completed()) {
                let overflow = s.practice_copy_overflow();
                ensure!(
                    overflow <= px(1.),
                    "{name}: step {} at {:?} hides {overflow:?} of the practice text: {}",
                    s.coach.step_number(),
                    w.viewport_size(),
                    s.coach_instruction()
                );
            }
            Ok(())
        })?
    }

    async fn coach_frames(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        // Keep the current size first so the subsequent click alternates
        // between a full desktop and the smallest supported window.
        let mut sizes = [("", (1280., 800.)), ("compact-", (724., 501.))];
        if self.update(cx, |s, _, _| s.compact)? {
            sizes.reverse();
        }
        for (prefix, dimensions) in sizes {
            capture::resize(self.h, dimensions, cx).await?;
            let frame = format!("{prefix}coach-{name}");
            self.frame(&frame, cx).await?;
            self.check_practice_copy(&frame, cx)?;
            if name.ends_with("-01-preview") {
                let card = self.visible_target("coach-panel", 0, cx)?;
                let orb = self.visible_target("coach-open", 0, cx)?;
                for id in ["mapping", "confirm-import", "source-options", "orb-reading"] {
                    let target = self.visible_target(id, 0, cx)?;
                    ensure!(
                        target.intersect(&card).is_empty() && target.intersect(&orb).is_empty(),
                        "assistant obscures {id} in {name} at {dimensions:?}: {card:?}/{orb:?} vs {target:?}"
                    );
                }
            }
            if name == "institutions-document-target" || name.ends_with("-13-selection") {
                cx.update(|cx| {
                    self.h.update(cx, |_, w, cx| -> Result<()> {
                        cx.global_mut::<capture::Preview>().rects.clear();
                        w.refresh();
                        w.draw(cx).clear(cx);
                        let selected =
                            capture::check_target("result-selected-row", 0, (110., 16.), w, cx)?;
                        let area = self
                            .view
                            .read(cx)
                            .grid
                            .scroll
                            .0
                            .borrow()
                            .base_handle
                            .bounds();
                        ensure!(
                            area.contains(&selected.center()),
                            "selected result is outside the visible rows at {name} {dimensions:?}"
                        );
                        Ok(())
                    })
                })??;
            }
        }
        Ok(())
    }

    pub(super) async fn coach_step(&self, number: usize, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        self.update(cx, |s, _, _| {
            let actual = s.coach.step_number();
            ensure!(
                s.coach.visible() && actual == number,
                "expected guide step {number}, got {actual} on {:?}, notice {:?}, editor {:?}",
                s.page,
                s.notice.failure(),
                s.editor.as_ref().map(|e| &e.form.title)
            );
            Ok(())
        })?
    }

    /// A search hit is useful only if it reaches the live field. Redraw
    /// after the scroll anchor settles to exclude stale capture geometry.
    async fn coach_parameter_field(
        &self,
        course: &Practice,
        expected: u64,
        name: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let key = course.parameter;
        self.ready(cx).await?;
        self.frame(name, cx).await?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let s = self.view.read(cx);
                let editor = s.editor.as_ref().context("missing guided node editor")?;
                let input = editor
                    .line_input(key)
                    .with_context(|| format!("missing {key} field"))?;
                ensure!(
                    s.page == Page::Workflow
                        && !s.graph.dirty
                        && editor.error.is_none()
                        && input.focus_handle(cx).is_focused(w)
                        && input.read(cx).value().as_str().parse::<u64>() == Ok(expected),
                    "guidance did not focus {key} at its saved value {expected}"
                );
                let marker =
                    capture::check_target(&format!("form-coach-{key}"), 0, (64., 24.), w, cx)?;
                let target =
                    capture::check_target(&format!("form-input-{key}"), 0, (24., 16.), w, cx)?;
                let card = capture::check_target("coach-panel", 0, (48., 36.), w, cx)?;
                let orb = capture::check_target("coach-open", 0, (24., 24.), w, cx)?;
                ensure!(
                    marker.contains(&target.center())
                        && !card.contains(&target.center())
                        && !orb.contains(&target.center()),
                    "the highlighted {key} input is not reachable under the assistant"
                );
                Ok(())
            })
        })??;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft))?,
            "locating {key} or cancelling the editor changed the saved graph"
        );
        Ok(())
    }

    pub(super) async fn manual_choices(&self, cx: &mut AsyncApp) -> Result<()> {
        if self.visible_target("coach-manual", 0, cx).is_ok() {
            self.coach_card_button("coach-manual", cx)?;
            self.ready(cx).await?;
        }
        self.visible_target("coach-start", 0, cx)?;
        ensure!(
            self.visible_target("coach-short", 0, cx).is_err()
                && self.visible_target("coach-reference", 0, cx).is_err(),
            "manual topic selection still offers an unrelated sample"
        );
        Ok(())
    }

    pub(super) async fn practice_start(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        use crate::coach::Subject;
        self.manual_choices(cx).await?;
        let course = self.update(cx, |s, _, _| s.coach.course + 1)?;
        let capture_steps = std::env::var("TEXTFLOW_CAPTURE_MANUAL_ALL").as_deref() == Ok("1");
        if capture_steps {
            self.frame(&format!("course-{course}-topic"), cx).await?;
        }
        let projects = self.update(cx, |s, _, _| {
            s.recent_folder = Some(s.workspace_dir.clone());
            s.ws.recent_projects.len()
        })?;
        self.coach_card_button("coach-start", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible()
                && s.ws.recent_projects.len() == projects
                && s.editor.is_none())?,
            "opening a lesson must not create a project or a form"
        );
        if self.update(cx, |s, _, _| s.page != Page::Projects)? {
            self.practice_press(cx).await?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.practice_target()
                == Some(Subject::Control("create".into())))?,
            "the regular create button must be the first action"
        );
        if capture_steps {
            self.frame(&format!("course-{course}-create"), cx).await?;
        }
        self.practice_press(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| blank_form(s)
                && s.editor
                    .as_ref()
                    .is_some_and(
                        |e| e.guide_value("name", cx).as_deref() == Some("")
                    ))?,
            "name, description and starter must use the ordinary blank form"
        );
        self.frame(&format!("course-{course}-blank-form"), cx)
            .await?;
        capture::checked_click(self.h, "practice-hit", 0, (12., 12.), cx)?;
        self.type_value(name, cx).await?;
        if capture_steps {
            self.frame(&format!("course-{course}-confirm"), cx).await?;
        }
        self.practice_press(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.recent_projects.len() == projects + 1
                && s.project()
                    .is_some_and(|p| p.name == name && p.description.is_empty())
                && blank_project(s))?,
            "real project name or empty initial state was lost"
        );
        Ok(())
    }

    pub(super) async fn type_value(&self, value: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        )?;
        if let Some(movie) = &self.movie {
            movie.wait(self, 550, cx)?;
        }
        for c in value.chars() {
            if c == '\n' {
                self.key("enter", cx)?;
                continue;
            }
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| -> Result<()> {
                    let key = Keystroke {
                        key: c.to_string(),
                        key_char: Some(c.to_string()),
                        ..Default::default()
                    };
                    ensure!(
                        w.dispatch_keystroke(key, cx),
                        "focused GPUI input did not receive {c:?}"
                    );
                    w.draw(cx).clear(cx);
                    Ok(())
                })
            })??;
            if let Some(movie) = &self.movie {
                movie.wait(self, 210, cx)?;
            }
        }
        self.ready(cx).await
    }

    pub(super) fn practice_text(&self, key: &str, cx: &mut AsyncApp) -> Result<String> {
        self.update(cx, |s, _, _| {
            let index = s.coach.active_course().context("text outside course")?;
            let course = &PRACTICES[index];
            Ok(match key {
                "body" => "标题\n摘要".into(),
                "delimiter" => "\\n".into(),
                "name" => course.dictionary.into(),
                "source" => course.phrase.into(),
                param if param == course.parameter => course.trial.to_string(),
                _ => anyhow::bail!("unexpected guided text {key}"),
            })
        })?
    }

    pub(super) async fn practice_press(&self, cx: &mut AsyncApp) -> Result<()> {
        let state = |s: &Studio| {
            (
                s.coach.step_number(),
                s.page,
                s.editor.as_ref().map(|e| e.form.title.clone()),
                s.practice_caption(),
                s.practice_target(),
                s.analysis.evidence.as_ref().map(|e| (e.doc, e.occurrence)),
                s.graph.draft.nodes.len(),
                s.graph.draft.edges.len(),
            )
        };
        let before = self.update(cx, |s, _, _| state(s))?;
        let hit = self
            .visible_target("practice-hit", 0, cx)
            .with_context(|| format!("no action in {before:?}"))?;
        let card = self.visible_target("coach-panel", 0, cx)?;
        let ball = self.visible_target("coach-open", 0, cx)?;
        let exit = self.visible_target("practice-exit", 0, cx)?;
        ensure!(
            card.contains(&exit.center()),
            "exercise exit is outside the card in {before:?}"
        );
        if !card.contains(&hit.center()) {
            ensure!(
                !ball.contains(&hit.center()) && hit.intersect(&card).is_empty(),
                "assistant covers {:?} at {hit:?}: card {card:?}, orb {ball:?}",
                before.4
            );
            ensure!(
                self.visible_target("orb-highlight", 0, cx)?
                    .contains(&hit.center()),
                "hit is not on the highlighted target"
            );
        }
        ensure!(
            !card.contains(&hit.center()),
            "no substitute action in the assistant"
        );
        capture::checked_click(self.h, "practice-hit", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        if matches!(&before.4, Some(crate::coach::Subject::Control(id)) if id == "form-select-scope")
        {
            // The ordinary export picker lists all tables, then the current table.
            self.key("home", cx)?;
            self.key("down", cx)?;
            self.key("enter", cx)?;
            self.ready(cx).await?;
        }
        if let Some(crate::coach::Subject::Control(id)) = &before.4
            && let Some(key) = id.strip_prefix("form-input-")
        {
            let value = self.practice_text(key, cx)?;
            self.type_value(&value, cx).await?;
            let actual = self.update(cx, |s, _, cx| {
                s.editor.as_ref().and_then(|e| e.guide_value(key, cx))
            })?;
            ensure!(
                actual.as_deref() == Some(&value),
                "typed {key}: wanted {value:?}, found {actual:?}"
            );
        }
        let after = self.update(cx, |s, _, _| state(s))?;
        ensure!(
            after != before,
            "exercise click had no effect at {before:?} / {hit:?} / {card:?}"
        );
        ensure!(
            before.0 == 0 || after.0 == 1 || (before.0..=before.0 + 1).contains(&after.0),
            "click jumped {before:?} → {after:?}"
        );
        Ok(())
    }

    pub(super) async fn practice_step(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        self.coach_step(step, cx).await?;
        for _ in 0..64 {
            self.practice_press(cx).await?;
            if self.update(cx, |s, _, _| s.coach.step_number() == step + 1)? {
                return self.coach_step(step + 1, cx).await;
            }
        }
        anyhow::bail!("exercise step {step} did not advance")
    }

    // Navigate with the actual sidebar while a prompt is visible. The guide
    // should wait for the original data, even if the user changes page.
    async fn practice_detour(&self, cx: &mut AsyncApp) -> Result<()> {
        use crate::coach::Subject;
        let pid = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.press_tour_target(Subject::Page(Page::Projects), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Projects
                && s.pid() == pid
                && s.coach.step_number() == 1
                && s.practice_target() == Some(Subject::Page(Page::Corpus)))?,
            "the guide blocked a sidebar click or lost the import step"
        );
        self.frame("coach-detour", cx).await?;
        self.key("ctrl-3", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| blank_project(s)
                && s.pid() == pid
                && s.coach.step_number() == 1
                && s.practice_target() == Some(Subject::Control("import".into())))?,
            "returning by keyboard changed the project or exercise"
        );
        Ok(())
    }
    pub(super) async fn coach(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_frames("welcome", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome && s.coach.course == 0)?,
            "a new workspace should start with the task choices"
        );
        self.coach_card_button("coach-blank", cx)?;
        self.click_project_entry(cx).await?;
        self.frame("coach-own-data", cx).await?;
        self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| blank_form(s))?,
            "the welcome screen did not offer an empty project for personal data"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none() && s.coach.welcome)?,
            "cancelling blank project creation should return to the welcome screen"
        );
        let mut report = String::from(CHECKPOINT_COLUMNS);
        for (index, course) in PRACTICES.iter().enumerate() {
            self.manual_choices(cx).await?;
            if index != 0 {
                capture::checked_click(self.h, "coach-courses", index, (24., 16.), cx)?;
                self.coach_frames(&format!("{}-welcome", course.name), cx)
                    .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.coach.welcome && s.coach.course == index)?,
                    "course tab {index} did not open the requested exercise"
                );
            }
            self.practice(course, index == 0, &mut report, cx).await?;
            fs::write(self.output.join("coach-steps.csv"), &report)?;
        }
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.visible()
                && s.pid() == project
                && s.ws.corpus.len() == 18
                && !s.graph.dirty)?,
            "finishing the guide should keep the completed practice project open"
        );
        self.coach_index(cx).await
    }

    async fn practice(
        &self,
        course: &Practice,
        manual: bool,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let original = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        self.practice_start(course.name, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.recent_projects.len() == original + 1
                && blank_project(s))?,
            "the coach should create a separate empty project without preloaded terms or nodes"
        );
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        let mut selected = Value::Null;
        for (i, label) in LESSON.iter().enumerate() {
            let step = i + 1;
            self.coach_step(step, cx).await?;
            if manual && step == 1 {
                self.practice_detour(cx).await?;
            }
            if manual && step == 2 {
                self.open_manual_mapping(cx).await?;
                self.coach_frames("mapping-confirm", cx).await?;
                self.check_mapping_recovery(cx).await?;
            }
            if manual && step == 5 {
                self.check_phrase_recovery(cx).await?;
            }
            if manual && step == 7 {
                self.check_partial_graph_recovery(cx).await?;
            }
            if step == 14 && course.name == "institutions" {
                self.practice_press(cx).await?;
                self.coach_frames("institutions-document-target", cx)
                    .await?;
            }
            if matches!(step, 17 | 18) {
                for _ in 0..24 {
                    if self.update(cx, |s, _, _| {
                        s.editor.as_ref().is_some_and(|e| {
                            e.form.title == "运行对比" || e.form.title.starts_with("导出完成")
                        })
                    })? {
                        break;
                    }
                    self.practice_press(cx).await?;
                }
            } else if manual && step == 12 {
                self.check_upgrade_recovery(cx).await?;
            } else {
                self.practice_step(step, cx).await?;
            }
            self.coach_frames(&format!("{}-{step:02}-{label}", course.name), cx)
                .await?;
            self.visible_target("coach-open", 0, cx)?;
            self.visible_target("coach-panel", 0, cx)?;
            self.update(cx, |s, _, _| {
                playback_checkpoint(s, step, &project, &mut selected, report)
            })??;
            if manual && step == 18 {
                self.check_export_recovery(cx).await?;
            } else if matches!(step, 17 | 18) {
                self.practice_step(step, cx).await?;
            }
        }
        self.coach_step(19, cx).await?;
        if manual {
            self.check_completed_recovery(cx).await?;
        }
        self.coach_frames(&format!("{}-done", course.name), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| !s.practice_visible() && s.editor.is_none())?,
            "exercise still blocked after export"
        );
        self.coach_card_button("coach-home", cx)?;
        self.frame(&format!("coach-{}-finished", course.name), cx)
            .await?;
        self.visible_target("coach-manual", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome
                && !s.practice_visible()
                && s.pid() == project
                && !s.graph.dirty
                && s.ws.corpus.len() == 18
                && s.project().is_some_and(|p| p.run_history.len() == 2))?,
            "finishing {} did not return to the lesson picker with the same project",
            course.name
        );
        Ok(())
    }

    async fn coach_index(&self, cx: &mut AsyncApp) -> Result<()> {
        self.key("f2", cx)?;
        self.coach_frames("index", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_some())?,
            "F2 did not show the task index"
        );
        self.key("f2", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none())?,
            "F2 did not close the index"
        );
        self.search_task("每文档关键词数", "parameter", 3, cx)
            .await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        let course = &PRACTICES[2];
        self.coach_parameter_field(
            course,
            course.trial,
            "compact-coach-index-parameter-editor",
            cx,
        )
        .await?;
        self.search_task("新建项目", "project", 0, cx).await?;
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.frame("coach-index-new-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| blank_form(s))?,
            "task execution did not open the actual project form"
        );
        let lesson = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.enter("name", "个人分析 · 空白项目测试", cx)?;
        self.submit(cx).await?;
        self.coach_frames("own-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() != lesson
                && blank_project(s)
                && !s.coach.visible()
                && s.ws.recent_projects.iter().any(|p| p.id == lesson
                    && p.document_count == 18
                    && p.run_count == 2))?,
            "creating an empty project should preserve the lesson and leave its data behind"
        );
        Ok(())
    }

    async fn search_task(
        &self,
        query: &'static str,
        name: &str,
        scope: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.key("f2", cx)?;
        self.ready(cx).await?;
        if scope != 0 {
            capture::checked_click(self.h, "coach-search-scope", scope, (24., 16.), cx)?;
            self.ready(cx).await?;
        }
        self.update(cx, |s, w, cx| -> Result<()> {
            let find = s.find.as_ref().context("missing coach task index")?;
            find.input
                .update(cx, |input, cx| input.set_value(query, w, cx));
            Ok(())
        })??;
        self.frame(&format!("coach-index-{name}-query"), cx).await?;
        self.key("enter", cx)?;
        self.coach_frames(&format!("index-{name}-task"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none()
                && s.coach.visible()
                && !s.coach.lesson()
                && s.editor.is_none())?,
            "selecting {query} should show guidance before execution"
        );
        Ok(())
    }
}
