//! Submission, dispatch and completion must agree even if the receiver is
//! dropped. Keep the public action names stable and classify new actions here.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    LoadWorkspace,
    GetNodeCatalog,
    InspectPlugin,
    InstallPlugin,
    SetPluginEnabled,
    ListModels,
    SetModelRoot,
    InstallModel,
    VerifyModel,
    RemoveModel,
    CreateProject,
    CreateProjectFromTemplate,
    OpenProject,
    DuplicateProject,
    DeleteProject,
    ImportProjectFiles,
    InspectTableSource,
    StoreTableSource,
    ListRunAttempts,
    TraceEvidence,
    PreviewPanel,
    ProfileArtifact,
    PinEvidence,
    RunWorkflow,
    ExportProject,
    ExportProjectBackup,
    ImportProjectPackage,
    SaveComponentVersion,
    ListComponentVersions,
    LoadComponentVersion,
    SaveProjectTemplate,
    ListProjectTemplates,
    SaveImportTemplate,
    ListImportTemplates,
    LoadImportTemplate,
    SaveProject,
    UpdateCorpusDocument,
    DeleteCorpusDocument,
    ImportDictionarySheet,
    ExportDictionarySheet,
    CreateReviewTask,
    ListReviewTasks,
    ResolveReviewTask,
    ApplyReviewResolution,
    SaveExperimentSpec,
    ListExperimentSpecs,
    RunExperimentMatrix,
    CompareRuns,
    SaveIngestionSpec,
    ListIngestionSpecs,
    CreateCorpusView,
    UpdateCorpusView,
    DeleteCorpusView,
    LoadArtifactPreview,
    LoadArtifactPayload,
    ListRunArtifacts,
    InspectSources,
    LoadTable,
    EditTable,
    LoadResult,
    CompareCounts,
    ExportCounts,
    Concordance,
    ExportConcordance,
    NativeIndex,
    QuickAnalyze,
    LoadQuickTable,
    ExportQuick,
    ClearQuick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// Session-local commands, including typed/columnar fast paths.
    Local,
    Catalog,
    Plugins,
    Models,
    /// Requires a matching, already open project reader.
    Source,
    /// File inspection can run before a project exists.
    Inspect,
    /// Must take the workspace writer lock before resolving project paths.
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Completion {
    /// A queued read may be skipped when its receiver has gone away.
    Discardable,
    /// Reply without replacing the workspace. Includes exports and other writes.
    Keep,
    Refresh,
    /// Release the old project's handles and invalidate all manifest entries.
    Switch,
}

#[derive(Clone, Copy)]
struct Policy {
    route: Route,
    completion: Completion,
    stoppable: bool,
}

impl Action {
    fn policy(self) -> Policy {
        use Action::*;
        use Completion::*;
        use Route::*;
        let task = |route, completion| Policy {
            route,
            completion,
            stoppable: false,
        };
        let watched = |route, completion| Policy {
            route,
            completion,
            stoppable: true,
        };
        match self {
            LoadWorkspace => task(Local, Refresh),
            GetNodeCatalog | NativeIndex => task(Catalog, Discardable),
            InspectPlugin => task(Plugins, Keep),
            InstallPlugin | SetPluginEnabled => task(Plugins, Refresh),
            ListModels | SetModelRoot | RemoveModel => task(Models, Keep),
            InstallModel | VerifyModel => watched(Models, Keep),
            CreateProject | CreateProjectFromTemplate | OpenProject | DeleteProject => {
                task(Project, Switch)
            }
            DuplicateProject | ImportProjectPackage => watched(Project, Switch),
            ImportProjectFiles | StoreTableSource | PinEvidence | RunWorkflow
            | RunExperimentMatrix => watched(Project, Refresh),
            InspectTableSource | TraceEvidence | PreviewPanel | ExportProject
            | ExportProjectBackup => watched(Project, Keep),
            ListRunAttempts
            | SaveComponentVersion
            | ListComponentVersions
            | LoadComponentVersion
            | SaveProjectTemplate
            | ListProjectTemplates
            | SaveImportTemplate
            | ListImportTemplates
            | LoadImportTemplate
            | ExportDictionarySheet
            | ListReviewTasks
            | ListExperimentSpecs
            | ListIngestionSpecs => task(Project, Keep),
            ProfileArtifact => watched(Project, Discardable),
            SaveProject
            | UpdateCorpusDocument
            | DeleteCorpusDocument
            | ImportDictionarySheet
            | CreateReviewTask
            | ResolveReviewTask
            | ApplyReviewResolution
            | SaveExperimentSpec
            | SaveIngestionSpec
            | CreateCorpusView
            | UpdateCorpusView
            | DeleteCorpusView
            | EditTable => task(Project, Refresh),
            CompareRuns | ListRunArtifacts => task(Project, Discardable),
            LoadArtifactPreview | LoadArtifactPayload | LoadTable | LoadResult => {
                task(Source, Discardable)
            }
            InspectSources => watched(Inspect, Discardable),
            CompareCounts | Concordance | LoadQuickTable => task(Local, Discardable),
            ExportCounts | ExportConcordance | ClearQuick => task(Local, Keep),
            QuickAnalyze | ExportQuick => watched(Local, Keep),
        }
    }

    pub(crate) fn route(self) -> Route {
        self.policy().route
    }

    pub(super) fn may_skip_when_closed(self) -> bool {
        self.policy().completion == Completion::Discardable
    }

    pub(super) fn switches_project(self) -> bool {
        self.policy().completion == Completion::Switch
    }

    pub fn manages_models(self) -> bool {
        self.route() == Route::Models
    }

    pub fn stoppable(self) -> bool {
        self.policy().stoppable
    }

    pub fn refresh(self) -> bool {
        matches!(
            self.policy().completion,
            Completion::Refresh | Completion::Switch
        )
    }

    /// A running matrix uses the saved workflow. Reopening the workspace
    /// or switching projects would discard an unsaved draft.
    pub fn requires_saved_workflow(self) -> bool {
        self.switches_project() || matches!(self, Self::LoadWorkspace | Self::RunExperimentMatrix)
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Route};

    #[test]
    fn the_queue_may_abandon_reads_but_never_a_pending_write() {
        for op in [
            LoadTable,
            CompareRuns,
            NativeIndex,
            ProfileArtifact,
            InspectSources,
        ] {
            assert!(op.may_skip_when_closed());
            assert!(!op.refresh());
        }
        for op in [
            SaveProject,
            PinEvidence,
            StoreTableSource,
            ClearQuick,
            InstallModel,
            RunWorkflow,
            ExportProject,
            ExportProjectBackup,
            SaveComponentVersion,
            ExportCounts,
        ] {
            assert!(!op.may_skip_when_closed());
        }
        assert_eq!(LoadResult.route(), Route::Source);
        assert_eq!(LoadQuickTable.route(), Route::Local);
        assert_eq!(CompareRuns.route(), Route::Project);
        assert!(InspectSources.stoppable());
    }

    #[test]
    fn project_transitions_agree_on_handle_lifetime_and_draft_protection() {
        for op in [
            CreateProject,
            CreateProjectFromTemplate,
            OpenProject,
            DuplicateProject,
            ImportProjectPackage,
            DeleteProject,
        ] {
            assert!(op.switches_project() && op.refresh() && op.requires_saved_workflow());
            assert_eq!(op.route(), Route::Project);
        }
        for op in [RunExperimentMatrix, LoadWorkspace] {
            assert!(op.requires_saved_workflow() && !op.switches_project());
        }
        assert!(!SaveProject.requires_saved_workflow());
        assert!(!RunWorkflow.requires_saved_workflow());
        assert!(RunWorkflow.stoppable() && RunWorkflow.refresh());
        assert!(VerifyModel.manages_models() && !VerifyModel.refresh());
    }
}
