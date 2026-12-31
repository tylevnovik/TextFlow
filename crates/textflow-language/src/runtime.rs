//! A single isolated inference session, started on first demand and replaced between
//! models. Executable and model paths never come from a project or request.
use crate::Check;
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use textflow_models::Model;
use textflow_neural::{
    Batch, BatchGroup, HandshakeError, Input, MAX_BATCH, MAX_GROUP_BATCHES, Prediction, Reply,
    ReplyFormat, Request, frame,
};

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
    fn finish(&mut self);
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

struct Worker {
    child: Child,
    _registration: Registration,
    group_format: ReplyFormat,
    gpu_profile: Option<String>,
    input: SyncSender<Vec<u8>>,
    output: Receiver<Result<Reply>>,
}

fn read_reply(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> Result<Reply> {
    let payload = match frame::read(reader, buf) {
        Ok(Some(payload)) => payload,
        Ok(None) => bail!("推理程序提前结束，请检查模型及可用内存"),
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => bail!("推理结果超出传输上限"),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            bail!("推理结果不完整，缺少帧结束符")
        }
        Err(error) => return Err(error).context("读取本机推理结果失败"),
    };
    serde_json::from_slice(payload).context("无法解析本机推理结果")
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

fn program() -> Result<PathBuf> {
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
    fn open(
        model: &Model,
        threads: usize,
        backend: crate::Backend,
        root: Option<&std::path::Path>,
    ) -> Result<Self> {
        let mut cmd = Command::new(program()?);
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
        .env("TOKENIZERS_PARALLELISM", "false")
        .stdin(Stdio::piped())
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
        let (input, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        let (tx, output) = mpsc::sync_channel(1);
        let worker = Self {
            _registration: Registration::new(child.id()),
            gpu_profile: None,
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
        // A worker can stall before reading a large batch. Keep both directions
        // off the coordinator so its cancellation and timeout cover pipe writes.
        std::thread::Builder::new()
            .name("model-io".into())
            .spawn(move || {
                let mut buf = Vec::new();
                loop {
                    let result = read_reply(&mut stdout, &mut buf);
                    let ended = result.is_err();
                    if tx.send(result).is_err() || ended {
                        break;
                    }
                    let Ok(request) = requests.recv() else { break };
                    if let Err(error) = stdin.write_all(&request).and_then(|_| stdin.flush()) {
                        let _ = tx.send(Err(error).context("发送本机推理请求失败"));
                        break;
                    }
                }
            })?;
        Ok(worker)
    }

    fn exchange(
        &self,
        buf: Vec<u8>,
        expected: usize,
        format: ReplyFormat,
        check: &Check<'_>,
    ) -> Result<Vec<Prediction>> {
        check()?;
        self.input
            .try_send(buf)
            .map_err(|_| anyhow::anyhow!("推理程序未就绪或已停止"))?;
        let rows = format
            .decode(self.receive(check)?)
            .map_err(anyhow::Error::msg)?;
        ensure!(rows.len() == expected, "推理结果条数不符");
        Ok(rows)
    }

    fn receive(&self, check: &Check<'_>) -> Result<Reply> {
        let start = Instant::now();
        loop {
            check()?;
            match self.output.recv_timeout(Duration::from_millis(55)) {
                Ok(reply) => {
                    return match reply? {
                        Reply::Error { message } => bail!("本机推理失败 · {message}"),
                        other => Ok(other),
                    };
                }
                Err(RecvTimeoutError::Disconnected) => bail!("本机推理已中断"),
                Err(RecvTimeoutError::Timeout) => ensure!(
                    start.elapsed() < Duration::from_secs(600),
                    "推理批次超时，请缩短分段或使用较小的模型"
                ),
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

pub struct Local {
    worker: Option<Worker>,
    root: Option<PathBuf>,
    threads: usize,
    backend: crate::Backend,
}
impl Local {
    pub fn new(threads: usize, backend: crate::Backend) -> Self {
        Self {
            worker: None,
            root: None,
            threads: threads.clamp(1, 64),
            backend,
        }
    }
    pub fn set_root(&mut self, root: &std::path::Path) {
        self.root = Some(root.to_owned());
    }

    fn request(
        &mut self,
        buf: Vec<u8>,
        expected: usize,
        format: ReplyFormat,
        check: &Check<'_>,
    ) -> Result<Vec<Prediction>> {
        let worker = self.worker.as_ref().context("尚未加载模型")?;
        // Once a request has been attempted, an interrupted or malformed
        // exchange makes this process unsuitable for further requests.
        worker
            .exchange(buf, expected, format, check)
            .inspect_err(|_| self.finish())
    }

    fn single(&mut self, batch: Batch, check: &Check<'_>) -> Result<Vec<Prediction>> {
        let expected = batch.items.len();
        let buf =
            encode_request(&Request::Single(batch))?.context("输入批次过大，请减少分段长度")?;
        self.request(buf, expected, ReplyFormat::Predictions, check)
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
        self.finish();
        check()?;
        let mut worker = Worker::open(model, self.threads, self.backend, self.root.as_deref())?;
        let handshake = worker
            .receive(check)?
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
        worker.gpu_profile = handshake.gpu_profile;
        self.worker = Some(worker);
        Ok(handshake.engine)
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
        if self.backend.grouped() {
            self.threads.min(MAX_GROUP_BATCHES)
        } else {
            1
        }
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
    fn finish(&mut self) {
        self.worker.take();
    }
}

#[cfg(test)]
mod tests;
