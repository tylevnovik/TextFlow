//! Controls provide semantic targets. All light and motion are painted by
//! the single floating layer, without altering a control's style or layout.
use super::*;

impl Goal {
    pub(super) fn target(&self, s: &Studio) -> Option<&'static str> {
        use super::tasks::Task::*;
        Some(match self {
            Self::Path(_) => return None,
            Self::Add(_) => "add-node",
            Self::Parameter(kind, ..) => {
                let g = &s.graph;
                if g.tree_hidden {
                    "workflow-objects"
                } else if g
                    .draft
                    .node(&g.selected)
                    .is_some_and(|n| n.node_type == *kind)
                {
                    "edit-node"
                } else if g.draft.nodes.iter().any(|n| n.node_type == *kind) {
                    "matching-nodes"
                } else {
                    "add-node"
                }
            }
            Self::Action(a) if a.dictionary().is_some() => return a.dictionary(),
            Self::Action(a) => match a {
                Practice => return None,
                PaperLesson => s.project_guide_target("tutorial-open-1"),
                PatentLesson => s.project_guide_target("tutorial-open-2"),
                MixedLesson => s.project_guide_target("tutorial-open-3"),
                SaveTemplate => s.project_guide_target("project-template"),
                Duplicate => s.project_guide_target("copy-project"),
                Backup => s.project_guide_target("backup"),
                ProjectFolder => s.project_guide_target("open-path"),
                DeleteProject => s.project_guide_target("remove"),
                OpenProject => s.project_guide_target("open-project"),
                ProjectWarnings if a.blocked(s).is_none() => "index-details",
                EntryInfo if a.blocked(s).is_none() => "entry-details",
                SheetInfo if a.blocked(s).is_none() => "dict-desc",
                ChooseResult => "result-picker",
                AllDocuments | ChooseView => "corpus-view",
                CopyText => "copy-document",
                PreviewDocument => "toggle-inspector",
                Sidebar => "toggle-rail",
                Finder => "find-all",
                Guide => "guide-open",
                ExperimentHistory => "experiment-runs",
                SourceRun if s.height > 620. => "source-run",
                FlipCenter if s.showing_chart() => "flip-pair",
                PickBar if s.showing_chart() => "select-chart",
                NewProject => "create",
                FromTemplate => "choose-template",
                Restore => "import-package",
                Migrate => "migrate-project",
                ProjectInfo => "project-brief",
                EditProject => "edit-project",
                LessonResult => return None,
                ImportCorpus => "import",
                SourceProfile => "source-profile",
                PreviewFile => "source-file",
                Mapping => "mapping",
                ReaderOptions => "source-options",
                LoadMapping => "read-template",
                SaveMapping => "save-template",
                SaveSpec => "save-spec",
                Skipped => "skipped",
                NewDocument => "new-document",
                EditDocument => "edit-document",
                DocumentInfo => "view-document",
                Sources => "show-resources",
                SaveView => "save-view",
                EditView => "edit-view",
                WorkflowScope => "corpus-to-flow",
                Quick => "quick",
                NewSheet => "new-sheet",
                NewEntry => "add-entry",
                BatchEntries => "batch-entry",
                EditEntry => "edit-entry",
                ImportSheet => "import-sheet",
                ExportSheet => "export-sheet",
                AddNode => "add-node",
                EditNode => "edit-node",
                Branch => "branch-node",
                Link => "connect",
                Unlink => "unlink",
                Trace => "trace-path",
                Arrange => "auto-arrange",
                Fit => "fit",
                Semantic => "semantic-quick",
                FlowSettings => "flow-settings",
                Check => "check-workflow",
                Save => "save-graph",
                Run => "run",
                NodeOutput => "node-output",
                Chart => "chart-switch",
                Columns => "columns",
                ResultRow => "row-details",
                LoadTable => "load-all",
                AllTerms => "toggle-top",
                Evidence if s.analysis.comparison.is_some() => {
                    let i = s.grid.items.selected?;
                    if !s.cell(i, "left_count").is_null() {
                        "left-context"
                    } else {
                        "right-context"
                    }
                }
                Evidence => "read-evidence",
                FilterChanges => "count-scope",
                LeftEvidence => "left-context",
                RightEvidence => "right-context",
                CloseEvidence => "back-results",
                EvidenceText => "evidence-full",
                ExportEvidence => "export-evidence",
                CompareCounts => "compare-counts",
                ExportCounts => "export-counts",
                SubmitReview => "review-result",
                QuickDetails => "quick-details",
                QuickAdjust => "quick-adjust",
                QuickTrace => "quick-trace",
                QuickSingles => "quick-keep-one",
                QuickAll => "quick-all",
                QuickDraft => "quick-draft",
                ExportQuick => "export-quick",
                EndQuick => "end-quick",
                Export => "export",
                RecentExport => "recent-export",
                RunInfo => "run-details",
                FullArtifact => "full-artifact",
                CompareRuns => "compare",
                ExportHistory => "history-export",
                NewReview => "new-review",
                FilterReviews => "open-only",
                ReviewInfo => "show-review",
                AcceptReview => "accept-review",
                RejectReview => "reject-review",
                NewExperiment => "new-experiment",
                EditExperiment => "edit-experiment",
                RunExperiment => "run-experiment",
                RefreshModels => "reload-models",
                ResetModelFolder => "default-model-path",
                Monitor => "settings-monitor",
                InstallPlugin => "install-wasm",
                ExamplePlugin => "inspect-example",
                WorkspaceFolder => "folder",
                RefreshWorkspace => "reload",
                Theme => "themes",
                Material => "materials",
                Motion => "motion",
                Threads => "thread-limit",
                InferenceBackend => "inference-backend",
                Shortcuts => "shortcuts",
                RunMode => "run-mode",
                PluginInfo => "plugin-info",
                NodeList => "workflow-objects",
                SearchCorpus | SearchDictionary | SearchResults | SearchHistory | SearchReviews
                | SearchExperiments => "grid-search",
                SortCorpus | SortDictionary | SortResults | SortHistory | SortReviews
                | SortExperiments => "grid-header",
                PasteFiles | DropFiles => "corpus-drop",
                ReserveMemory | ResetReserve => "settings-monitor",
                PluginToggle => "plugin-info",
                CompareSources => results::CompareSide::Left.control(),
                ReadTutorial => return None,
                TuneTutorial => return None,
                CompareTutorial => return None,
                ConfirmImport | Reinspect | RepairImport if a.blocked(s).is_none() => {
                    "confirm-import"
                }
                CancelImport => "back-corpus",
                ChooseSheet => "dict-sheet",
                ToggleSheet => "dict-enable",
                PopulatedSheet => "dict-populated",
                AuditRoute => "audit-route",
                ResetZoom => "100",
                ChooseRun => "history-run",
                RunNodes => "history-tab-1",
                Logs => "history-tab-2",
                Artifacts => "history-tab-3",
                Plan => "history-tab-5",
                RunNodeInfo if s.history.tab != 1 => "history-tab-1",
                LogRow if s.history.tab != 2 => "history-tab-2",
                PreviewArtifact if s.history.tab != 3 => "history-tab-3",
                ArtifactRow if !matches!(s.history.tab, 3 | 4) => "history-tab-3",
                RunNodeInfo | LogRow | PreviewArtifact | ArtifactRow => "activate-history",
                ModelInfo => "model-info",
                VerifyModel => "model-verify",
                ChooseModelInfo => "choose-model-info",
                VerifyOtherModel => "verify-other-model",
                OfflineModel => "offline-model",
                RemoveUserModel => "remove-user-model",
                ModelFolder => "choose-model-path",
                Accelerator => "install-accelerator",
                OfflineAccelerator => "offline-accelerator",
                FilterModels => "model-tabs",
                RepairModel => "repair-model",
                DeleteDocument => "remove-document",
                DeleteView => "delete-view",
                DeleteEntry => "delete-entry",
                Discard => "discard",
                MiniMap => "show-map",
                CopyEvidence => "copy-evidence",
                PreviousHit => "occurrence-before",
                NextHit => "occurrence-after",
                PreviousEvidenceDoc => "evidence-doc-up",
                NextEvidenceDoc => "evidence-doc-down",
                SwapCounts => "swap-counts",
                ExitCounts => "back-counts",
                Undo => "undo",
                Redo => "redo",
                DeleteNode => "drop-node",
                ZoomIn => "larger",
                ZoomOut => "smaller",
                // Some commands require a selection or an object-specific row.
                // No fixed control should claim to represent such a selection.
                _ => return None,
            },
        })
    }
}

impl Studio {
    // Full table prefetch finishes after the guide can select a preview row.
    // Grid rebuilding resets the scroll position. Restore it only if the
    // learner is still on that lesson, on that table and on that same row.
    pub(crate) fn reveal_lesson_selection(&self) {
        if self.page != Page::Results || self.analysis.full.is_none() {
            return;
        }
        let Some(course) = self.coach.active_course() else {
            return;
        };
        let evidence = match self.coach.active_stage() {
            Some(Stage::Inspect) => false,
            Some(Stage::Evidence) => true,
            _ => return,
        };
        if let Some(row) = readout::exercise_row(self, course, evidence)
            && self.grid.items.selected == Some(row)
            && let Some(pos) = self.grid.items.position(row)
        {
            self.grid
                .scroll
                .scroll_to_item_strict(pos, ScrollStrategy::Center);
        }
    }

    pub(crate) fn coach_result_row(&self) -> Option<usize> {
        if let Some(row) = self.reference_result_row() {
            return Some(row);
        }
        if self.page != Page::Results
            || !self.coach.visible()
            || self.busy.is_some()
            || self.find.is_some()
            || self.editor.is_some()
            || self.grid.job.is_some()
        {
            return None;
        }
        if let Some(Goal::Action(tasks::Task::CopyRow | tasks::Task::CopyJson)) = self.coach.goal {
            return self.grid.items.selected;
        }
        let course = self.coach.active_course()?;
        match self.coach.active_stage()? {
            Stage::Inspect => readout::exercise_row(self, course, false),
            // A filter can select its first row on its own. Keep the row
            // addressable until the actual pointer action has been observed.
            Stage::Evidence => readout::exercise_row(self, course, true),
            _ => None,
        }
    }
    pub(crate) fn coach_node_kind(&self) -> Option<&str> {
        if let Some(Stage::Personal(step)) = self.coach.active_stage()
            && self.coach_target() == Some("matching-nodes")
        {
            return step.node_kind(self);
        }
        if let Some(Goal::Parameter(kind, ..)) = &self.coach.goal
            && self.coach_target() == Some("matching-nodes")
        {
            return Some(kind);
        }
        None
    }
    pub(crate) fn coach_frame(&self, id: &str, d: Div, _p: Palette) -> Div {
        self.orb_mark(d, Subject::Control(id.to_string().into()))
    }
    pub(crate) fn coach_points_to(&self, page: Page) -> bool {
        if !self.coach.visible() || self.busy.is_some() || self.page == page {
            return false;
        }
        if matches!(self.coach.goal, Some(Goal::Path(Track::Personal))) {
            return self.personal_entry_page() == Some(page);
        }
        if let Some(goal) = &self.coach.goal {
            return goal.page() == page;
        }
        if matches!(self.coach.active_stage(), Some(Stage::Workshop(..))) {
            return self.workshop_navigation() == Some(page);
        }
        self.coach
            .active_stage()
            .is_some_and(|stage| stage != Stage::Complete && stage.page() == page)
    }
    pub(crate) fn coach_target(&self) -> Option<&'static str> {
        if self.coach.welcome {
            return self.welcome_target();
        }
        if !self.coach.visible()
            || self.busy.is_some()
            || self.editor.is_some()
            || self.guide.is_some()
            || self.find.is_some()
            || self.confirm.active()
            || self.monitor.panel.is_some()
        {
            return None;
        }
        if matches!(self.coach.goal, Some(Goal::Path(Track::Personal))) {
            return self.personal_entry_target();
        }
        if let Some(goal) = &self.coach.goal {
            return if goal.page() == self.page {
                goal.target(self)
            } else {
                None
            };
        }
        let stage = self.coach.active_stage()?;
        if matches!(stage, Stage::Workshop(..))
            && self.coach.book.as_ref().is_some_and(|b| b.ready(self))
        {
            return None;
        }
        if stage.page() != self.page {
            return None;
        }
        Some(match stage {
            Stage::Personal(step) => return step.target(self),
            Stage::Workshop(route, index) => {
                return Goal::Action(route.steps()[index].action(self)).target(self);
            }
            Stage::Preview => "import",
            Stage::Map => "mapping",
            Stage::Import => "confirm-import",
            Stage::Table => "new-sheet",
            Stage::Phrase => "add-entry",
            Stage::Graph(Step::Sources | Step::Prepare | Step::Analyze) => "add-node",
            Stage::Graph(Step::Wire) => "connect",
            Stage::Graph(Step::Arrange) => "auto-arrange",
            Stage::Graph(Step::Tune) => "edit-node",
            Stage::Save => "save-graph",
            Stage::Run | Stage::Rerun => "run",
            Stage::Evidence
                if self.coach.active_course() == Some(2) && !readout::document_table(self) =>
            {
                "result-picker"
            }
            Stage::Evidence
                if self.coach.active_course() == Some(2) && !readout::selected_keyword(self) =>
            {
                return (!self.query.trim().eq_ignore_ascii_case("R01")).then_some("grid-search");
            }
            Stage::Evidence => "read-evidence",
            Stage::Compare => "compare",
            Stage::Export => "export",
            Stage::Inspect
                if self
                    .coach
                    .active_course()
                    .is_some_and(|c| self.analysis.key != readout::key(c)) =>
            {
                "result-picker"
            }
            Stage::Inspect if self.coach.active_course() == Some(2) && self.query.is_empty() => {
                "grid-search"
            }
            Stage::Inspect | Stage::Complete => return None,
        })
    }
}

pub(crate) trait GuidedControl {
    fn guided(self, studio: &Studio, _p: Palette) -> Self;
}
impl GuidedControl for Stateful<Div> {
    fn guided(self, studio: &Studio, _p: Palette) -> Self {
        let Some(ElementId::Name(name)) = Element::id(&self) else {
            return self;
        };
        let id = if name.as_str() == "empty-import-sheet" {
            SharedString::from("import-sheet")
        } else {
            name
        };
        studio.orb_mark(self, Subject::Control(id))
    }
}
