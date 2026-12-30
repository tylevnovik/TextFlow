//! The first visit interleaves page explanations and real workbench actions.
//! Keep a stable key for each explanation even if its sequence number changes.
use super::*;

mod alternatives;

fn explanations(case: &str) -> &'static [&'static str] {
    match case {
        "01-name" => &["project-name", "project-starter"],
        "02-source" => &["empty-corpus"],
        "03-preview" => &[
            "preview-columns",
            "record",
            "text-file",
            "nested-list",
            "metadata",
            "body-source",
        ],
        "03b-mapping" => &["mapping-body"],
        "03d-checked" => &["preview-text", "retained"],
        "04-documents" => &["article-list"],
        "05-options" => &["tokenization", "statistics-scope"],
        "05d-trace" => &["segmented", "filtered"],
        "06-search" => &["term-chart", "frequency-table"],
        "07-counts" => &["occurrences", "documents"],
        "08-article-24" => &["evidence-list", "evidence-hits"],
        "09-next" => &["next-article"],
        "10-article-25" => &["second-original"],
        "11-question" => &["comparison-question"],
        "12-compare" => &["comparison-answer"],
        "14-export" => &["export-scope", "export-format"],
        "15-saved" => &["export-count", "export-folder"],
        "16-next-project" => &["own-data", "own-check", "new-source"],
        _ => &[],
    }
}

fn target(id: &str, compact: bool) -> Subject {
    match id {
        "project-name" => Subject::Field("name".into()),
        "project-starter" => Subject::Field("starter".into()),
        "empty-corpus" => Subject::Region("corpus-empty"),
        "preview-columns" | "record" | "text-file" | "nested-list" | "metadata" | "retained" => {
            Subject::Region("import-columns")
        }
        "preview-text" | "body-source" => Subject::Region("import-body"),
        "export-scope" => Subject::Field("scope".into()),
        "export-format" => Subject::Field("csv".into()),
        "export-count" => Subject::Field("@0".into()),
        "export-folder" => Subject::Action,
        "own-data" => Subject::Control("grid-search".into()),
        "own-check" => Subject::Control("read-evidence".into()),
        "new-source" => Subject::Control("end-quick".into()),
        "mapping-body" => Subject::Field("body".into()),
        "article-list" => Subject::Region("corpus-table"),
        "segmented" | "filtered" => Subject::Field("@0".into()),
        "tokenization" => Subject::Field("dictionary".into()),
        "statistics-scope" => Subject::Field("preview_three".into()),
        "term-chart" if compact => Subject::Control("chart-switch".into()),
        "term-chart" => Subject::Region("term-chart"),
        "frequency-table" => Subject::Region("first-terms"),
        "occurrences" => Subject::Column("tf".into(), None),
        "documents" => Subject::Column("df".into(), None),
        "evidence-hits" => Subject::Region("reading-hits"),
        "second-original" | "comparison-answer" => Subject::Region("reading-original"),
        "next-article" if compact => Subject::Control("evidence-doc-down".into()),
        "evidence-list" | "next-article" | "comparison-question" => Subject::Region("reading-docs"),
        _ => unreachable!("unmapped case explanation: {id}"),
    }
}

// Check what the user learns as well as which control was highlighted.
// Values below are independent expectations for the bundled source.
fn check_copy(id: &str, copy: &str) -> Result<()> {
    let clues: &[&str] = match id {
        "project-name" => &["项目", "名称", "问题"],
        "project-starter" => &["工作流", "词表"],
        "empty-corpus" => &["语料库", "原文"],
        "preview-columns" => &["title", "text"],
        "record" => &["一行", "一篇", "记录"],
        "text-file" => &["TXT", "非空行", "1 篇", "63 篇"],
        "nested-list" => &["JSON", "外层", "清单", "63 条"],
        "export-scope" => &["搜索", "1 行", "629 行"],
        "export-format" => &["CSV", "Excel", "分享"],
        "export-count" => &["629 行", "退货"],
        "export-folder" => &["打开文件夹", "保留", "项目"],
        "own-data" => &["一篇", "正文", "分词"],
        "own-check" => &["原文", "几次", "统计范围"],
        "new-source" => &["transport.csv", "摘要", "乘客", "导出"],
        "metadata" => &["A01", "元数据", "作者"],
        "body-source" => &["正文", "条号", "标题", "abstract", "text"],
        "mapping-body" => &["映射", "列名", "顺序"],
        "preview-text" => &["第一条", "为保护", "text"],
        "retained" => &["3", "63", "去重"],
        "article-list" => &["63", "文档", TERM],
        "tokenization" => &["分词", "词表"],
        "segmented" => &["第一条", "分词", " / "],
        "filtered" => &["最小词长", "保留"],
        "statistics-scope" => &["试切", "3", "63"],
        "term-chart" => &["高频词", "次数"],
        "frequency-table" => &["词频表", TERM],
        "occurrences" => &["词频", TERM, "13 次"],
        "documents" => &["文档频次", "13 次", "6 条"],
        "evidence-list" => &["6 条", "第二十四条", "第二十五条", "4 次"],
        "evidence-hits" => &["第二十四条", "1/4", "全文"],
        "next-article" => &["左右", "上下"],
        "second-original" => &["第二十五条"],
        "comparison-question" => &["第二十四条", "第二十五条", "七日"],
        "comparison-answer" => &["第二十四条", "质量", "第二十五条", "例外"],
        _ => anyhow::bail!("unknown case explanation: {id}"),
    };
    ensure!(
        !copy.contains(['？', '?'])
            && clues.iter().all(|clue| copy.contains(clue))
            && (id != "project-starter" || copy.contains("留空") || copy.contains("不用勾"))
            && (id == "comparison-answer" || reading::unspoiled(copy)),
        "{id} misses a reading cue or gives the answer away: {copy}"
    );
    Ok(())
}

// Page explanations must never import, submit, edit a field, open another
// article or even move the selection while the reader is following along.
fn position(s: &Studio) -> Value {
    json!({
        "page":format!("{:?}",s.page),
        "project":s.pid(),
        "import":s.import.active,
        "preview":s.import.preview,
        "query":s.query,
        "selected":s.grid.items.selected,
        "statistics":s.analysis.quick,
        "reader":s.analysis.evidence.as_ref().map(|e| (e.doc,e.occurrence)),
        "editor":s.editor.as_ref().map(|e| (&e.form.title,
            e.form.fields.iter().map(|f| (&f.key,&f.value)).collect::<Vec<_>>())),
        "guided":s.prefs.short_lessons.contains(s.pid()),
    })
}

pub(super) struct Visit<'a> {
    host: &'a Host,
    log: Vec<Value>,
}

impl<'a> Visit<'a> {
    pub(super) fn new(host: &'a Host) -> Self {
        Self {
            host,
            log: Vec::new(),
        }
    }

    pub(super) async fn frame(
        &mut self,
        case: &str,
        action: Option<&'static str>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let host = self.host;
        host.ready(cx).await?;
        let pages = explanations(case);
        if !pages.is_empty() {
            let (workspace, graph, before) = host.update(cx, |s, _, _| {
                (s.ws.clone(), s.graph.draft.clone(), position(s))
            })?;
            for (i, &id) in pages.iter().enumerate() {
                let order = self.log.len() + 1;
                let name = format!("reading-{order:02}-{id}");
                let step = (i + 1, pages.len());
                if let Some(movie) = &host.movie {
                    ensure!(host.update(cx, |s, _, _| s.short_reading_step() == Some(step))?);
                    movie.read_case(host, id, cx).await?;
                    ensure!(host.update(cx, |s, _, _| position(s) == before)?);
                    continue;
                }
                capture::resize(host.h, DESKTOP, cx).await?;
                let desktop = host.explanation_frame(&name, id, step, DESKTOP, cx).await?;
                host.compare_readers(&name, id, cx).await?;
                capture::resize(host.h, SMALL, cx).await?;
                let compact = host
                    .explanation_frame(&format!("compact-{name}"), id, step, SMALL, cx)
                    .await?;
                host.compare_readers(&format!("compact-{name}"), id, cx)
                    .await?;
                if id == "documents" {
                    host.document_appearances(&compact, &before, cx).await?;
                }
                ensure!(
                    !self
                        .log
                        .iter()
                        .any(|past| past["id"] == id || past["desktop"]["text"] == desktop["text"]),
                    "the page explanation repeated instead of advancing at {name}"
                );
                self.log.push(json!({
                    "order":order, "id":id, "case":format!("case-{case}"),
                    "step":step.0, "total":step.1, "desktop":desktop, "compact":compact
                }));
                fs::write(
                    host.output.join("reading.json"),
                    serde_json::to_vec_pretty(&self.log)?,
                )?;
                host.coach_card_button("short-next", cx)?;
                host.ready(cx).await?;
                ensure!(
                    host.update(cx, |s, _, _| std::sync::Arc::ptr_eq(&s.ws, &workspace)
                        && s.graph.draft == graph
                        && position(s) == before)?,
                    "reading {name} changed the project, pending form, or results"
                );
            }
        }
        host.explanation_done(case, cx)?;
        host.visit_frame(case, action, cx).await
    }
}

fn rect(bounds: Bounds<Pixels>) -> Value {
    json!({
        "x":bounds.left().as_f32(), "y":bounds.top().as_f32(),
        "width":bounds.size.width.as_f32(), "height":bounds.size.height.as_f32()
    })
}

fn contains(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    let b = outer.dilate(px(1.));
    b.left() <= inner.left()
        && b.right() >= inner.right()
        && b.top() <= inner.top()
        && b.bottom() >= inner.bottom()
}

impl Host {
    /// The independent introduction replay can pause, re-read, or take a
    /// shortcut. The uninterrupted first visit above always reads every card.
    pub(super) async fn read_case_pages(&self, case: &str, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        let (ws, before, compact) =
            self.update(cx, |s, _, _| (s.ws.clone(), position(s), s.compact))?;
        let pages = explanations(case);
        ensure!(!pages.is_empty(), "no page explanation expected for {case}");
        let mut seen = Vec::new();
        for (i, &id) in pages.iter().enumerate() {
            let step = (i + 1, pages.len());
            let prefix = if compact { "compact-" } else { "" };
            self.frame(&format!("{prefix}short-reading-{id}"), cx)
                .await?;
            let copy = self.update(cx, |s, _, _| -> Result<String> {
                ensure!(
                    s.short_reading_step() == Some(step)
                        && s.short_current_target() == Some(target(id, compact)),
                    "unexpected explanation at {case} {step:?}: {}",
                    s.short_instruction()
                );
                Ok(s.short_instruction())
            })??;
            check_copy(id, &copy)?;
            seen.push(copy);
            match id {
                "project-starter" => self.try_project_preset(&before, cx).await?,
                "tokenization" => self.try_dictionary(&before, cx).await?,
                _ => {}
            }
            if case == "03-preview" {
                self.assistant_clear(true, &[("case-preview-row", 0)], cx)?;
            }
            if id == "retained" {
                // Close and re-open on page two. Go back to page one and
                // forward again, then skip from page one without importing.
                self.coach_card_button("coach-hide", cx)?;
                self.frame("compact-short-preview-hidden", cx).await?;
                self.coach_collapsed(cx)?;
                self.assistant_clear(false, &[("confirm-import", 0)], cx)?;
                capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
                for (button, n, label) in [
                    ("short-back", 2, "resumed"),
                    ("short-next", 1, "back"),
                    ("short-back", 2, "forward"),
                    ("short-skip", 1, "before-skip"),
                ] {
                    self.frame(&format!("compact-short-preview-{label}"), cx)
                        .await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.short_reading_step() == Some((n, 2))
                            && s.short_instruction() == seen[n - 1]
                            && position(s) == before
                            && std::sync::Arc::ptr_eq(&ws, &s.ws))?,
                        "reading the preview {label} changed the pending import"
                    );
                    self.coach_card_button(button, cx)?;
                }
            } else if id == "term-chart" && compact {
                self.try_compact_chart(&before, cx).await?;
            } else {
                self.coach_card_button("short-next", cx)?;
            }
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| position(s) == before
                    && std::sync::Arc::ptr_eq(&ws, &s.ws))?,
                "reading {id} changed the workbench"
            );
        }
        self.explanation_done(case, cx)
    }

    pub(super) fn explanation_done(&self, case: &str, cx: &mut AsyncApp) -> Result<()> {
        self.intro_absent(&["short-next", "short-skip", "tour-next"], cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.short_reading_step().is_none()
                && !s.orb_touring())?,
            "unexpected extra explanation before {case}"
        );
        Ok(())
    }

    // Keep the same compact window, word and explanation for the material
    // comparison. These are views of one reading, not additional steps.
    async fn document_appearances(
        &self,
        baseline: &Value,
        before: &Value,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let (initial, viewport) =
            self.update(cx, |_, w, cx| (appearance::current(cx), w.viewport_size()))?;
        ensure!(initial.mode == Mode::Light && initial.surface == Surface::Glass);
        let mut expected = baseline.clone();
        for (suffix, mode, surface) in [
            ("dark", Mode::Dark, Surface::Glass),
            ("solid", Mode::Light, Surface::Solid),
            ("restored", initial.mode, initial.surface),
        ] {
            self.update(cx, |_, w, cx| {
                if appearance::current(cx).mode != mode {
                    appearance::set_mode(mode, w, cx);
                }
                if appearance::current(cx).surface != surface {
                    appearance::set_material(surface, w, cx);
                }
            })?;
            let name = format!("compact-reading-documents-{suffix}");
            let frame = self
                .explanation_frame(&name, "documents", (2, 2), SMALL, cx)
                .await?;
            expected["file"] = json!(format!("{name}.png"));
            ensure!(
                frame == expected,
                "{name}: document-frequency copy, focus or coach geometry changed: {frame} vs {expected}"
            );
            ensure!(
                self.update(cx, |s, w, cx| {
                    let current = appearance::current(cx);
                    current.mode == mode
                        && current.surface == surface
                        && current.glass == (surface == Surface::Glass && initial.glass)
                        && current.motion == initial.motion
                        && w.viewport_size() == viewport
                        && position(s) == *before
                        && s.query == TERM
                        && s.selected().is_some_and(|row| {
                            row["term"] == TERM && row["tf"] == HITS && row["df"] == MATCHES.len()
                        })
                })?,
                "{name}: appearance, viewport or selected frequency result changed unexpectedly"
            );
        }
        Ok(())
    }

    async fn compare_readers(&self, name: &str, id: &str, cx: &mut AsyncApp) -> Result<()> {
        let expected = match id {
            "text-file" => ["为保护", "消费者", "跨了几行"],
            "nested-list" => ["记录路径", "法律.条文", "下一层"],
            _ => return Ok(()),
        };
        let (state, copy) = self.update(cx, |s, _, _| (position(s), s.short_story()))?;
        for index in [1, 0] {
            capture::checked_click(self.h, "short-contrast", index, (24., 16.), cx)?;
            self.ready(cx).await?;
            let (now, reading) = self.update(cx, |s, _, _| (position(s), s.short_story()))?;
            ensure!(
                state == now && copy.0 == reading.0,
                "{name}: the comparison changed the CSV preview"
            );
            if index == 0 {
                ensure!(copy == reading);
                continue;
            }
            ensure!(
                expected.iter().all(|s| reading.1.contains(s)),
                "{name}: {reading:?}"
            );
            self.frame(&format!("{name}-alternate"), cx).await?;
            let panel = self.visible_target("coach-panel", 0, cx)?;
            let title = self.visible_target("short-title", 0, cx)?;
            let body = self.visible_target("short-copy", 0, cx)?;
            let row = self.visible_target("case-preview-row", 0, cx)?;
            ensure!(
                !panel.intersects(&row) && contains(panel, body),
                "{name}: alternative covers the CSV {row:?} or leaves {panel:?}"
            );
            for n in [0, 1] {
                let choice = self.visible_target("short-contrast", n, cx)?;
                ensure!(
                    contains(panel, choice)
                        && !title.intersects(&choice)
                        && !body.intersects(&choice),
                    "obscured {name} toggle {n}"
                );
            }
        }
        Ok(())
    }

    async fn explanation_frame(
        &self,
        name: &str,
        id: &str,
        step: (usize, usize),
        size: (f32, f32),
        cx: &mut AsyncApp,
    ) -> Result<Value> {
        self.frame(name, cx).await?;
        self.reading_scales(name, cx)?;
        self.intro_absent(
            &["short-do", "short-finish", "short-compare", "tour-next"],
            cx,
        )?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<Value> {
                let s = self.view.read(cx);
                let expected = target(id, size == SMALL);
                let live = s.short_current_target();
                if id == "term-chart" {
                    ensure!(
                        s.chart_alone() == (size == SMALL)
                            && s.showing_chart() == (size == DESKTOP)
                            && s.analysis.plot_size() > 1,
                        "{name}: chart instruction disagrees with the available frequency chart"
                    );
                }
                ensure!(
                    !s.orb_touring()
                        && s.short_reading_step() == Some(step)
                        && live.as_ref() == Some(&expected),
                    "{name}: expected {step:?} at {expected:?}, got {:?} at {live:?}",
                    s.short_reading_step()
                );
                let (title, text) = s.short_story();
                ensure!(!title.is_empty() && !text.is_empty(), "empty explanation in {name}");
                check_copy(id, &s.short_instruction())?;
                let bounds = |key| capture::check_target(key, 0, (8., 8.), w, cx);
                let card = bounds("coach-panel")?;
                let ball = bounds("coach-open")?;
                let heading = bounds("short-title")?;
                let body = bounds("short-copy")?;
                let source = bounds("case-source")?;
                let focus = bounds("case-focus")?;
                if matches!(id, "preview-columns" | "record" | "text-file" | "nested-list" | "metadata" | "body-source"|"preview-text"|"retained") {
                    let row = bounds("case-preview-row")?;
                    ensure!(
                        contains(row, source)
                            && !row.intersects(&card) && !row.intersects(&ball),
                        "{name}: keep the input and mapped first row visible together: {row:?} vs {card:?}/{ball:?}"
                    );
                }
                ensure!(
                    focus == bounds("orb-highlight")?
                        && contains(source, focus)
                        && !focus.intersects(&card) && !focus.intersects(&ball),
                    "{name}: highlight {focus:?} left its source {source:?} or lies under the assistant {card:?}/{ball:?}"
                );
                ensure!(
                    contains(card, heading) && contains(card, body)
                        && heading.bottom() <= body.top()
                        && (body.bottom() <= bounds("short-next")?.top()
                            || bounds("short-next")?.bottom() <= heading.top())
                        && !ball.intersects(&heading) && !ball.intersects(&body),
                    "{name}: clipped explanation in {card:?}, title {heading:?}, text {body:?}"
                );
                let mut controls = Vec::new();
                for key in ["short-next", "coach-hide","short-skip","short-back","short-leave"] {
                    if !cx.global::<capture::Preview>().rects.contains_key(key)
                        && !matches!(key, "short-next"|"coach-hide") { continue; }
                    let button = bounds(key)?;
                    ensure!(!controls.iter().any(|r| button.intersects(r))
                        && !button.intersects(&heading) && !button.intersects(&body), "{key} overlaps in {name}");
                    controls.push(button);
                    ensure!(contains(card, button) && !ball.intersects(&button), "{key} obscured in {name}");
                }
                if step.0 > 1 {
                    ensure!(contains(card, bounds("short-back")?), "cannot go back in {name}");
                }
                if step.0 < step.1 {
                    ensure!(contains(card, bounds("short-skip")?), "cannot skip ahead in {name}");
                } else {
                    ensure!(
                        !cx.global::<capture::Preview>().rects.contains_key("short-skip"),
                        "duplicate continue and skip in {name}"
                    );
                }
                Ok(json!({
                    "file":format!("{name}.png"), "title":title, "text":text,
                    "target":format!("{expected:?}"), "source":rect(source), "focus":rect(focus),
                    "card":rect(card), "orb":rect(ball),
                }))
            })
        })?
    }
}
