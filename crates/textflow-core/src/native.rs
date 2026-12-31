//! Project actions are validated and executed locally on the Studio worker.
mod archived_workflow;
mod compare;
mod component_library;
mod counts;
pub(crate) mod current_chart;
mod table_source;
pub(crate) use counts::SavedCounts;
pub mod concordance;
mod corpus;
mod dictionary;
mod evidence;
pub(crate) use evidence::panels::preview as preview_panel;
mod experiments;
mod mapping;
pub(crate) mod models;
mod packages;
mod pipeline;
pub(crate) mod plugins;
pub(crate) use pipeline::Session as WorkflowSession;
pub use pipeline::{
    BindingReport, InputPreview, Inspection, Issue, NodeBinding, TargetPreview, inspect_workflow,
};
mod projects;
mod resources;
mod reviews;
mod store;
mod templates;
use crate::{
    engine::{Action, Config},
    model::{Progress, field},
    repository::ProjectSource,
};
use anyhow::{Context, Result, ensure};
pub(crate) use projects::expand_teaching;
use serde_json::Value;
pub(crate) use store::digest as snapshot_digest;
pub(crate) use store::recover;
use textflow_compute::RunControl;

/// Progress belongs to the request's worker. Stop and the last rename must
/// agree on one winner, even when the user clicks during the final check.
struct Task<'a> {
    control: &'a RunControl,
    emit: &'a mut dyn FnMut(Progress),
}
impl<'a> Task<'a> {
    fn start(control: &'a RunControl, emit: &'a mut dyn FnMut(Progress)) -> Self {
        control.start();
        Self { control, emit }
    }
    fn step(&mut self, progress: f32, message: impl Into<String>) -> Result<()> {
        self.control.check()?;
        (self.emit)(Progress {
            progress,
            message: message.into(),
            detail: None,
        });
        self.control.check()
    }
    fn commit(&mut self, check: &str, publish: &str) -> Result<()> {
        self.step(0.97, check)?;
        self.control.publish()?;
        self.step(0.99, publish)
    }
}

pub(crate) fn dispatch(
    cfg: &Config,
    src: Option<&ProjectSource>,
    session: &mut WorkflowSession,
    action: Action,
    p: &Value,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    use Action::*;
    if matches!(action, RunWorkflow | RunExperimentMatrix) {
        pipeline::execution_mode(p)?;
        session.workspace = cfg.workspace.clone();
        session.control.start();
    }
    if matches!(action, GetNodeCatalog | NativeIndex) {
        return if action == NativeIndex {
            crate::native_index::load(cfg)
        } else {
            crate::native_index::catalog(cfg)
        };
    }
    if action == InspectSources {
        return corpus::inspect(
            src.filter(|project| project.matches(field(p, "project_id"))),
            p,
            emit,
            &session.control,
        );
    }
    if matches!(
        action,
        LoadTable | LoadResult | LoadArtifactPreview | LoadArtifactPayload
    ) {
        anyhow::bail!("当前项目已切换或没有打开，请重新载入后再试");
    }
    if !matches!(
        action,
        CreateProject
            | SaveExperimentSpec
            | ListExperimentSpecs
            | RunExperimentMatrix
            | CompareRuns
            | ListRunArtifacts
            | CreateReviewTask
            | ResolveReviewTask
            | ListReviewTasks
            | ApplyReviewResolution
            | RunWorkflow
            | ExportProject
            | ExportProjectBackup
            | ImportProjectPackage
            | DuplicateProject
            | CreateProjectFromTemplate
            | SaveComponentVersion
            | ListComponentVersions
            | LoadComponentVersion
            | SaveProjectTemplate
            | ListProjectTemplates
            | SaveImportTemplate
            | ListImportTemplates
            | LoadImportTemplate
            | CreateCorpusView
            | UpdateCorpusView
            | DeleteCorpusView
            | SaveIngestionSpec
            | ListIngestionSpecs
            | EditTable
            | ImportDictionarySheet
            | ExportDictionarySheet
            | ImportProjectFiles
            | ListRunAttempts
            | PreviewPanel
            | ProfileArtifact
            | TraceEvidence
            | PinEvidence
            | InspectTableSource
            | StoreTableSource
            | UpdateCorpusDocument
            | DeleteCorpusDocument
            | OpenProject
            | DeleteProject
            | SaveProject
    ) {
        anyhow::bail!("无法执行项目命令 {action:?}");
    }
    let _guard = store::lock(&cfg.workspace)?;
    let projects = store::child(&cfg.workspace, "projects")?;
    let key = field(p, "project_id");
    match action {
        SaveComponentVersion | ListComponentVersions | LoadComponentVersion => {
            component_library::execute(&cfg.workspace, action, p)
        }
        SaveProjectTemplate | ListProjectTemplates | SaveImportTemplate | ListImportTemplates
        | LoadImportTemplate => templates::execute(&cfg.workspace, &projects, action, p),
        CreateProject | CreateProjectFromTemplate => projects::create(cfg, &projects, p),
        ExportProjectBackup => packages::export(&projects, p, Task::start(&session.control, emit)),
        ImportProjectPackage => {
            packages::import(cfg, &projects, p, Task::start(&session.control, emit))
        }
        DuplicateProject => packages::duplicate(&projects, p, Task::start(&session.control, emit)),
        OpenProject => projects::open(&projects, key),
        DeleteProject => projects::remove(&projects, key),
        _ => {
            let src = src.context("请先打开项目")?;
            ensure!(
                src.matches(if action == SaveProject {
                    field(p, "id")
                } else {
                    key
                }),
                "当前项目已切换，请重新载入"
            );
            let dir = src.root();
            ensure!(
                dir.canonicalize()?.parent() == Some(projects.canonicalize()?.as_path()),
                "项目目录已变更"
            );
            match action {
                SaveProject => projects::save(dir, p, session),
                ListRunAttempts => pipeline::attempts::list(&cfg.workspace, dir, key),
                PreviewPanel => preview_panel(src, p, &session.control, emit).map(|r| r.0),
                ProfileArtifact => {
                    evidence::profile::run(src, p, Task::start(&session.control, emit))
                }
                TraceEvidence | PinEvidence => evidence::trace(
                    &cfg.workspace,
                    src,
                    p,
                    action == PinEvidence,
                    Task::start(&session.control, emit),
                ),
                InspectTableSource | StoreTableSource => table_source::select(
                    &cfg.workspace,
                    dir,
                    p,
                    action == StoreTableSource,
                    &session.control,
                    emit,
                ),
                ImportProjectFiles => corpus::import(dir, p, emit, &session.control),
                UpdateCorpusDocument if p.get("remap_source").is_some() => {
                    let request = &p["remap_source"];
                    let control = session.control.clone();
                    control.start();
                    session.change_document(dir, key, 0, |db, m| {
                        corpus::remap::apply(db, m, dir, request, &control)
                    })
                }
                UpdateCorpusDocument => {
                    let patch = &p["document"];
                    let writes = if field(patch, "doc_id").is_empty() {
                        1
                    } else {
                        2
                    };
                    session.change_document(dir, key, writes, |db, _| corpus::edit(db, patch))
                }
                DeleteCorpusDocument => session.change_document(dir, key, 1, |db, m| {
                    corpus::remove(db, m, field(p, "doc_id"))
                }),
                EditTable => store::mutate(dir, key, |db, m| dictionary::edit(db, m, p)),
                ImportDictionarySheet => dictionary::import(dir, p),
                ExportDictionarySheet => dictionary::export(src, p),
                CreateCorpusView | UpdateCorpusView | DeleteCorpusView => {
                    store::mutate(dir, key, |_, m| resources::view(m, action, p))
                }
                SaveIngestionSpec => store::mutate(dir, key, |_, m| resources::spec(m, &p["spec"])),
                ListIngestionSpecs => Ok(
                    crate::repository::file(&dir.join("project.json"))?["ingestion_specs"].take(),
                ),

                ExportProject => pipeline::outputs::export(src, p, &session.control, emit),
                RunWorkflow => pipeline::execute(dir, p, &Value::Null, session, emit),
                CreateReviewTask
                    if crate::semantic::classification_column(field(&p["task"], "review_type"))
                        .is_some() =>
                {
                    store::mutate(dir, key, |db, m| {
                        reviews::classification::enqueue(db, m, &p["task"])
                    })
                }
                CreateReviewTask => store::mutate(dir, key, |_, m| reviews::create(m, p)),
                ResolveReviewTask | ApplyReviewResolution => {
                    store::mutate(dir, key, |db, m| reviews::resolve(db, m, p))
                }
                ListReviewTasks if p["classification_view"].is_string() => {
                    reviews::classification::inspect(src, p)
                }
                ListReviewTasks => Ok(reviews::list(
                    &crate::repository::file(&dir.join("project.json"))?,
                    p,
                )),
                SaveExperimentSpec => store::mutate(dir, key, |_, m| experiments::save(cfg, m, p)),
                ListExperimentSpecs => Ok(
                    serde_json::json!({"project_id":key,"experiments":crate::repository::file(&dir.join("project.json"))?["experiment_specs"]}),
                ),
                RunExperimentMatrix => experiments::execute(cfg, dir, p, session, emit),
                CompareRuns => compare::runs(src, p),
                ListRunArtifacts => compare::list(src, p),
                _ => unreachable!(),
            }
        }
    }
}
