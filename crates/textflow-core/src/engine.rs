//! Serial commands and streaming progress on one dedicated worker. No polling on the UI thread.
use crate::model::{Progress, Workspace};
use crate::repository::ProjectSource;
use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};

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

impl Action {
    pub fn manages_models(self) -> bool {
        matches!(
            self,
            Self::ListModels
                | Self::SetModelRoot
                | Self::InstallModel
                | Self::VerifyModel
                | Self::RemoveModel
        )
    }
    pub fn stoppable(self) -> bool {
        matches!(
            self,
            Self::InspectSources
                | Self::InspectTableSource
                | Self::StoreTableSource
                | Self::TraceEvidence
                | Self::ProfileArtifact
                | Self::PreviewPanel
                | Self::PinEvidence
                | Self::InstallModel
                | Self::VerifyModel
                | Self::ImportProjectFiles
                | Self::QuickAnalyze
                | Self::ExportProject
                | Self::ExportQuick
                | Self::ExportProjectBackup
                | Self::ImportProjectPackage
                | Self::DuplicateProject
                | Self::RunWorkflow
                | Self::RunExperimentMatrix
        )
    }
    pub fn refresh(self) -> bool {
        !self.manages_models()
            && !matches!(
                self,
                Self::GetNodeCatalog
                    | Self::InspectPlugin
                    | Self::ExportProjectBackup
                    | Self::SaveComponentVersion
                    | Self::ListComponentVersions
                    | Self::LoadComponentVersion
                    | Self::SaveProjectTemplate
                    | Self::ListProjectTemplates
                    | Self::SaveImportTemplate
                    | Self::ListImportTemplates
                    | Self::LoadImportTemplate
                    | Self::ExportDictionarySheet
                    | Self::ListReviewTasks
                    | Self::ListExperimentSpecs
                    | Self::CompareRuns
                    | Self::ListIngestionSpecs
                    | Self::LoadArtifactPreview
                    | Self::LoadArtifactPayload
                    | Self::ListRunArtifacts
                    | Self::ListRunAttempts
                    | Self::TraceEvidence
                    | Self::ProfileArtifact
                    | Self::PreviewPanel
                    | Self::InspectSources
                    | Self::InspectTableSource
                    | Self::LoadTable
                    | Self::LoadResult
                    | Self::CompareCounts
                    | Self::ExportCounts
                    | Self::Concordance
                    | Self::ExportConcordance
                    | Self::ExportProject
                    | Self::NativeIndex
                    | Self::QuickAnalyze
                    | Self::LoadQuickTable
                    | Self::ExportQuick
                    | Self::ClearQuick
            )
    }
}

/// Premultiplied pixels prepared on the project worker, ready for the
/// desktop renderer without a second decode on the event loop.
pub struct PagePreview {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}
impl From<crate::figure::Screen> for PagePreview {
    fn from(mut image: crate::figure::Screen) -> Self {
        for pixel in image.rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Self {
            width: image.width,
            height: image.height,
            bgra: image.rgba,
        }
    }
}

pub struct Reply {
    pub value: Value,
    pub panel: Option<Box<PagePreview>>,
    pub workspace: Option<Box<Workspace>>,
    /// Transfer a read-only concordance to the native view without building
    /// another JSON representation of all matching tokens and documents.
    pub concordance: Option<std::sync::Arc<crate::concordance::Concordance>>,
    /// Packed tables are in-process only. Session::call keeps the JSON view.
    pub packed: Option<std::sync::Arc<crate::table::Packed>>,
}

pub use crate::outcome::Failure;
pub use textflow_compute::RunControl;
pub enum Event {
    Progress(Progress),
    Complete(Result<Reply, Failure>),
}

struct Request {
    action: Action,
    payload: Value,
    events: Sender<Event>,
    control: RunControl,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub workspace: PathBuf,
    pub resources: PathBuf,
}

pub fn default_workspace() -> Result<PathBuf> {
    textflow_models::default_workspace()
}

impl Config {
    pub fn detect() -> Result<Self> {
        Self::for_workspace(default_workspace()?)
    }

    /// The application and headless tools use the same read-only resource
    /// tree. An explicit but invalid location must not select another catalog.
    pub fn for_workspace(workspace: impl Into<PathBuf>) -> Result<Self> {
        let exe = env::current_exe()?;
        let override_dir = env::var_os("TEXTFLOW_NATIVE_RESOURCES")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let resources = Self::resource_dir(
            exe.parent().context("找不到程序目录")?,
            override_dir.as_deref(),
        )?;
        Ok(Self {
            workspace: workspace.into(),
            resources,
        })
    }

    fn resource_dir(application: &Path, override_dir: Option<&Path>) -> Result<PathBuf> {
        let mut dir = match override_dir {
            Some(path) => std::path::absolute(path).context("无法解析原生资源目录")?,
            None => application.join("resources"),
        };
        if cfg!(debug_assertions) && override_dir.is_none() && !dir.try_exists()? {
            dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        }
        ensure!(
            dir.join("native-catalog.json").is_file(),
            "未找到原生资源目录中的 native-catalog.json，请检查安装或 TEXTFLOW_NATIVE_RESOURCES 设置。目录为 {}",
            dir.display()
        );
        Ok(dir)
    }
}

pub struct Session {
    config: Config,
    source: Option<ProjectSource>,
    workflows: crate::native::WorkflowSession,
    quick: Option<crate::quick::QuickResult>,
    reader: Option<(String, std::sync::Weak<crate::concordance::Concordance>)>,
    concordance_cache: Option<crate::concordance::CorpusCache>,
    manifest_cache: crate::native_index::ManifestCache,
    counts: Option<crate::native::SavedCounts>,
    audit: Option<(String, usize, crate::audit::AuditIndex)>,
}
impl Session {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            source: None,
            quick: None,
            reader: None,
            concordance_cache: None,
            manifest_cache: Default::default(),
            counts: None,
            audit: None,
            workflows: Default::default(),
        }
    }
    pub fn using_database(&self) -> bool {
        self.source.is_some()
    }
    fn concordance(&mut self, p: &Value) -> Result<crate::concordance::Concordance> {
        let source = self.source.as_ref().context("查找语境需使用标准 v2 项目")?;
        let target = serde_json::from_value(p["target"].clone()).context("无法识别选中的词项")?;
        if p["input_sha256"].is_string() {
            self.quick
                .as_ref()
                .context("请重新快速统计")?
                .concordance(source, p, target)
        } else {
            crate::concordance::saved_cached(source, p, target, &mut self.concordance_cache)
        }
    }
    fn read(&self, action: Action, p: &Value) -> Option<Result<Value>> {
        let source = self.source.as_ref()?;
        let get = |key: &str| crate::model::field(p, key);
        if !source.matches(get("project_id")) {
            return None;
        }
        Some(match action {
            Action::LoadTable => source.sheet_for_view(
                get("kind"),
                get("table_id"),
                p["with_phrase_preview"] == true,
            ),
            Action::LoadResult => source.result(get("key")),
            Action::LoadArtifactPreview => source.artifact(
                get("artifact_id"),
                Some(p["limit"].as_u64().unwrap_or(50) as usize),
            ),
            Action::LoadArtifactPayload => source.artifact(get("artifact_id"), None),
            _ => return None,
        })
    }
    pub fn call(
        &mut self,
        action: Action,
        payload: &Value,
        mut emit: impl FnMut(Progress),
    ) -> Result<Value> {
        self.invoke(action, payload, &mut emit)
            .map(|(value, _)| value)
    }

    fn invoke(
        &mut self,
        action: Action,
        payload: &Value,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<(Value, Option<crate::repository::PublishedManifest>)> {
        let reply = self.dispatch(action, payload, emit);
        let published = self.workflows.published.take();
        let mut response = reply?;
        if matches!(action, Action::GetNodeCatalog | Action::LoadWorkspace) {
            crate::native::plugins::extend_catalog(&self.config.workspace, &mut response)?;
        }
        Ok((response, published))
    }

    // Dynamic dispatch only at progress notifications. Keep a single compiled
    // copy of the engine for every caller (GUI, headless probe and tests).
    fn dispatch(
        &mut self,
        action: Action,
        payload: &Value,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<Value> {
        if matches!(
            action,
            Action::DeleteProject
                | Action::OpenProject
                | Action::CreateProject
                | Action::CreateProjectFromTemplate
                | Action::DuplicateProject
                | Action::ImportProjectPackage
        ) {
            // Drop the previous project's database handles and memoized
            // results, but keep cancellation attached to this request.
            let control = std::mem::take(&mut self.workflows.control);
            self.workflows = Default::default();
            self.workflows.control = control;
            self.reader = None;
            self.concordance_cache = None;
            self.counts = None;
        }
        match action {
            action if action.manages_models() => {
                return crate::native::models::command(
                    &self.config.workspace,
                    action,
                    payload,
                    emit,
                    &self.workflows.control,
                );
            }
            Action::InspectPlugin | Action::InstallPlugin | Action::SetPluginEnabled => {
                return crate::native::plugins::command(&self.config.workspace, action, payload);
            }
            Action::CompareCounts => {
                let source = self.source.as_ref().context("对照结果需使用标准 v2 项目")?;
                let (_, mut meta, table) = crate::native::SavedCounts::load(source, payload)?;
                meta["rows"] =
                    Value::Array((0..table.len()).filter_map(|i| table.row(i)).collect());
                return Ok(meta);
            }
            Action::ExportCounts => {
                let source = self.source.as_ref().context("请重新打开项目")?;
                return self
                    .counts
                    .as_ref()
                    .context("请先打开对照表")?
                    .export(source, payload);
            }
            Action::Concordance => return Ok(serde_json::to_value(self.concordance(payload)?)?),
            Action::ExportConcordance => {
                let (project, weak) = self.reader.as_ref().context("请先打开词项语境")?;
                let source = self
                    .source
                    .as_ref()
                    .filter(|s| {
                        s.matches(project) && s.matches(crate::model::field(payload, "project_id"))
                    })
                    .context("项目已经切换，请重新查找语境")?;
                let data = weak
                    .upgrade()
                    .filter(|v| v.handle == crate::model::field(payload, "handle"))
                    .context("语境已关闭，请重新查询")?;
                return data.export(source);
            }
            Action::QuickAnalyze => {
                let source = self
                    .source
                    .as_ref()
                    .context("快速统计需使用标准 v2 项目，请检查项目格式和读取方式")?;
                let result =
                    crate::quick::QuickResult::run(source, payload, &self.workflows.control, emit)?;
                let preview = result.preview()?;
                self.workflows.control.check_memory_now()?;
                self.quick = Some(result);
                return Ok(preview);
            }
            Action::LoadQuickTable => {
                return self.quick.as_ref().context("请重新统计")?.load(payload);
            }
            Action::ExportQuick => {
                return self.quick.as_ref().context("请重新统计")?.export(
                    self.source.as_ref().context("请重新加载项目")?,
                    payload,
                    &self.workflows.control,
                    emit,
                );
            }
            Action::ClearQuick => {
                self.quick = None;
                return Ok(Value::Null);
            }
            _ => (),
        }
        if action == Action::LoadResult && payload["prefetch"] == true {
            let source = self
                .source
                .as_ref()
                .filter(|src| src.matches(crate::model::field(payload, "project_id")))
                .context("请手动加载结果表")?;
            return source.small_result(crate::model::field(payload, "key"));
        }
        if let Some(response) = self.read(action, payload) {
            return response;
        }
        if action == Action::LoadWorkspace {
            // JSON clients can request the same complete projection as the UI.
            // The UI path keeps typed rows and avoids serializing the corpus.
            let (mut index, _) = self.load_index(false)?;
            if let Some(source) = ProjectSource::resolve(&self.config.workspace, &index)? {
                let (project, corpus) = source.project()?;
                index["current_project"] = project;
                index["corpus"] = Value::Array(corpus);
                self.source = Some(source);
            }
            return Ok(index);
        }
        crate::native::dispatch(
            &self.config,
            self.source.as_ref(),
            &mut self.workflows,
            action,
            payload,
            emit,
        )
    }
    fn load_index(&mut self, typed: bool) -> Result<(Value, bool)> {
        self.source = None;
        self.audit = None;
        self.quick = None;
        self.concordance_cache = None;
        let (mut index, builtin) = if typed {
            crate::native_index::workspace_index(&self.config, &mut self.manifest_cache)?
        } else {
            (
                crate::native_index::load_cached(&self.config, &mut self.manifest_cache)?,
                false,
            )
        };
        index["current_project"] = Value::Null;
        index["corpus"] = json!([]);
        Ok((index, builtin))
    }
    fn project_index(
        &mut self,
        (index, builtin): (Value, bool),
        published: Option<crate::repository::PublishedManifest>,
    ) -> Result<Box<Workspace>> {
        let source = ProjectSource::resolve(&self.config.workspace, &index);
        let mut ws = Box::new(serde_json::from_value::<Workspace>(index)?);
        if builtin {
            ws.node_definitions = std::borrow::Cow::Borrowed(&crate::workflow::registry().entries);
        }
        crate::native::plugins::extend(&self.config.workspace, &mut ws);
        crate::native::models::attach(&self.config.workspace, &mut ws);
        let attach = || -> Result<_> {
            if let Some(source) = source? {
                let (project, corpus) = source.project_with(published)?;
                let project = serde_json::from_value(project)?;
                Ok(Some((source, project, corpus)))
            } else {
                Ok(None)
            }
        };
        match attach() {
            Ok(Some((source, project, corpus))) => {
                self.source = Some(source);
                ws.current_project = Some(project);
                ws.corpus = corpus.into();
            }
            Ok(None) => (),
            Err(e) => {
                ws.index_warnings.push(format!(
                    "无法自动打开当前项目，请检查项目数据。旧项目可以通过“迁移旧项目”另存副本。{e:#}"
                ));
            }
        }
        Ok(ws)
    }
    fn workspace(
        &mut self,
        published: Option<crate::repository::PublishedManifest>,
    ) -> Result<Box<Workspace>> {
        self.load_index(true)
            .and_then(|index| self.project_index(index, published))
            .context("无法打开本地工作区")
    }
    pub fn execute_watched(
        &mut self,
        action: Action,
        payload: &Value,
        control: RunControl,
        emit: impl FnMut(Progress),
    ) -> Result<Reply> {
        self.workflows.control = control;
        let result = self.execute(action, payload, emit);
        self.workflows.control = RunControl::default();
        match result {
            Err(e)
                if e.is::<textflow_compute::Stopped>() && !e.is::<crate::outcome::Committed>() =>
            {
                let workspace = if action == Action::RunExperimentMatrix {
                    Some(self.workspace(None)?)
                } else {
                    None
                };
                let message = match action {
                    Action::InspectSources
                    | Action::InspectTableSource
                    | Action::StoreTableSource => "已停止预览，尚未导入文件。".to_string(),
                    Action::InstallModel => "已停止安装，未改动原有模型。".to_string(),
                    Action::VerifyModel => "已停止校验，模型文件保持不变。".to_string(),
                    Action::ImportProjectFiles => "已停止导入，本批文档没有写入项目。".to_string(),
                    Action::ExportProjectBackup => "已停止备份，已有项目包保持不变。".to_string(),
                    Action::ImportProjectPackage => "已停止恢复，没有添加项目。".to_string(),
                    Action::DuplicateProject => "已停止复制，没有创建副本。".to_string(),
                    Action::ExportProject | Action::ExportQuick => {
                        "已停止导出，原结果和已有文件保持不变。".to_string()
                    }
                    _ => format!("{e:#}"),
                };
                Ok(Reply {
                    panel: None,
                    value: json!({"stopped":true,"message":message}),
                    workspace,
                    concordance: None,
                    packed: None,
                })
            }
            result => result,
        }
    }

    pub fn execute(
        &mut self,
        action: Action,
        payload: &Value,
        mut emit: impl FnMut(Progress),
    ) -> Result<Reply> {
        self.handle(action, payload, &mut emit)
    }
    fn handle(
        &mut self,
        action: Action,
        payload: &Value,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<Reply> {
        if action == Action::PreviewPanel {
            let source = self
                .source
                .as_ref()
                .filter(|s| s.matches(crate::model::field(payload, "project_id")))
                .context("当前项目已切换，请重新选择组合图")?;
            let (value, panel) =
                crate::native::preview_panel(source, payload, &self.workflows.control, emit)?;
            return Ok(Reply {
                value,
                panel: Some(Box::new(panel.into())),
                workspace: None,
                concordance: None,
                packed: None,
            });
        }
        if action == Action::LoadWorkspace {
            return Ok(Reply {
                panel: None,
                value: Value::Null,
                workspace: Some(self.workspace(None)?),
                concordance: None,
                packed: None,
            });
        }
        if action == Action::CompareCounts {
            let source = self.source.as_ref().context("对照结果需使用标准 v2 项目")?;
            let (handle, value, packed) = crate::native::SavedCounts::load(source, payload)?;
            self.counts = Some(handle);
            return Ok(Reply {
                panel: None,
                value,
                packed: Some(packed),
                workspace: None,
                concordance: None,
            });
        }
        if action == Action::Concordance {
            let data = std::sync::Arc::new(self.concordance(payload)?);
            self.reader = Some((
                crate::model::field(payload, "project_id").to_owned(),
                std::sync::Arc::downgrade(&data),
            ));
            return Ok(Reply {
                panel: None,
                value: Value::Null,
                workspace: None,
                packed: None,
                concordance: Some(data),
            });
        }
        if payload["columnar"] == true
            && payload["prefetch"] != true
            && let Some(source) = self
                .source
                .as_ref()
                .filter(|s| s.matches(crate::model::field(payload, "project_id")))
        {
            let key = crate::model::field(payload, "key");
            let data = match action {
                Action::LoadQuickTable => {
                    self.quick.as_ref().context("请重新统计")?.packed(payload)?
                }
                Action::LoadResult => source.packed(key, false)?,
                Action::LoadArtifactPayload => {
                    source.packed(crate::model::field(payload, "artifact_id"), true)?
                }
                _ => None,
            };
            if let Some(table) = data {
                return Ok(Reply {
                    panel: None,
                    value: json!({"key":key,"row_count":table.len()}),
                    workspace: None,
                    concordance: None,
                    packed: Some(std::sync::Arc::new(table)),
                });
            }
        }
        let (mut value, published) = self.invoke(action, payload, &mut *emit)?;
        if action == Action::LoadTable && payload["with_audit"] == true {
            let id = crate::model::field(payload, "project_id");
            let route = usize::try_from(payload["audit_route"].as_u64().unwrap_or(1))?.max(1);
            if self
                .audit
                .as_ref()
                .is_none_or(|(key, n, _)| key != id || *n != route)
            {
                let records = self.dispatch(
                    Action::LoadResult,
                    &json!({"project_id":id,"key":textflow_compute::result_key("audit_table",route)}),
                    emit,
                )?;
                self.audit = Some((
                    id.to_owned(),
                    route,
                    crate::audit::AuditIndex::build(&records),
                ));
            }
            if let Some((_, _, index)) = &self.audit {
                index.annotate(crate::model::field(payload, "kind"), &mut value);
            }
        }
        let workspace = if action.refresh() {
            if matches!(
                action,
                Action::DeleteProject
                    | Action::OpenProject
                    | Action::CreateProject
                    | Action::CreateProjectFromTemplate
                    | Action::DuplicateProject
                    | Action::ImportProjectPackage
            ) {
                self.manifest_cache.clear();
            } else if let Some(source) = &self.source {
                self.manifest_cache.invalidate(source.root());
            } else {
                self.manifest_cache.clear();
            }
            Some(
                self.workspace(published)
                    .context(crate::outcome::Committed(
                        "操作已提交，刷新失败。请重新加载工作区，勿重复提交",
                    ))?,
            )
        } else {
            None
        };
        Ok(Reply {
            panel: None,
            value,
            workspace,
            concordance: None,
            packed: None,
        })
    }
}

pub struct Engine(Sender<Request>);
impl Engine {
    pub fn spawn(config: Config) -> Result<Self> {
        let (tx, rx) = async_channel::bounded::<Request>(16);
        std::thread::Builder::new()
            .name("textflow-worker".into())
            .spawn(move || {
                let mut session = Session::new(config);
                while let Ok(req) = rx.recv_blocking() {
                    if matches!(
                        req.action,
                        Action::LoadResult
                            | Action::LoadQuickTable
                            | Action::LoadTable
                            | Action::ProfileArtifact
                            | Action::LoadArtifactPreview
                            | Action::LoadArtifactPayload
                            | Action::ListRunArtifacts
                            | Action::CompareRuns
                            | Action::CompareCounts
                            | Action::Concordance
                            | Action::InspectSources
                            | Action::GetNodeCatalog
                            | Action::NativeIndex
                    ) && req.events.is_closed()
                    {
                        continue;
                    }
                    let result = session
                        .execute_watched(req.action, &req.payload, req.control, |p| {
                            let _ = req.events.send_blocking(Event::Progress(p));
                        })
                        .map_err(Failure::from);
                    let _ = req.events.send_blocking(Event::Complete(result));
                }
            })?;
        Ok(Self(tx))
    }
    /// True when the worker is gone. A full but live queue is recoverable.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    pub fn submit(&self, action: Action, payload: Value) -> Result<Receiver<Event>> {
        self.submit_watched(action, payload, RunControl::default())
    }
    pub fn submit_watched(
        &self,
        action: Action,
        payload: Value,
        control: RunControl,
    ) -> Result<Receiver<Event>> {
        let (events, rx) = async_channel::bounded(32);
        self.0
            .try_send(Request {
                action,
                payload,
                control,
                events,
            })
            .map_err(|_| anyhow::anyhow!("后台队列不可用，请重启应用"))?;
        Ok(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_names_and_updates() {
        assert_eq!(
            json!(Action::ImportProjectPackage),
            "import-project-package"
        );
        assert!(Action::EditTable.refresh());
        assert!(!Action::LoadTable.refresh());
    }

    #[test]
    fn resources_are_static_and_an_invalid_override_never_falls_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let bundled = root.join("resources");
        let custom = root.join("custom");
        std::fs::create_dir(&bundled)?;
        std::fs::write(bundled.join("native-catalog.json"), "{}")?;
        assert_eq!(Config::resource_dir(root, None)?, bundled);
        assert!(Config::resource_dir(root, Some(&custom)).is_err());
        std::fs::create_dir(&custom)?;
        std::fs::write(custom.join("native-catalog.json"), "{}")?;
        assert_eq!(Config::resource_dir(root, Some(&custom))?, custom);
        Ok(())
    }

    #[test]
    fn retired_modes_are_rejected_before_touching_the_workspace() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let workspace = tmp.path().join("unopened");
        let mut session = Session::new(Config {
            workspace: workspace.clone(),
            resources: tmp.path().join("resources"),
        });
        for action in [Action::RunWorkflow, Action::RunExperimentMatrix] {
            for mode in [
                json!("reference"),
                json!("compatibility"),
                json!("unknown"),
                json!(false),
                Value::Null,
            ] {
                let error = session
                    .call(action, &json!({"execution_mode":mode}), |_| {})
                    .unwrap_err();
                assert!(error.to_string().contains("计算模式"), "{error:#}");
                assert!(!workspace.exists());
            }
        }
        Ok(())
    }
}
