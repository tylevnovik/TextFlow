//! A single isolated inference session with an optional single-model warm slot.
//! Executable and model paths never come from a project or request.
use crate::Check;
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};
use textflow_models::Model;
use textflow_neural::{
    Batch, BatchGroup, HandshakeError, Input, MAX_BATCH, Prediction, Reply, ReplyFormat, Request,
    frame,
};

pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const REAPER_POLL_INTERVAL: Duration = Duration::from_secs(2);
const MIN_WARM_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) fn warm_memory_floor(model_bytes: u64) -> u64 {
    model_bytes.saturating_mul(2).max(MIN_WARM_HEADROOM_BYTES)
}

pub trait Runtime {
    /// Resolve the engine identity before opening a cache, including for a
    /// fully cached request. External runtimes never share the local worker's
    /// keys by default. Version this namespace when changing their arithmetic.
    fn cache_namespace(&self, requested: crate::Backend) -> Result<String> {
        Ok(format!(
            "external:{}:{}",
            std::any::type_name::<Self>(),
            requested.cache_namespace()
        ))
    }
    /// Stable adapter/driver arithmetic profile of the active Vulkan session.
    /// External runtimes already have a private cache namespace by default.
    fn gpu_profile(&self) -> Option<&str> {
        None
    }
    fn start(&mut self, model: &Model, check: &Check<'_>) -> Result<String>;
    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>>;
    /// Never concatenate inputs before inference. Dynamic quantization can
    /// change even if just one neighbouring document changes.
    fn group_size(&self) -> usize {
        1
    }
    fn predict_group(&mut self, group: BatchGroup, check: &Check<'_>) -> Result<Vec<Prediction>> {
        ensure!(group.valid(), "无效的推理批次组");
        let mut output = Vec::new();
        for batch in group.batches {
            check()?;
            let rows = self.predict(&batch.items, check)?;
            ensure!(rows.len() == batch.items.len(), "推理结果条数不符");
            output.extend(rows);
        }
        Ok(output)
    }
    /// Consume lazily, preserving the order (and exact logical boundaries)
    /// of both requests and results. External runtimes remain synchronous.
    fn predict_series(
        &mut self,
        groups: &mut dyn Iterator<Item = BatchGroup>,
        accept: &mut dyn FnMut(Vec<Prediction>) -> Result<()>,
        check: &Check<'_>,
    ) -> Result<()> {
        for group in groups {
            check()?;
            accept(self.predict_group(group, check)?)?;
        }
        Ok(())
    }
    fn finish(&mut self);
    /// Immediately terminate the active worker and discard any warm slot.
    fn discard(&mut self) {
        self.finish();
    }
    /// Bind cache project scope and full-recompute isolation for this run.
    fn configure_session(&mut self, _cache_scope: Option<&Path>, _full_recompute: bool) {}
}

static WORKER_PIDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Snapshot of our dedicated local inference children, including startup.
/// A process may exit after registration. Check its parent before counting it.
pub fn active_worker_pids() -> Vec<u32> {
    let mut pids = WORKER_PIDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Immediately evict and terminate the idle worker in the default warm slot.
pub fn release_warm_worker() {
    DEFAULT_POOL.clear();
}

struct Registration(u32);

impl Registration {
    fn new(pid: u32) -> Self {
        WORKER_PIDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(pid);
        Self(pid)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut pids = WORKER_PIDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = pids.iter().position(|pid| *pid == self.0) {
            pids.swap_remove(i);
        }
    }
}

#[derive(Debug)]
enum IoFailure {
    TransportDead(anyhow::Error),
    Fatal(anyhow::Error),
}

impl std::fmt::Display for IoFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TransportDead(err) | Self::Fatal(err) => std::fmt::Display::fmt(err, f),
        }
    }
}

enum ExchangeError {
    TransportDead(anyhow::Error),
    Fatal(anyhow::Error),
}

impl ExchangeError {
    fn into_error(self) -> anyhow::Error {
        match self {
            Self::TransportDead(err) | Self::Fatal(err) => err,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|meta| Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelStamp {
    program: Option<FileStamp>,
    user_files: Vec<(String, Option<FileStamp>)>,
    bundled_files: Vec<(String, Option<FileStamp>)>,
}

impl ModelStamp {
    fn capture(program: &Path, user_root: Option<&Path>, model: &Model) -> Self {
        let resolved_user = user_root
            .map(Path::to_path_buf)
            .or_else(|| textflow_models::default_root().ok());
        let user_files = match resolved_user {
            Some(root) => {
                let dir = root.join(&model.id);
                let mut entries = Vec::with_capacity(model.files.len() + 1);
                entries.push((
                    "textflow-model.json".to_owned(),
                    FileStamp::read(&dir.join("textflow-model.json")),
                ));
                for file in &model.files {
                    entries.push((file.name.clone(), FileStamp::read(&dir.join(&file.name))));
                }
                entries
            }
            None => Vec::new(),
        };
        let bundled_files = match program.parent() {
            Some(parent) => {
                let dir = parent.join(textflow_models::BUNDLED_DIR).join(&model.id);
                model
                    .files
                    .iter()
                    .map(|file| (file.name.clone(), FileStamp::read(&dir.join(&file.name))))
                    .collect()
            }
            None => Vec::new(),
        };
        Self {
            program: FileStamp::read(program),
            user_files,
            bundled_files,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotKey {
    program: PathBuf,
    root: Option<PathBuf>,
    env_model_dir: Option<OsString>,
    env_workspace_root: Option<OsString>,
    gpu_force_tiled: Option<OsString>,
    gpu_allow_software: Option<OsString>,
    cache_scope: Option<PathBuf>,
    model_id: String,
    fingerprint: String,
    backend: crate::Backend,
    threads: usize,
}

impl SlotKey {
    fn new(
        program: PathBuf,
        root: Option<&Path>,
        cache_scope: Option<&Path>,
        model: &Model,
        backend: crate::Backend,
        threads: usize,
    ) -> Self {
        Self {
            program,
            root: root.map(normalize_path),
            env_model_dir: std::env::var_os("TEXTFLOW_MODEL_DIR"),
            env_workspace_root: std::env::var_os("TEXTFLOW_WORKSPACE_ROOT"),
            gpu_force_tiled: std::env::var_os("TEXTFLOW_GPU_FORCE_TILED"),
            gpu_allow_software: std::env::var_os("TEXTFLOW_GPU_ALLOW_SOFTWARE"),
            cache_scope: cache_scope.map(normalize_path),
            model_id: model.id.clone(),
            fingerprint: model.fingerprint(),
            backend,
            threads,
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn has_memory_headroom(model_bytes: u64) -> bool {
    let Ok(budget) = textflow_semantic::Budget::new() else {
        return false;
    };
    let audit = budget.audit();
    let effective = [
        audit["host_budget_bytes"].as_u64(),
        audit["configured_limit_bytes"].as_u64(),
    ]
    .into_iter()
    .flatten()
    .min();
    effective.is_none_or(|limit| limit >= warm_memory_floor(model_bytes))
}

struct Worker {
    child: Child,
    _registration: Registration,
    group_format: ReplyFormat,
    gpu_profile: Option<String>,
    engine: String,
    model_bytes: u64,
    input: SyncSender<Vec<u8>>,
    output: Receiver<std::result::Result<Reply, IoFailure>>,
}

struct ActiveMeta {
    key: SlotKey,
    stamp: ModelStamp,
    model: Model,
    reused_unverified: bool,
}

struct WarmEntry {
    key: SlotKey,
    stamp: ModelStamp,
    worker: Worker,
    expires_at: Instant,
}

struct WarmState {
    entry: Option<WarmEntry>,
    reaper_started: bool,
    shutdown: bool,
    poll_interval: Duration,
}

type PressureProbe = Box<dyn Fn(u64) -> bool + Send + Sync>;

struct WarmPoolInner {
    state: Mutex<WarmState>,
    wake: Condvar,
    pressure: PressureProbe,
}

struct WarmPool {
    inner: Arc<WarmPoolInner>,
    reaper: Mutex<Option<JoinHandle<()>>>,
}

impl WarmPool {
    fn new(poll_interval: Duration, pressure: PressureProbe) -> Self {
        Self {
            inner: Arc::new(WarmPoolInner {
                state: Mutex::new(WarmState {
                    entry: None,
                    reaper_started: false,
                    shutdown: false,
                    poll_interval,
                }),
                wake: Condvar::new(),
                pressure,
            }),
            reaper: Mutex::new(None),
        }
    }

    fn take(&self, key: &SlotKey, stamp: &ModelStamp) -> Option<Worker> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.entry.take();
        drop(state);
        let mut entry = entry?;
        if entry.key == *key
            && entry.stamp == *stamp
            && Instant::now() < entry.expires_at
            && !(self.inner.pressure)(entry.worker.model_bytes)
            && entry.worker.is_alive()
        {
            Some(entry.worker)
        } else {
            drop(entry);
            None
        }
    }

    fn park(&self, key: SlotKey, stamp: ModelStamp, mut worker: Worker, timeout: Duration) {
        if timeout.is_zero() || (self.inner.pressure)(worker.model_bytes) || !worker.is_alive() {
            drop(worker);
            self.clear();
            return;
        }
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            let previous = state.entry.take();
            drop(state);
            drop(previous);
            drop(worker);
            return;
        }
        let previous = state.entry.replace(WarmEntry {
            key,
            stamp,
            worker,
            expires_at: Instant::now() + timeout,
        });
        if !state.reaper_started {
            let inner_clone = Arc::clone(&self.inner);
            match std::thread::Builder::new()
                .name("model-reaper".into())
                .spawn(move || reap_loop(inner_clone))
            {
                Ok(handle) => {
                    state.reaper_started = true;
                    drop(state);
                    let mut slot = self.reaper.lock().unwrap_or_else(|e| e.into_inner());
                    *slot = Some(handle);
                }
                Err(_) => {
                    // 无法启动后台回收线程，立即回收避免遗留无人看管的子进程。
                    let orphan = state.entry.take();
                    drop(state);
                    drop(previous);
                    drop(orphan);
                    return;
                }
            }
        } else {
            drop(state);
        }
        self.inner.wake.notify_one();
        drop(previous);
    }

    fn clear(&self) {
        let evicted = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.entry.take()
        };
        drop(evicted);
    }

    fn evict_other_scope(&self, cache_scope: Option<&Path>) {
        let evicted = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if state
                .entry
                .as_ref()
                .is_some_and(|entry| entry.key.cache_scope.as_deref() != cache_scope)
            {
                state.entry.take()
            } else {
                None
            }
        };
        drop(evicted);
    }
}

impl Drop for WarmPool {
    fn drop(&mut self) {
        let evicted = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            state.entry.take()
        };
        self.inner.wake.notify_all();
        drop(evicted);
        if let Some(handle) = self.reaper.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

fn reap_loop(inner: Arc<WarmPoolInner>) {
    let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if state.shutdown {
            let evicted = state.entry.take();
            drop(state);
            drop(evicted);
            break;
        }
        let evicted = match state.entry.as_mut() {
            Some(entry) => {
                let now = Instant::now();
                if now >= entry.expires_at
                    || (inner.pressure)(entry.worker.model_bytes)
                    || !entry.worker.is_alive()
                {
                    state.entry.take()
                } else {
                    let wait = entry
                        .expires_at
                        .saturating_duration_since(now)
                        .min(state.poll_interval);
                    let (next, _) = inner
                        .wake
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                    continue;
                }
            }
            None => {
                state = inner.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                continue;
            }
        };
        drop(state);
        drop(evicted);
        state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
    }
}

static DEFAULT_POOL: LazyLock<Arc<WarmPool>> =
    LazyLock::new(|| Arc::new(WarmPool::new(REAPER_POLL_INTERVAL, Box::new(|_| false))));

fn read_reply(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
) -> std::result::Result<Reply, IoFailure> {
    let payload = match frame::read(reader, buf) {
        Ok(Some(payload)) => payload,
        Ok(None) => {
            return Err(IoFailure::TransportDead(anyhow::anyhow!(
                "推理程序提前结束，请检查模型及可用内存"
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
            return Err(IoFailure::Fatal(anyhow::anyhow!("推理结果超出传输上限")));
        }
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(IoFailure::Fatal(anyhow::anyhow!(
                "推理结果不完整，缺少帧结束符"
            )));
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
            ) =>
        {
            return Err(IoFailure::TransportDead(
                anyhow::Error::new(error).context("读取本机推理结果失败"),
            ));
        }
        Err(error) => {
            return Err(IoFailure::Fatal(
                anyhow::Error::new(error).context("读取本机推理结果失败"),
            ));
        }
    };
    serde_json::from_slice(payload).map_err(|error| {
        IoFailure::Fatal(anyhow::Error::new(error).context("无法解析本机推理结果"))
    })
}

/// A group that expands beyond the frame limit may still be sent one logical
/// batch at a time. Any other serialization error must surface immediately.
fn encode_request(request: &Request) -> Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    let mut writer = frame::Writer::new(&mut buf);
    match serde_json::to_writer(&mut writer, request) {
        Ok(()) => {
            writer.finish();
            Ok(Some(buf))
        }
        Err(error) if error.io_error_kind() == Some(io::ErrorKind::FileTooLarge) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn program() -> Result<PathBuf> {
    let name = if cfg!(windows) {
        "textflow-infer.exe"
    } else {
        "textflow-infer"
    };
    let mut path = std::env::current_exe()?.with_file_name(name);
    if let Some(custom) = std::env::var_os("TEXTFLOW_INFER_BIN") {
        let custom = PathBuf::from(custom);
        ensure!(custom.is_absolute(), "TEXTFLOW_INFER_BIN 须为绝对路径");
        path = custom;
    }
    ensure!(
        path.is_file(),
        "缺少随包的推理程序 {name}，请完整解压或重新安装 TextFlow"
    );
    Ok(path)
}

impl Worker {
    fn open_command(model: &Model, mut cmd: Command, backend: crate::Backend) -> Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd.spawn().context("未能启动本机推理程序")?;
        let mut stdin = child.stdin.take().context("推理输入不可用")?;
        let mut stdout = BufReader::new(child.stdout.take().context("推理输出不可用")?);
        let (input, requests) = mpsc::sync_channel::<Vec<u8>>(2);
        let (tx, output) = mpsc::sync_channel(1);
        let worker = Self {
            _registration: Registration::new(child.id()),
            gpu_profile: None,
            engine: String::new(),
            model_bytes: model.bytes(),
            child,
            group_format: if backend.grouped() && model.task == textflow_models::Task::Embedding {
                ReplyFormat::Vectors {
                    dimensions: model.dimensions,
                }
            } else {
                ReplyFormat::Predictions
            },
            input,
            output,
        };
        // A second request may exceed the OS pipe capacity while the worker
        // writes the first response. Neither direction may block the other.
        let failures = tx.clone();
        std::thread::Builder::new()
            .name("model-tx".into())
            .spawn(move || {
                while let Ok(request) = requests.recv() {
                    if let Err(error) = stdin.write_all(&request).and_then(|_| stdin.flush()) {
                        let _ = failures.send(Err(IoFailure::TransportDead(
                            anyhow::Error::new(error).context("发送本机推理请求失败"),
                        )));
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("model-rx".into())
            .spawn(move || {
                let mut buf = Vec::new();
                loop {
                    let result = read_reply(&mut stdout, &mut buf);
                    let ended = result.is_err();
                    if tx.send(result).is_err() || ended {
                        break;
                    }
                }
            })?;
        Ok(worker)
    }

    fn open_at(
        program: &Path,
        model: &Model,
        threads: usize,
        backend: crate::Backend,
        root: Option<&Path>,
    ) -> Result<Self> {
        let mut cmd = Command::new(program);
        if let Some(root) = root {
            cmd.env("TEXTFLOW_MODEL_DIR", root);
        }
        if backend.specialized_gpu() {
            cmd.arg("--defer-gpu-weights");
        }
        cmd.args([
            "--model",
            &model.id,
            "--threads",
            &threads.to_string(),
            "--backend",
            backend.name(),
        ])
        .env("RTEN_NUM_THREADS", threads.to_string())
        .env("RAYON_NUM_THREADS", threads.to_string())
        .env("TOKENIZERS_PARALLELISM", "false");
        Self::open_command(model, cmd, backend)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
            && matches!(self.output.try_recv(), Err(TryRecvError::Empty))
    }

    fn exchange_checked(
        &self,
        buf: Vec<u8>,
        expected: usize,
        format: ReplyFormat,
        check: &Check<'_>,
    ) -> std::result::Result<Vec<Prediction>, ExchangeError> {
        self.send_checked(buf, check)?;
        self.receive_batch(expected, format, check)
    }

    fn send_checked(
        &self,
        buf: Vec<u8>,
        check: &Check<'_>,
    ) -> std::result::Result<(), ExchangeError> {
        check().map_err(ExchangeError::Fatal)?;
        if self.input.try_send(buf).is_err() {
            return Err(ExchangeError::TransportDead(anyhow::anyhow!(
                "推理程序未就绪或已停止"
            )));
        }
        Ok(())
    }

    fn receive_batch(
        &self,
        expected: usize,
        format: ReplyFormat,
        check: &Check<'_>,
    ) -> std::result::Result<Vec<Prediction>, ExchangeError> {
        let reply = self.receive_checked(check)?;
        let rows = format
            .decode(reply)
            .map_err(|msg| ExchangeError::Fatal(anyhow::Error::msg(msg)))?;
        if rows.len() != expected {
            return Err(ExchangeError::Fatal(anyhow::anyhow!("推理结果条数不符")));
        }
        Ok(rows)
    }

    fn receive_checked(&self, check: &Check<'_>) -> std::result::Result<Reply, ExchangeError> {
        let start = Instant::now();
        loop {
            check().map_err(ExchangeError::Fatal)?;
            match self.output.recv_timeout(Duration::from_millis(55)) {
                Ok(Ok(Reply::Error { message })) => {
                    return Err(ExchangeError::Fatal(anyhow::anyhow!(
                        "本机推理失败 · {message}"
                    )));
                }
                Ok(Ok(other)) => return Ok(other),
                Ok(Err(err)) => {
                    return Err(match err {
                        IoFailure::TransportDead(e) => ExchangeError::TransportDead(e),
                        IoFailure::Fatal(e) => ExchangeError::Fatal(e),
                    });
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(ExchangeError::TransportDead(anyhow::anyhow!(
                        "本机推理已中断"
                    )));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if start.elapsed() >= Duration::from_secs(600) {
                        return Err(ExchangeError::Fatal(anyhow::anyhow!(
                            "推理批次超时，请缩短分段或使用较小的模型"
                        )));
                    }
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Only our dedicated child is terminated; an unresponsive batch cannot
        // hold the next request or the desktop event loop.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
type SpawnBuilder =
    dyn Fn(&Model, usize, crate::Backend, Option<&Path>) -> Result<Command> + Send + Sync;

#[cfg(test)]
struct TestSpawn {
    program: PathBuf,
    builder: Arc<SpawnBuilder>,
}

pub struct Local {
    worker: Option<Worker>,
    meta: Option<ActiveMeta>,
    root: Option<PathBuf>,
    threads: usize,
    backend: crate::Backend,
    idle_timeout: Duration,
    cache_scope: Option<PathBuf>,
    full_recompute: bool,
    pool: Arc<WarmPool>,
    #[cfg(test)]
    test_spawn: Option<TestSpawn>,
}

impl Local {
    pub fn new(threads: usize, backend: crate::Backend) -> Self {
        Self {
            worker: None,
            meta: None,
            root: None,
            threads: threads.clamp(1, 64),
            backend,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            cache_scope: None,
            full_recompute: false,
            pool: Arc::clone(&DEFAULT_POOL),
            #[cfg(test)]
            test_spawn: None,
        }
    }

    pub fn set_root(&mut self, root: &Path) {
        self.root = Some(root.to_owned());
    }

    pub fn set_idle_timeout(&mut self, timeout: Duration) {
        self.idle_timeout = timeout;
    }

    pub fn set_cache_scope(&mut self, scope: Option<PathBuf>) {
        self.cache_scope = scope.map(|p| normalize_path(&p));
    }

    fn resolve_program(&self) -> Result<PathBuf> {
        #[cfg(test)]
        if let Some(spawn) = &self.test_spawn {
            return Ok(spawn.program.clone());
        }
        program()
    }

    fn open_worker(&self, prog: &Path, model: &Model) -> Result<Worker> {
        #[cfg(test)]
        if let Some(spawn) = &self.test_spawn {
            let cmd = (spawn.builder)(model, self.threads, self.backend, self.root.as_deref())?;
            return Worker::open_command(model, cmd, self.backend);
        }
        Worker::open_at(
            prog,
            model,
            self.threads,
            self.backend,
            self.root.as_deref(),
        )
    }

    fn drop_active(&mut self) {
        self.meta = None;
        self.worker.take();
    }

    fn park_active(&mut self) {
        let (Some(worker), Some(meta)) = (self.worker.take(), self.meta.take()) else {
            return;
        };
        if self.full_recompute
            || self.idle_timeout.is_zero()
            || std::thread::panicking()
            || !has_memory_headroom(worker.model_bytes)
        {
            drop(worker);
            self.pool.clear();
            return;
        }
        self.pool
            .park(meta.key, meta.stamp, worker, self.idle_timeout);
    }

    fn spawn_fresh(
        &mut self,
        key: SlotKey,
        stamp: ModelStamp,
        model: &Model,
        check: &Check<'_>,
    ) -> Result<String> {
        self.drop_active();
        // 单模型保活约束：启动新进程前先清理空闲热槽。
        self.pool.clear();
        check()?;
        let mut worker = self.open_worker(&key.program, model)?;
        let handshake = worker
            .receive_checked(check)
            .map_err(ExchangeError::into_error)?
            .into_handshake(
                self.backend,
                &model.id,
                &model.precision,
                Some(&model.fingerprint()),
                self.backend.specialized_gpu(),
            )
            .map_err(|error| match error {
                HandshakeError::UnexpectedEvent => {
                    anyhow::anyhow!("推理程序没有完成初始化，请确认使用同一版本的程序和推理组件")
                }
                HandshakeError::Profile => anyhow::anyhow!("Vulkan 设备信息无效"),
                HandshakeError::Protocol | HandshakeError::Engine | HandshakeError::Fingerprint => {
                    anyhow::anyhow!("推理程序、后端或模型清单版本不匹配，请检查安装目录")
                }
            })?;
        let engine = handshake.engine.clone();
        worker.gpu_profile = handshake.gpu_profile;
        worker.engine = handshake.engine;
        self.meta = Some(ActiveMeta {
            key,
            stamp,
            model: model.clone(),
            reused_unverified: false,
        });
        self.worker = Some(worker);
        Ok(engine)
    }

    fn request(
        &mut self,
        buf: Vec<u8>,
        expected: usize,
        format: ReplyFormat,
        check: &Check<'_>,
    ) -> Result<Vec<Prediction>> {
        let can_retry = self.meta.as_ref().is_some_and(|m| m.reused_unverified);
        let retry_buf = can_retry.then(|| buf.clone());
        let first = {
            let worker = self.worker.as_ref().context("尚未加载模型")?;
            worker.exchange_checked(buf, expected, format, check)
        };
        match first {
            Ok(rows) => {
                if let Some(meta) = self.meta.as_mut() {
                    meta.reused_unverified = false;
                }
                Ok(rows)
            }
            Err(ExchangeError::TransportDead(_)) if can_retry && check().is_ok() => {
                // 热槽子进程在活性探测后意外退出：仅对未验证首请求重建一次并核验身份一致性。
                let Some(meta) = self.meta.take() else {
                    self.discard();
                    bail!("本机推理已中断");
                };
                let (old_engine, old_profile) = match self.worker.take() {
                    Some(worker) => (worker.engine.clone(), worker.gpu_profile.clone()),
                    None => {
                        self.discard();
                        bail!("本机推理已中断");
                    }
                };
                let new_engine = match self.spawn_fresh(meta.key, meta.stamp, &meta.model, check) {
                    Ok(engine) => engine,
                    Err(err) => {
                        self.discard();
                        return Err(err);
                    }
                };
                let new_profile = self.worker.as_ref().and_then(|w| w.gpu_profile.clone());
                if new_engine != old_engine || new_profile != old_profile {
                    self.discard();
                    bail!("推理引擎或设备状态在重建后发生变化，已中止本次请求以避免混用缓存");
                }
                let retry_buf = retry_buf.context("缺少待重发请求")?;
                let worker = self.worker.as_ref().context("尚未加载模型")?;
                worker
                    .exchange_checked(retry_buf, expected, format, check)
                    .map_err(ExchangeError::into_error)
                    .inspect_err(|_| self.discard())
            }
            Err(err) => {
                self.discard();
                Err(err.into_error())
            }
        }
    }

    // At most two requests are outstanding, both for this same worker and
    // reply format. Only a verified session can have a second request in flight.
    fn series(
        &mut self,
        groups: &mut dyn Iterator<Item = BatchGroup>,
        accept: &mut dyn FnMut(Vec<Prediction>) -> Result<()>,
        check: &Check<'_>,
    ) -> Result<()> {
        let format = self.worker.as_ref().context("尚未加载模型")?.group_format;
        let mut pending = None;
        for group in groups {
            check()?;
            if self.meta.as_ref().is_some_and(|m| m.reused_unverified) {
                // request() can retry a dead warm worker exactly once,
                // validating engine and GPU profile before returning.
                accept(self.predict_group(group, check)?)?;
                continue;
            }
            ensure!(
                group.valid() && group.batches.len() <= self.group_size(),
                "无效的推理批次组"
            );
            let expected = group.batches.iter().map(|b| b.items.len()).sum();
            let request = Request::for_group(group, format);
            let worker = self.worker.as_ref().context("尚未加载模型")?;
            if let Some(buf) = encode_request(&request)? {
                worker
                    .send_checked(buf, check)
                    .map_err(ExchangeError::into_error)?;
                if let Some(n) = pending.replace(expected) {
                    accept(
                        worker
                            .receive_batch(n, format, check)
                            .map_err(ExchangeError::into_error)?,
                    )?;
                }
            } else {
                // Drain before switching from compact vectors to plain replies.
                if let Some(n) = pending.take() {
                    accept(
                        worker
                            .receive_batch(n, format, check)
                            .map_err(ExchangeError::into_error)?,
                    )?;
                }
                let mut rows = Vec::with_capacity(expected);
                for batch in request.into_group().batches {
                    rows.extend(self.single(batch, check)?);
                }
                accept(rows)?;
            }
        }
        if let Some(n) = pending {
            let worker = self.worker.as_ref().context("尚未加载模型")?;
            accept(
                worker
                    .receive_batch(n, format, check)
                    .map_err(ExchangeError::into_error)?,
            )?;
        }
        check()
    }

    fn single(&mut self, batch: Batch, check: &Check<'_>) -> Result<Vec<Prediction>> {
        let expected = batch.items.len();
        let buf =
            encode_request(&Request::Single(batch))?.context("输入批次过大，请减少分段长度")?;
        self.request(buf, expected, ReplyFormat::Predictions, check)
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if self.full_recompute {
            self.discard();
        } else if std::thread::panicking() {
            self.drop_active();
        } else {
            self.park_active();
        }
    }
}

impl Runtime for Local {
    fn cache_namespace(&self, requested: crate::Backend) -> Result<String> {
        ensure!(
            self.backend == requested,
            "推理进程配置与分析计划的引擎不一致"
        );
        Ok(self.backend.cache_namespace())
    }

    fn gpu_profile(&self) -> Option<&str> {
        self.worker.as_ref()?.gpu_profile.as_deref()
    }

    fn start(&mut self, model: &Model, check: &Check<'_>) -> Result<String> {
        if let Err(err) = check() {
            self.discard();
            return Err(err);
        }
        let prog = self.resolve_program()?;
        let key = SlotKey::new(
            prog.clone(),
            self.root.as_deref(),
            self.cache_scope.as_deref(),
            model,
            self.backend,
            self.threads,
        );
        let stamp = ModelStamp::capture(&prog, self.root.as_deref(), model);
        if !self.full_recompute
            && let Some(meta) = self.meta.as_ref()
            && meta.key == key
            && meta.stamp == stamp
            && let Some(worker) = self.worker.as_mut()
            && has_memory_headroom(worker.model_bytes)
            && worker.is_alive()
        {
            return Ok(worker.engine.clone());
        }
        self.drop_active();
        if self.full_recompute || self.idle_timeout.is_zero() || !has_memory_headroom(model.bytes())
        {
            self.pool.clear();
            return self.spawn_fresh(key, stamp, model, check);
        }
        if let Some(worker) = self.pool.take(&key, &stamp) {
            let engine = worker.engine.clone();
            self.meta = Some(ActiveMeta {
                key,
                stamp,
                model: model.clone(),
                reused_unverified: true,
            });
            self.worker = Some(worker);
            return Ok(engine);
        }
        self.spawn_fresh(key, stamp, model, check)
    }

    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>> {
        check()?;
        ensure!((1..=MAX_BATCH).contains(&items.len()), "无效的推理批次大小");
        self.single(
            Batch {
                items: items.to_vec(),
            },
            check,
        )
    }

    fn group_size(&self) -> usize {
        self.backend.group_capacity(self.threads)
    }

    fn predict_group(&mut self, group: BatchGroup, check: &Check<'_>) -> Result<Vec<Prediction>> {
        check()?;
        ensure!(
            group.valid() && group.batches.len() <= self.group_size(),
            "无效的推理批次组"
        );
        let format = self.worker.as_ref().context("尚未加载模型")?.group_format;
        let expected = group.batches.iter().map(|b| b.items.len()).sum();
        let request = Request::for_group(group, format);
        if let Some(buf) = encode_request(&request)? {
            return self.request(buf, expected, format, check);
        }
        // Split only on existing boundaries, preserving every cache key.
        // The fallback uses plain replies even for an embedding model.
        let mut output = Vec::with_capacity(expected);
        for batch in request.into_group().batches {
            check()?;
            output.extend(self.single(batch, check)?);
        }
        Ok(output)
    }

    fn predict_series(
        &mut self,
        groups: &mut dyn Iterator<Item = BatchGroup>,
        accept: &mut dyn FnMut(Vec<Prediction>) -> Result<()>,
        check: &Check<'_>,
    ) -> Result<()> {
        self.series(groups, accept, check)
            .inspect_err(|_| self.discard())
    }
    fn finish(&mut self) {
        self.park_active();
    }

    fn discard(&mut self) {
        self.drop_active();
        self.pool.clear();
    }

    fn configure_session(&mut self, cache_scope: Option<&Path>, full_recompute: bool) {
        self.cache_scope = cache_scope.map(normalize_path);
        self.full_recompute = full_recompute;
        if full_recompute {
            self.discard();
        } else {
            self.pool.evict_other_scope(self.cache_scope.as_deref());
        }
    }
}

#[cfg(test)]
mod tests;
