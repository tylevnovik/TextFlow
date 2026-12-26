//! Serial commands and streaming progress on one dedicated worker. No polling on the UI thread.
use crate::model::{Progress, Workspace};
use crate::repository::ProjectSource;
use anyhow::{Context, Result, bail, ensure};
use async_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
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
    RunWorkflow,
    ExportProject,
    ExportProjectBackup,
    ImportProjectPackage,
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
                    | Self::InspectSources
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

pub struct Reply {
    pub value: Value,
    pub workspace: Option<Box<Workspace>>,
    /// Transfer a read-only concordance to the native view without building
    /// another JSON representation of all matching tokens and documents.
    pub concordance: Option<std::sync::Arc<crate::concordance::Concordance>>,
    /// Optional, in-process view only. Session::call and sidecar JSON keep
    /// their original contracts regardless of the desktop table layout.
    pub packed: Option<std::sync::Arc<crate::table::Packed>>,
}

pub use textflow_compute::RunControl;
pub enum Event {
    Progress(Progress),
    Complete(Result<Reply, String>),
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
    pub program: PathBuf,
    pub script: Option<PathBuf>,
}

pub fn default_workspace() -> Result<PathBuf> {
    textflow_models::default_workspace()
}

impl Config {
    pub fn detect() -> Result<Self> {
        let workspace = default_workspace()?;
        let exe = env::current_exe()?;
        let root = exe.parent().context("找不到程序目录")?;
        let bundled = root.join("engine").join(if cfg!(windows) {
            "textflow-engine.exe"
        } else {
            "textflow-engine"
        });
        if root.join("resources/native-catalog.json").is_file() {
            return Ok(Self {
                workspace,
                program: root.join("resources/textflow-engine"),
                script: None,
            });
        }
        if bundled.is_file()
            || root
                .join("engine/_internal/app/native-catalog.json")
                .is_file()
        {
            return Ok(Self {
                workspace,
                program: bundled,
                script: None,
            });
        }
        // A distributable must never silently search PATH for a system interpreter.
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../services/python-engine");
        let python = source.join(if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        });
        if (cfg!(debug_assertions) || cfg!(feature = "dev-engine"))
            && (python.is_file()
                || env::var_os("TEXTFLOW_NATIVE_CATALOG").is_some_and(|p| Path::new(&p).is_file()))
        {
            return Ok(Self {
                workspace,
                program: python,
                script: Some(source.join("main.py")),
            });
        }
        bail!(
            "缺少随附分析引擎 {}。请修复安装。开发环境请先运行 bootstrap-python.ps1。",
            bundled.display()
        )
    }

    pub fn native_only(&self) -> bool {
        env::var_os("TEXTFLOW_NATIVE_ONLY").is_some_and(|s| s == "1")
            || !self.program.is_file()
            || self.script.is_none()
                && self
                    .program
                    .parent()
                    .is_some_and(|dir| dir.join("native-catalog.json").is_file())
    }
    fn start(&self) -> Result<Process> {
        ensure!(
            !self.native_only(),
            "此操作需要兼容引擎，请使用包含兼容组件的版本"
        );
        let cache = self.workspace.join("cache/matplotlib");
        fs::create_dir_all(&cache)?;
        let mut cmd = Command::new(&self.program);
        if let Some(p) = &self.script {
            cmd.arg(p).current_dir(p.parent().context("引擎目录无效")?);
        } else {
            cmd.current_dir(&self.workspace);
        }
        cmd.arg("native")
            .env("TEXTFLOW_WORKSPACE_ROOT", &self.workspace)
            .env("TEXTFLOW_THREADS", crate::thread_limit().to_string())
            .env("MPLCONFIGDIR", cache)
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        // Don't multiply small numerical jobs by every BLAS thread in every parallel branch.
        for name in [
            "OPENBLAS_NUM_THREADS",
            "OMP_NUM_THREADS",
            "MKL_NUM_THREADS",
            "NUMEXPR_NUM_THREADS",
        ] {
            if env::var_os(name).is_none() {
                cmd.env(name, "1");
            }
        }
        if env::var_os("LOKY_MAX_CPU_COUNT").is_none() {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
            cmd.env("LOKY_MAX_CPU_COUNT", threads.to_string());
        }
        let log = fs::File::create(self.workspace.join("cache/engine.log"))?;
        cmd.stderr(Stdio::from(log));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("无法启动 {}", self.program.display()))?;
        Ok(Process {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().context("无法连接引擎")?),
            child,
            seq: 0,
        })
    }
}

struct Process {
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    child: Child,
    seq: u64,
}

#[derive(Deserialize)]
struct Frame {
    id: u64,
    #[serde(flatten)]
    message: Message,
}

#[derive(Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "lowercase")]
enum Message {
    Progress(Progress),
    Error(String),
    Result(Value),
}

impl Process {
    fn call(
        &mut self,
        action: Action,
        payload: &Value,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<Value> {
        self.seq += 1;
        let input = self.input.as_mut().context("引擎已关闭")?;
        serde_json::to_writer(
            &mut *input,
            &json!({"id":self.seq,"action":action,"payload":payload}),
        )?;
        input.write_all(b"\n")?;
        input.flush()?;
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(
                self.output.read_line(&mut line)? != 0,
                "引擎意外退出，请检查工作区 cache/engine.log"
            );
            let frame: Frame = serde_json::from_str(&line).context("引擎响应格式错误")?;
            ensure!(frame.id == self.seq, "引擎响应序号不匹配");
            match frame.message {
                Message::Progress(p) => emit(p),
                Message::Error(error) => return Err(ActionError(error).into()),
                Message::Result(result) => return Ok(result),
            }
        }
    }
}

#[derive(Debug)]
struct ActionError(String);
impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ActionError {}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

pub struct Session {
    config: Config,
    process: Option<Process>,
    source: Option<ProjectSource>,
    native_reads: bool,
    native_commands: bool,
    workflows: crate::native::WorkflowSession,
    quick: Option<crate::quick::QuickResult>,
    reader: Option<(String, std::sync::Weak<crate::concordance::Concordance>)>,
    counts: Option<crate::native::SavedCounts>,
    audit: Option<(String, usize, crate::audit::AuditIndex)>,
}
impl Session {
    pub fn new(config: Config) -> Self {
        let native_reads = config.native_only()
            || env::var_os("TEXTFLOW_STORAGE_READER").is_none_or(|s| s != "python");
        Self {
            config,
            process: None,
            source: None,
            quick: None,
            reader: None,
            counts: None,
            audit: None,
            native_commands: false,
            workflows: Default::default(),
            native_reads,
        }
    }
    pub fn using_database(&self) -> bool {
        self.source.is_some()
    }
    pub fn started_sidecar(&self) -> bool {
        self.process.is_some()
    }
    fn concordance(&self, p: &Value) -> Result<crate::concordance::Concordance> {
        let source = self.source.as_ref().context("查找语境需使用标准 v2 项目")?;
        let target = serde_json::from_value(p["target"].clone()).context("无法识别选中的词项")?;
        if p["input_sha256"].is_string() {
            self.quick
                .as_ref()
                .context("请重新快速统计")?
                .concordance(source, p, target)
        } else {
            crate::concordance::saved(source, p, target)
        }
    }
    fn read(&self, action: Action, p: &Value) -> Option<Result<Value>> {
        let source = self.source.as_ref()?;
        let get = |key: &str| crate::model::field(p, key);
        if !source.matches(get("project_id")) {
            return None;
        }
        Some(match action {
            Action::LoadTable => source.sheet(get("kind"), get("table_id")),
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
        let mut response = self.dispatch(action, payload, &mut emit)?;
        if action == Action::GetNodeCatalog {
            crate::native::plugins::extend_catalog(&self.config.workspace, &mut response)?;
        }
        Ok(response)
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
        if let Some(response) = self.read(action, payload)
            && (response.is_ok() || self.config.native_only())
        {
            return response;
        }
        // A catalog provided by the compatibility service may still refer
        // to a v2 project. Never silently execute a Rust selection in Python.
        let running = matches!(action, Action::RunWorkflow | Action::RunExperimentMatrix);
        let exporting_history = action == Action::ExportProject && payload["from_snapshot"] == true;
        let migrate = action == Action::ImportProjectPackage && payload["migrate"] == true;
        if (migrate
            || action == Action::GetNodeCatalog && self.config.native_only()
            || self.native_commands
            || (running || exporting_history) && self.source.is_some())
            && let Some(result) = crate::native::dispatch(
                &self.config,
                self.source.as_ref(),
                &mut self.workflows,
                action,
                payload,
                emit,
            )
        {
            return result;
        }
        ensure!(
            !exporting_history,
            "历史导出需要项目的 v2 数据库，请切换为原生读取或在兼容版中迁移项目。"
        );
        ensure!(
            !running || payload["execution_mode"] != "rust",
            "Rust 原生计算需要可读取的 v2 项目。请检查工作区读取方式或先用兼容版迁移项目。"
        );
        ensure!(
            !matches!(action, Action::ImportProjectFiles | Action::InspectSources)
                || (payload["previewed"] != true && payload.get("readers").is_none()),
            "兼容读取模式不支持逐文件设置，请在原生模式打开该项目后重新预览。"
        );
        if self.process.is_none() {
            self.process = Some(self.config.start()?);
        }
        let process = self.process.as_mut().unwrap();
        let mut compatible;
        let args = if matches!(action, Action::RunWorkflow | Action::RunExperimentMatrix)
            && payload["execution_mode"] == "compatibility"
        {
            compatible = payload.clone();
            compatible["execution_mode"] = "auto".into();
            &compatible
        } else {
            payload
        };
        let response = process.call(action, args, emit);
        // Never replay a failed mutation. A later user request can start a fresh worker.
        if let Err(err) = &response
            && !err.is::<ActionError>()
        {
            let _ = process.child.kill();
            self.process = None;
        }
        response
    }
    fn project_index(&mut self, mut index: Value) -> Result<Box<Workspace>> {
        let source = ProjectSource::resolve(&self.config.workspace, &index);
        index["current_project"] = Value::Null;
        index["corpus"] = json!([]);
        let mut ws = Box::new(serde_json::from_value::<Workspace>(index)?);
        crate::native::plugins::extend(&self.config.workspace, &mut ws);
        crate::native::models::attach(&self.config.workspace, &mut ws);
        let attach = || -> Result<_> {
            if let Some(source) = source? {
                let (project, corpus) = source.project()?;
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
            Err(e) if self.config.native_only() => {
                ws.index_warnings.push(format!(
                    "无法自动打开当前项目，请检查项目数据或用兼容版读取。{e:#}"
                ));
            }
            Err(e) => return Err(e),
        }
        Ok(ws)
    }
    fn workspace(&mut self, mut emit: impl FnMut(Progress)) -> Result<Box<Workspace>> {
        self.source = None;
        self.audit = None;
        self.quick = None;
        self.native_commands = false;
        if self.native_reads {
            match crate::native_index::load(&self.config)
                .and_then(|index| self.project_index(index))
            {
                Ok(ws) => {
                    self.native_commands = true;
                    return Ok(ws);
                }
                Err(err) if self.config.native_only() => {
                    return Err(err.context("无法打开本地工作区"));
                }
                Err(err) => eprintln!("Reading workspace via compatibility layer: {err:#}"),
            }
            let index = self.call(Action::NativeIndex, &json!({}), &mut emit)?;
            match self.project_index(index) {
                Ok(ws) => return Ok(ws),
                Err(err) => eprintln!("Reading project via compatibility layer: {err:#}"),
            }
        }
        let snapshot = self.call(Action::LoadWorkspace, &json!({}), emit)?;
        let mut ws =
            Box::new(serde_json::from_value(snapshot).context("项目数据与界面协议不一致")?);
        crate::native::plugins::extend(&self.config.workspace, &mut ws);
        crate::native::models::attach(&self.config.workspace, &mut ws);
        Ok(ws)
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
            Err(e) if e.is::<textflow_compute::Stopped>() => {
                let workspace = if action == Action::RunExperimentMatrix {
                    Some(self.workspace(|_| {})?)
                } else {
                    None
                };
                let message = match action {
                    Action::InspectSources => "已停止预览，尚未导入文件。".to_string(),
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
        if action == Action::LoadWorkspace {
            return Ok(Reply {
                value: Value::Null,
                workspace: Some(self.workspace(emit)?),
                concordance: None,
                packed: None,
            });
        }
        if action == Action::CompareCounts {
            let source = self.source.as_ref().context("对照结果需使用标准 v2 项目")?;
            let (handle, value, packed) = crate::native::SavedCounts::load(source, payload)?;
            self.counts = Some(handle);
            return Ok(Reply {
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
                    value: json!({"key":key,"row_count":table.len()}),
                    workspace: None,
                    concordance: None,
                    packed: Some(std::sync::Arc::new(table)),
                });
            }
        }
        let mut value = self.call(action, payload, &mut *emit)?;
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
            Some(
                self.workspace(|_| {})
                    .context("操作已提交，刷新失败。请重新加载工作区，勿重复提交")?,
            )
        } else {
            None
        };
        Ok(Reply {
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
        let (tx, rx) = async_channel::bounded::<Request>(2);
        std::thread::Builder::new()
            .name("textflow-worker".into())
            .spawn(move || {
                let mut session = Session::new(config);
                while let Ok(req) = rx.recv_blocking() {
                    if matches!(req.action, Action::LoadResult | Action::LoadQuickTable)
                        && req.events.is_closed()
                    {
                        continue;
                    }
                    let result = session
                        .execute_watched(req.action, &req.payload, req.control, |p| {
                            let _ = req.events.send_blocking(Event::Progress(p));
                        })
                        .map_err(|e| format!("{e:#}"));
                    let _ = req.events.send_blocking(Event::Complete(result));
                }
            })?;
        Ok(Self(tx))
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
        let f: Frame = serde_json::from_value(
            json!({"id":3,"event":"progress","data":{"progress":0.3,"message":"校验"}}),
        )
        .unwrap();
        assert_eq!(f.id, 3);
        assert!(matches!(f.message, Message::Progress(_)));
    }
}
