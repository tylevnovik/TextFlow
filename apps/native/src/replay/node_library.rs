//! Exercise the native node chooser and verify its live preview.
use super::*;
use crate::coach::Subject;
use std::io::Write as _;

mod engines;

const DESKTOP: (f32, f32) = (1280., 800.);
const SMALL: (f32, f32) = (724., 501.);
const COMMON: [&str; 6] = [
    "corpus_input",
    "clean_text",
    "tokenize",
    "frequency_statistics",
    "keyword_extraction",
    "save_csv",
];
const GROUPS: [(&str, &str); 10] = [
    ("corpus", "corpus_input"),
    ("terms", "clean_text"),
    ("counts", "frequency_statistics"),
    ("topics", "document_clustering"),
    ("network", "cooccurrence_analysis"),
    ("semantic", "semantic_embedding"),
    ("flow", "conditional_router"),
    ("export", "save_csv"),
    ("matrices", "correlate_columns"),
    ("tables", "select_columns"),
];

#[derive(Debug, serde::Serialize)]
struct Library {
    group: String,
    query: String,
    kinds: Vec<String>,
    cursor: usize,
    selected: String,
    detail: Option<String>,
    example: bool,
}

impl Library {
    // Read both independently rendered panes in the same frame. The submitted
    // value and browser cursor alone cannot catch an outdated detail pane.
    fn read(s: &Studio, w: &Window, cx: &App) -> Result<Option<Self>> {
        let Some(e) = &s.editor else { return Ok(None) };
        let Some((group, query, kinds, cursor)) = e.node_library_snapshot() else {
            return Ok(None);
        };
        let selected = e
            .form
            .fields
            .iter()
            .find(|f| f.key == "kind")
            .context("missing node value")?
            .value
            .clone();
        let rects = &cx.global::<capture::Preview>().rects;
        let mut details = rects
            .keys()
            .filter_map(|id| id.strip_prefix("node-detail-"));
        let detail = details.next().map(str::to_owned);
        ensure!(
            details.next().is_none(),
            "more than one node description is visible"
        );
        let example = rects.contains_key("node-example");
        let visible = |id: &str| capture::check_target(id, 0, (12., 10.), w, cx);
        if kinds.is_empty() {
            visible("node-empty")?;
            ensure!(
                !query.is_empty()
                    && selected.is_empty()
                    && detail.is_none()
                    && !rects.contains_key("node-detail")
                    && !rects.contains_key("form-submit")
                    && !example,
                "empty search still shows a selection, description or add button: {selected}, {detail:?}"
            );
        } else {
            ensure!(
                kinds.get(cursor) == Some(&selected)
                    && detail.as_ref() == Some(&selected)
                    && !rects.contains_key("node-empty"),
                "cursor {cursor} in {kinds:?}, preview {detail:?}, submitted kind {selected}"
            );
            let option = visible(&format!("node-option-{selected}"))?;
            let rail = visible("node-options-viewport")?;
            ensure!(
                option.top() >= rail.top() - px(1.) && option.bottom() <= rail.bottom() + px(1.),
                "selected row {selected} escapes the scrolled list: {option:?} / {rail:?}"
            );
            let pane = visible("node-detail")?;
            let specific = visible(&format!("node-detail-{selected}"))?;
            let add = visible("form-submit")?;
            ensure!(
                pane.contains(&specific.center())
                    && option.center().x < pane.left()
                    && option.center().x < add.left(),
                "the row and its description are not in separate panes: {option:?}, {pane:?}"
            );
            if let Some(entry) = crate::graph::catalog::entry(&selected) {
                let sample = visible("node-example")?;
                ensure!(
                    sample.bottom() <= add.top() && pane.top() >= rail.top() - px(1.),
                    "clipped example for {selected}: {sample:?} / {pane:?} / {add:?}"
                );
                ensure!(
                    entry
                        .example()
                        .split_once(" → ")
                        .is_some_and(|(input, output)| {
                            !input.trim().is_empty() && !output.trim().is_empty()
                        })
                        && option.center().x < sample.left(),
                    "missing example in the detail pane for {selected}"
                );
            } else {
                ensure!(
                    !example && s.ws.definition(&selected).is_some(),
                    "a plugin inherited an unrelated built-in example"
                );
            }
        }
        Ok(Some(Self {
            group,
            query,
            kinds,
            cursor,
            selected,
            detail,
            example,
        }))
    }

    fn home(&self) -> bool {
        self.group.is_empty()
            && self.query.is_empty()
            && self.kinds.iter().map(String::as_str).eq(COMMON)
            && self.cursor == 0
            && self.selected == COMMON[0]
    }
}

impl Host {
    pub(super) async fn node_library(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, DESKTOP, cx).await?;
        if self.update(cx, |s, _, _| s.coach.welcome)? {
            self.open_reference(cx).await?;
        }
        let empty = self.library_project("节点库 · 选取与撤销", cx).await?;
        self.library_groups(&empty, cx).await?;
        self.library_walk(&empty, cx).await?;
        self.library_field_focus(&empty, cx).await?;
        self.library_avoidance(&empty, cx).await?;
        self.library_search(&empty, cx).await?;
        self.library_keyboard(&empty, cx).await?;
        capture::resize(self.h, DESKTOP, cx).await?;
        self.library_engines(cx).await
    }

    async fn library_project(&self, name: &str, cx: &mut AsyncApp) -> Result<Workflow> {
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", name, cx)?;
        self.submit(cx).await?;
        self.press_tour_target(Subject::Page(Page::Workflow), cx)
            .await?;
        self.update(cx, |s, _, _| -> Result<_> {
            let saved = s.ws.workflow().context("missing new workflow")?;
            ensure!(
                s.page == Page::Workflow
                    && s.project().is_some_and(|p| p.name == name)
                    && saved.nodes.is_empty()
                    && saved.edges.is_empty()
                    && !s.graph.dirty
                    && s.graph.draft == *saved
                    && s.graph.undo.is_empty(),
                "expected a blank project on the workflow page"
            );
            Ok(saved.clone())
        })?
    }

    // Each successful screenshot has a machine-readable record, even when
    // a later action fails. Hash both workflow copies to expose silent edits.
    async fn library_frame(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        cx.update(|cx| cx.global_mut::<capture::Preview>().rects.clear());
        self.frame(name, cx).await?;
        let entry = self.update(cx, |s, w, cx| -> Result<_> {
            let viewport = w.viewport_size();
            let g = &s.graph;
            Ok(json!({
                "frame": name, "size": [viewport.width.as_f32(), viewport.height.as_f32()],
                "page": s.page.label(), "project": s.pid(),
                "picker": Library::read(s, w, cx)?, "engine": s.prefs.inference_backend.name(),
                "draft": g.draft.snapshot_hash()?,
                "saved": s.ws.workflow().map(Workflow::snapshot_hash).transpose()?,
                "undo": g.undo.len(), "redo": g.redo.len(), "dirty": g.dirty,
                "selected": g.selected,
                "nodes": g.draft.nodes.iter().map(|n| json!({
                    "id": n.node_id, "type": n.node_type, "label": n.label,
                    "backend": n.config.get("backend")
                })).collect::<Vec<_>>(),
            }))
        })??;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.output.join("node-library.jsonl"))?;
        writeln!(file, "{entry}")?;
        Ok(())
    }

    fn library_state(&self, cx: &mut AsyncApp) -> Result<Library> {
        // Redraw with an empty capture registry, excluding previous previews.
        self.visible_target("node-search", 0, cx)?;
        self.update(cx, |s, w, cx| Library::read(s, w, cx))??
            .context("the ordinary node library is not open")
    }

    async fn library_click(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, id, 0, (12., 12.), cx)?;
        self.ready(cx).await
    }

    async fn library_key(&self, key: &'static str, cx: &mut AsyncApp) -> Result<()> {
        self.key(key, cx)?;
        self.ready(cx).await
    }

    async fn library_open(&self, cx: &mut AsyncApp) -> Result<()> {
        self.library_click("add-node", cx).await?;
        ensure!(
            self.library_state(cx)?.home()
                && self.update(cx, |s, w, cx| s
                    .editor
                    .as_ref()
                    .and_then(|e| e.line_input("node-search"))
                    .is_some_and(|i| i.focus_handle(cx).is_focused(w)))?,
            "the library did not open at the common nodes with search focused"
        );
        Ok(())
    }

    async fn library_text(&self, key: &str, value: &str, cx: &mut AsyncApp) -> Result<()> {
        let id = if key == "label" {
            self.library_click("node-rename", cx).await?;
            "form-input-label"
        } else {
            "node-search"
        };
        self.library_click(id, cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.line_input(key))
                .is_some_and(|i| i.focus_handle(cx).is_focused(w)))?,
            "could not focus {key}"
        );
        // The capture host has no OS text service. Feed the focused InputState,
        // leaving filtering, focus changes and selection to GPUI listeners.
        self.enter(key, value, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.line_input(key))
                .is_some_and(|i| i.read(cx).value().as_str() == value))?,
            "lost text in {key}"
        );
        if key == "node-search" {
            let state = self.library_state(cx)?;
            ensure!(
                state.query == value && state.cursor == 0,
                "search did not preview the first new match: {state:?}"
            );
        }
        Ok(())
    }

    async fn library_select(&self, kind: &str, cx: &mut AsyncApp) -> Result<()> {
        self.library_click(&format!("node-option-{kind}"), cx)
            .await?;
        let state = self.library_state(cx)?;
        ensure!(state.selected == kind, "clicked {kind}, got {state:?}");
        Ok(())
    }

    // External plugins have dynamically generated node identifiers. Exercise
    // exactly the same searchable list and pointer path for those identifiers.
    pub(super) async fn library_pick(
        &self,
        kind: &str,
        frame: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.library_text("node-search", kind, cx).await?;
        let state = self.library_state(cx)?;
        ensure!(
            state.kinds.first().is_some_and(|k| k == kind),
            "exact kind {kind} was not the first match: {state:?}"
        );
        self.library_select(kind, cx).await?;
        self.library_frame(frame, cx).await
    }

    fn library_unchanged(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == *saved
                && s.ws.workflow() == Some(saved)
                && !s.graph.dirty
                && s.graph.undo.is_empty())?,
            "browsing, cancelling or undoing left a graph change behind"
        );
        Ok(())
    }

    fn library_segments(&self, cx: &mut AsyncApp) -> Result<()> {
        // The common list and all eight groups should share one horizontal
        // strip, including when the window is at the supported minimum size.
        let first = self.visible_target("node-back", 0, cx)?;
        self.update(cx, |_, w, cx| {
            let mut edge = first.right();
            for (group, _) in GROUPS {
                let item =
                    capture::check_target(&format!("node-group-{group}"), 0, (12., 12.), w, cx)?;
                ensure!(
                    item.left() >= edge - px(1.)
                        && item.top() <= first.center().y
                        && item.bottom() >= first.center().y,
                    "group {group} overlaps or wraps outside the selector row: {item:?}"
                );
                edge = item.right();
            }
            let pane = capture::check_target("node-detail", 0, (12., 10.), w, cx)?;
            let mut bottom = first.bottom();
            for kind in COMMON {
                let item =
                    capture::check_target(&format!("node-option-{kind}"), 0, (12., 12.), w, cx)?;
                ensure!(
                    item.top() >= bottom - px(1.) && item.right() <= pane.left(),
                    "common node {kind} left the single column: {item:?}, pane: {pane:?}"
                );
                bottom = item.bottom();
            }
            Ok(())
        })?
    }

    async fn library_groups(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.library_open(cx).await?;
        self.library_frame("node-library-home", cx).await?;
        self.library_segments(cx)?;
        // Clicking the common list changes the live preview, not the graph.
        self.library_select("tokenize", cx).await?;
        self.library_frame("node-library-common-tokenize", cx)
            .await?;
        self.library_unchanged(saved, cx)?;
        self.submit(cx).await?;
        self.library_added(saved, "tokenize", cx)?;
        self.library_frame("node-library-common-added", cx).await?;
        self.library_key("ctrl-z", cx).await?;
        self.library_unchanged(saved, cx)?;
        self.library_open(cx).await?;
        for (index, (id, sample)) in GROUPS.into_iter().enumerate() {
            let compact = index >= GROUPS.len() / 2;
            if index == GROUPS.len() / 2 {
                capture::resize(self.h, SMALL, cx).await?;
                self.library_frame("compact-node-library-home", cx).await?;
                ensure!(self.library_state(cx)?.home());
                self.library_segments(cx)?;
            }
            self.library_click(&format!("node-group-{id}"), cx).await?;
            let prefix = if compact { "compact-" } else { "" };
            self.library_frame(&format!("{prefix}node-library-{id}"), cx)
                .await?;
            let state = self.library_state(cx)?;
            ensure!(
                state.group == id
                    && state.query.is_empty()
                    && state.cursor == 0
                    && state.selected == sample
                    && state
                        .kinds
                        .iter()
                        .all(|kind| crate::graph::catalog::entry(kind)
                            .is_some_and(|entry| entry.group == id)),
                "wrong group or stale selection for {id}: {state:?}"
            );
            if id == "export" {
                for expected in ["table_input", "map_terms", "word_cloud", "ranking_chart"] {
                    ensure!(
                        state.kinds.iter().any(|k| k == expected),
                        "missing {expected} in library"
                    );
                }
            }
            if id == "corpus" {
                // Switch straight to terms after previewing a non-first item.
                self.library_select("filter_by_metadata", cx).await?;
                self.library_frame("node-library-corpus-filter", cx).await?;
            } else {
                self.library_click("node-back", cx).await?;
                ensure!(self.library_state(cx)?.home(), "back failed to clear {id}");
            }
            self.library_unchanged(saved, cx)?;
        }
        Ok(())
    }

    // Check the real viewport at fractional scaling for every built-in,
    // including the long lists and descriptions below the first screen.
    async fn library_walk(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |_, w, cx| appearance::set_mode(Mode::Dark, w, cx))?;
        self.library_frame("compact-node-library-dark", cx).await?;
        let mut seen = std::collections::BTreeSet::new();
        let mut report = String::from("group,position,node\n");
        for (id, _) in GROUPS {
            self.library_click(&format!("node-group-{id}"), cx).await?;
            let group = self.library_state(cx)?;
            for (i, kind) in group.kinds.iter().enumerate() {
                if i > 0 {
                    self.library_key("down", cx).await?;
                }
                let row = self.library_state(cx)?;
                ensure!(
                    row.selected == *kind && row.example && seen.insert(kind.clone()),
                    "missing or duplicate preview {id}/{kind}"
                );
                report.push_str(&format!("{id},{},{kind}\n", i + 1));
            }
            self.library_unchanged(saved, cx)?;
            self.library_click("node-back", cx).await?;
        }
        ensure!(
            seen.len() == crate::graph::catalog::ENTRIES.len(),
            "not all built-in nodes were accessible in the compact list"
        );
        fs::write(self.output.join("node-library-coverage.csv"), report)?;
        self.update(cx, |_, w, cx| appearance::set_mode(Mode::Light, w, cx))?;
        self.ready(cx).await
    }

    async fn library_field_focus(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.library_text("node-search", "预处理", cx).await?;
        let result = self.library_state(cx)?;
        ensure!(
            result.selected == "clean_text"
                && result
                    .kinds
                    .iter()
                    .all(|id| crate::graph::catalog::entry(id).is_some_and(|e| e.group == "terms")),
            "tab name found unrelated nodes: {result:?}"
        );
        for exit in ["check", "escape"] {
            self.key("f2", cx)?;
            self.find_form_query("自定义名称", "label", cx).await?;
            self.library_click("find-field-label", cx).await?;
            self.visible_target("form-input-label", 0, cx)?;
            ensure!(
                self.update(cx, |s, w, cx| s
                    .editor
                    .as_ref()
                    .and_then(|e| e.coach_destination(w, cx))
                    .is_some_and(|(item, _)| item.key == "label"))?,
                "label not focused"
            );
            if exit == "check" {
                self.library_click("node-rename", cx).await?;
            } else {
                self.library_key("escape", cx).await?;
            }
            ensure!(
                self.library_state(cx)?.query == "预处理"
                    && self.update(cx, |s, _, cx| s
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.coach_index().is_none())
                        && !cx
                            .global::<capture::Preview>()
                            .rects
                            .contains_key("form-input-label"))?,
                "{exit} did not close rename or lost search"
            );
        }
        self.library_text("node-search", "找不到的节点808", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                let options = e.form.field_options();
                options.len() == 1 && options[0].key == "kind"
            }))?,
            "empty results still offer a hidden name input"
        );
        self.key("f2", cx)?;
        self.find_form_query("节点库", "kind", cx).await?;
        self.library_click("find-field-kind", cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.editor.as_ref().is_some_and(|e| e
                .orb_focused_field(w, cx)
                .as_deref()
                == Some("kind")
                && e.line_input("node-search")
                    .is_some_and(|input| input.focus_handle(cx).is_focused(w))))?,
            "F2 did not return to node search"
        );
        self.library_key("escape", cx).await?;
        ensure!(self.library_state(cx)?.home());
        self.library_frame("compact-node-library-help", cx).await?;
        self.assistant_clear(true, &[("node-rename", 0), ("form-submit", 0)], cx)?;
        self.coach_card_button("coach-hide", cx)?;
        self.library_frame("compact-node-library-help-closed", cx)
            .await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, w, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.line_input("node-search"))
                .is_some_and(|field| field.focus_handle(cx).is_focused(w)))?,
            "closing field help took the search caret"
        );
        self.library_unchanged(saved, cx)
    }

    async fn library_avoidance(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.library_key("escape", cx).await?;
        for dimensions in [
            DESKTOP,
            (1024., 720.),
            (960., 640.),
            (900., 620.),
            (800., 600.),
            (768., 540.),
            (720., 500.),
            SMALL,
        ] {
            capture::resize(self.h, dimensions, cx).await?;
            self.library_open(cx).await?;
            self.library_text("node-search", "统一写法", cx).await?;
            ensure!(self.library_state(cx)?.selected == "normalize_text");
            let controls = [
                ("node-search", 0),
                ("node-rename", 0),
                ("node-example", 0),
                ("form-submit", 0),
            ];
            self.assistant_clear(false, &controls, cx)?;
            self.library_click("coach-open", cx).await?;
            self.library_frame(&format!("node-library-help-{}", dimensions.0), cx)
                .await?;
            self.assistant_clear(true, &controls, cx)?;
            // A visible button is not sufficient. Its click must land on
            // the editor and create exactly the selected node.
            self.library_click("form-submit", cx).await?;
            self.library_added(saved, "normalize_text", cx)?;
            self.library_click("coach-hide", cx).await?;
            self.library_key("ctrl-z", cx).await?;
            self.library_unchanged(saved, cx)?;
        }
        self.library_open(cx).await
    }

    async fn library_search(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.library_click("node-group-terms", cx).await?;
        self.library_text("node-search", "语义", cx).await?;
        let multi = self.library_state(cx)?;
        ensure!(
            multi.kinds.len() > 1,
            "the multi-result test needs several matches"
        );
        self.library_key("down", cx).await?;
        ensure!(
            self.library_state(cx)?.selected == multi.kinds[1],
            "arrow navigation did not preview the second search result"
        );
        self.library_frame("compact-node-library-search-preview", cx)
            .await?;
        self.library_text("node-search", "词频统计", cx).await?;
        ensure!(self.library_state(cx)?.selected == "frequency_statistics");
        self.library_select("frequency_statistics", cx).await?;
        self.library_frame("compact-node-library-frequency", cx)
            .await?;
        self.library_text("node-search", "没有这样的节点-60819", cx)
            .await?;
        self.library_frame("compact-node-library-empty", cx).await?;
        self.visible_target("node-empty", 0, cx)?;
        ensure!(
            self.library_state(cx)?.kinds.is_empty(),
            "invalid search matched a node"
        );
        for key in ["enter", "ctrl-enter"] {
            self.library_key(key, cx).await?;
            ensure!(
                self.library_state(cx)?.selected.is_empty(),
                "empty search retained a selection"
            );
            self.library_unchanged(saved, cx)?;
        }
        self.library_click("node-clear", cx).await?;
        let restored = self.library_state(cx)?;
        ensure!(
            restored.group == "terms"
                && restored.query.is_empty()
                && restored.cursor == 0
                && restored.selected == "clean_text",
            "clear did not restore the original group: {restored:?}"
        );
        self.library_frame("compact-node-library-cleared", cx)
            .await?;
        self.library_text("node-search", "命名实体识别", cx).await?;
        ensure!(self.library_state(cx)?.selected == "semantic_ner");
        self.library_select("semantic_ner", cx).await?;
        self.library_text("node-search", "Excel", cx).await?;
        let matches = self.library_state(cx)?;
        ensure!(
            matches.selected == "save_xlsx",
            "Excel alias missing: {matches:?}"
        );
        self.library_unchanged(saved, cx)?;
        self.library_select("save_xlsx", cx).await?;
        const LABEL: &str = "导出试验表";
        self.library_text("label", LABEL, cx).await?;
        self.library_frame("compact-node-library-excel", cx).await?;
        self.library_text("node-search", "词频统计", cx).await?;
        let label =
            |s: &Studio, cx: &App| s.editor.as_ref().and_then(|e| e.exercise_text("label", cx));
        ensure!(
            self.update(cx, |s, _, cx| label(s, cx).as_deref() == Some(""))?,
            "the name from Excel was attached to a different node"
        );
        self.library_text("node-search", "Excel", cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| label(s, cx).as_deref() == Some(LABEL))?,
            "lost draft name when returning to Excel"
        );
        ensure!(self.library_state(cx)?.selected == "save_xlsx");
        self.library_unchanged(saved, cx)?;
        self.submit(cx).await?;
        self.library_added(saved, "save_xlsx", cx)?;
        let added = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(added.nodes[0].label == LABEL, "custom label was lost");
        self.library_frame("compact-node-library-added", cx).await?;
        self.library_key("ctrl-z", cx).await?;
        self.library_unchanged(saved, cx)?;
        self.library_key("ctrl-y", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == added && s.graph.dirty)?,
            "redo changed the selected node"
        );
        self.library_key("ctrl-z", cx).await?;
        self.library_unchanged(saved, cx)
    }

    fn library_added(&self, saved: &Workflow, kind: &str, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| {
                let graph = &s.graph;
                s.editor.is_none()
                    && graph.dirty
                    && s.ws.workflow() == Some(saved)
                    && graph.draft.nodes.len() == saved.nodes.len() + 1
                    && graph.draft.nodes.starts_with(&saved.nodes)
                    && graph.draft.edges == saved.edges
                    && graph.undo.last() == Some(saved)
                    && graph.redo.is_empty()
                    && graph
                        .draft
                        .nodes
                        .last()
                        .is_some_and(|n| n.node_id == graph.selected && n.node_type == kind)
            })?,
            "add did not select and insert exactly one {kind}"
        );
        Ok(())
    }

    async fn library_keyboard(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.library_open(cx).await?;
        // Horizontal arrows follow the segmented control. Vertical arrows
        // change the preview in the single column below it.
        for (key, group, kind) in [
            ("down", "", "clean_text"),
            ("right", "corpus", "corpus_input"),
            ("right", "terms", "clean_text"),
            ("left", "corpus", "corpus_input"),
            ("down", "corpus", "filter_by_metadata"),
            ("right", "terms", "clean_text"),
        ] {
            self.library_key(key, cx).await?;
            let state = self.library_state(cx)?;
            ensure!(
                state.group == group && state.selected == kind,
                "expected {group}/{kind} after {key}: {state:?}"
            );
            self.library_unchanged(saved, cx)?;
        }
        let terms = self.library_state(cx)?;
        ensure!(
            terms.group == "terms" && terms.kinds.len() >= 9,
            "wrong group: {terms:?}"
        );
        for (key, i) in [
            ("pagedown", 4),
            ("pagedown", 8),
            ("pageup", 4),
            ("pageup", 0),
            ("down", 1),
            ("up", 0),
            ("down", 1),
        ] {
            self.library_key(key, cx).await?;
            ensure!(
                self.library_state(cx)?.cursor == i,
                "node cursor missed {i}"
            );
            if key == "pagedown" && i == 8 {
                self.library_frame("compact-node-library-scroll", cx)
                    .await?;
            }
        }
        let kind = &terms.kinds[1];
        ensure!(
            self.library_state(cx)?.selected == *kind,
            "the keyboard preview does not match the second row"
        );
        self.library_frame("compact-node-library-keyboard", cx)
            .await?;
        self.library_unchanged(saved, cx)?;
        self.library_key("enter", cx).await?;
        self.library_added(saved, kind, cx)?;
        self.library_frame("compact-node-library-enter", cx).await?;
        self.library_key("ctrl-z", cx).await?;
        self.library_unchanged(saved, cx)?;

        // A different search must replace the preview immediately, without
        // an extra selection click before Ctrl+Enter.
        self.library_open(cx).await?;
        self.library_text("node-search", "Excel", cx).await?;
        self.library_text("node-search", "词频统计", cx).await?;
        ensure!(self.library_state(cx)?.selected == "frequency_statistics");
        self.library_unchanged(saved, cx)?;
        self.library_key("ctrl-enter", cx).await?;
        self.library_added(saved, "frequency_statistics", cx)?;
        self.library_frame("compact-node-library-ctrl-enter", cx)
            .await?;
        self.library_key("ctrl-z", cx).await?;
        self.library_unchanged(saved, cx)?;

        let redo = self.update(cx, |s, _, _| s.graph.redo.clone())?;
        self.library_open(cx).await?;
        self.library_key("right", cx).await?;
        self.library_text("node-search", "词频统计", cx).await?;
        ensure!(self.library_state(cx)?.selected == "frequency_statistics");
        self.library_key("escape", cx).await?;
        let cleared = self.library_state(cx)?;
        ensure!(
            cleared.group == "corpus"
                && cleared.query.is_empty()
                && cleared.selected == "corpus_input",
            "first Escape did not clear search: {cleared:?}"
        );
        self.library_key("escape", cx).await?;
        ensure!(
            self.library_state(cx)?.home(),
            "second Escape did not return to the common items"
        );
        self.library_key("escape", cx).await?;
        self.library_frame("compact-node-library-cancelled", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && !redo.is_empty()
                && s.graph.redo == redo)?,
            "cancelling lost the existing redo stack"
        );
        self.library_unchanged(saved, cx)
    }
}
