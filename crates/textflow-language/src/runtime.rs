//! A single isolated inference session, started on first demand and replaced between
//! models. Executable and model paths never come from a project or request.
use crate::Check;
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
use textflow_models::Model;
use textflow_neural::{Batch, FRAME_BYTES, Input, MAX_BATCH, PROTOCOL, Prediction, Reply};

pub trait Runtime {
    fn start(&mut self, model: &Model, check: &Check<'_>) -> Result<String>;
    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>>;
    fn finish(&mut self);
}

struct Worker {
    child: Child,
    input: SyncSender<Vec<u8>>,
    output: Receiver<Result<Reply>>,
}

fn read_reply(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> Result<Reply> {
    buf.clear();
    let n = Read::by_ref(reader)
        .take(FRAME_BYTES as u64 + 1)
        .read_until(b'\n', buf)
        .context("读取本机推理结果失败")?;
    ensure!(n > 0, "推理程序提前结束，请检查模型及可用内存");
    ensure!(
        buf.last() == Some(&b'\n') || n <= FRAME_BYTES,
        "推理结果超出传输上限"
    );
    ensure!(buf.last() == Some(&b'\n'), "推理结果不完整，缺少帧结束符");
    serde_json::from_slice(buf).context("无法解析本机推理结果")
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
            child,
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
}
impl Runtime for Local {
    fn start(&mut self, model: &Model, check: &Check<'_>) -> Result<String> {
        self.finish();
        check()?;
        let worker = Worker::open(model, self.threads, self.backend, self.root.as_deref())?;
        let Reply::Ready {
            protocol,
            engine,
            fingerprint,
        } = worker.receive(check)?
        else {
            bail!("推理程序没有完成初始化");
        };
        ensure!(
            protocol == PROTOCOL
                && fingerprint == model.fingerprint()
                && self.backend.accepts(&engine),
            "推理程序、后端或模型清单版本不匹配，请检查安装目录"
        );
        self.worker = Some(worker);
        Ok(engine)
    }
    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>> {
        check()?;
        ensure!((1..=MAX_BATCH).contains(&items.len()), "无效的推理批次大小");
        let worker = self.worker.as_mut().context("尚未加载模型")?;
        let mut buf = serde_json::to_vec(&Batch {
            items: items.to_vec(),
        })?;
        ensure!(buf.len() <= FRAME_BYTES, "输入批次过大，请减少分段长度");
        buf.push(b'\n');
        worker
            .input
            .try_send(buf)
            .map_err(|_| anyhow::anyhow!("推理程序未就绪或已停止"))?;
        let reply = worker.receive(check).inspect_err(|_| self.finish())?;
        let Reply::Predictions { rows } = reply else {
            bail!("推理程序回复类型错误")
        };
        ensure!(rows.len() == items.len(), "推理结果条数不符");
        Ok(rows)
    }
    fn finish(&mut self) {
        self.worker.take();
    }
}

#[test]
fn broken_replies_have_distinct_errors() {
    let mut buffer = Vec::new();
    for (input, reason) in [
        ("", "提前结束"),
        ("{}", "缺少帧结束符"),
        ("oops\n", "无法解析"),
    ] {
        let err = read_reply(&mut input.as_bytes(), &mut buffer).unwrap_err();
        assert!(err.to_string().contains(reason), "{err:?}");
    }
}

impl crate::Backend {
    fn accepts(self, engine: &str) -> bool {
        engine
            .split_once('/')
            .is_some_and(|(name, version)| name == self.name() && !version.trim().is_empty())
    }
}

#[test]
fn handshake_rejects_silent_backend_changes() {
    use crate::Backend;
    assert!(Backend::Rten.accepts("rten/0.28.0"));
    assert!(Backend::Directml.accepts("directml/1.15.4+ort/1.24.4"));
    assert!(!Backend::Ort.accepts("directml/1.15.4+ort/1.24.4"));
    assert!(!Backend::Directml.accepts("ort/1.24.4"));
    assert!(!Backend::Rten.accepts("rten/"));
}
