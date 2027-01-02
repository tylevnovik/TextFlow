//! Single-use exports and a bounded, reusable interactive speech worker. Closing an overlay or cancelling a
//! run kills the worker even while it is in a native synthesis call.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{Condvar, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use textflow_models::{SPEECH_ID, model};
use textflow_neural::speech::*;
pub use textflow_neural::speech::{
    MAX_PCM, MAX_TEXT, RATE, Request, SpeechBackend, SpeechMeta, Voice, kokoro_kernel,
    kokoro_vocoder_w8a8,
};

pub fn model_id(voice: Voice) -> &'static str {
    if voice.legacy() {
        SPEECH_ID
    } else if voice.original() {
        textflow_models::KOKORO_V1_ID
    } else {
        textflow_models::KOKORO_ID
    }
}
pub fn speaker(voice: Voice) -> Result<&'static str> {
    let index = voice.kokoro_index().context("未指定 Kokoro 音色")?;
    model(model_id(voice))?
        .labels
        .get(index)
        .map(String::as_str)
        .context("未注册的 Kokoro 音色")
}
pub fn fingerprint_for(voice: Voice) -> Result<String> {
    Ok(model(model_id(voice))?.fingerprint())
}
pub fn fingerprint() -> Result<String> {
    fingerprint_for(Voice::Lvdou)
}

fn receive(
    voice: Voice,
    live: bool,
    expect_meta: bool,
    mut stream: impl Read,
    mut emit: impl FnMut(Vec<u8>) -> Result<()>,
) -> Result<SpeechMeta> {
    let mut id = [0u8; 64];
    stream.read_exact(&mut id)?;
    ensure!(
        id == fingerprint_for(voice)?.as_bytes(),
        "语音模型指纹不一致"
    );
    let mut total = 0usize;
    loop {
        let mut size = [0; 4];
        stream.read_exact(&mut size)?;
        let len = u32::from_le_bytes(size) as usize;
        if len == 0 {
            break;
        }
        ensure!(
            len.is_multiple_of(2) && len <= MAX_FRAME && total + len <= MAX_PCM,
            "语音帧长度异常"
        );
        let mut buf = vec![0; len];
        stream.read_exact(&mut buf)?;
        emit(buf)?;
        total += len;
    }
    let meta = if expect_meta {
        let mut size = [0; 4];
        stream.read_exact(&mut size)?;
        let len = u32::from_le_bytes(size) as usize;
        ensure!((1..=8192).contains(&len), "语音元数据长度异常");
        let mut buf = vec![0; len];
        stream.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).context("语音元数据格式异常")?
    } else {
        SpeechMeta::default()
    };
    ensure!(
        total > 0 && (live || stream.read(&mut [0])? == 0),
        "语音输出为空或未正常结束"
    );
    Ok(meta)
}

pub fn synthesize(
    req: Request,
    root: Option<&Path>,
    check: impl Fn() -> Result<()>,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<SpeechMeta> {
    check()?;
    ensure!(
        req.valid(),
        "请输入 1 至 65536 字节的有效文本，语速为 0.5 至 2 倍"
    );
    ensure!(
        !(req.voice.legacy() && req.backend == SpeechBackend::SpecializedGpu),
        "绿豆 TTS 仅支持 CPU，Vulkan GPU 加速适用于 Kokoro 1.1 和 Kokoro 1.0"
    );
    let live = !req.voice.legacy();
    let key = if live {
        Some(Identity::read(root, req.voice, req.backend)?)
    } else {
        None
    };
    let worker = if live { take_idle(&key) } else { None };
    let mut worker = if let Some(mut p) = worker {
        if p.child.try_wait()?.is_none() {
            p
        } else {
            spawn(root, key)?
        }
    } else {
        spawn(root, key)?
    };
    let mut input = worker.child.stdin.take().unwrap();
    let mut output = worker.child.stdout.take().unwrap();
    let voice = req.voice;
    let (send, rx) = mpsc::sync_channel(4);
    let reader = std::thread::spawn(move || -> Result<_> {
        let bytes = serde_json::to_vec(&req)?;
        if live {
            input.write_all(&(bytes.len() as u32).to_le_bytes())?;
        }
        input.write_all(&bytes)?;
        input.flush()?;
        let input = live.then_some(input);
        let meta = receive(voice, live, true, &mut output, |bytes| {
            send.send(bytes).context("停止接收语音")
        })?;
        Ok((input, output, meta))
    });
    let result = (|| {
        let mut last = Instant::now();
        loop {
            check()?;
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(bytes) => {
                    emit(&bytes)?;
                    last = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Timeout) if last.elapsed().as_secs() < 60 => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => bail!("语音推理等待超时"),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    })();
    drop(rx);
    if result.is_err() {
        let _ = worker.child.kill();
    }
    let read = reader.join();
    result?;
    let response = read.map_err(|_| anyhow::anyhow!("语音接收线程中止"))?;
    if !live || response.is_err() {
        if response.is_err() {
            let _ = worker.child.kill();
        }
        let status = worker.child.wait()?;
        let message = worker
            .diagnostics
            .take()
            .unwrap()
            .join()
            .unwrap_or_default();
        ensure!(
            status.success(),
            "{} 未完成合成。{}",
            model(model_id(voice))?.name,
            message.trim()
        );
    }
    let (input, output, meta) = response?;
    check()?;
    if live {
        worker.child.stdin = input;
        worker.child.stdout = Some(output);
        worker.since = Instant::now();
        park_idle(worker);
    }
    Ok(meta)
}

const TTL: Duration = Duration::from_secs(35);

#[derive(Default)]
struct IdleSlot {
    worker: Option<Worker>,
}

struct IdlePool {
    slot: Mutex<IdleSlot>,
    wake: Condvar,
}

fn idle_pool() -> &'static IdlePool {
    static POOL: OnceLock<IdlePool> = OnceLock::new();
    POOL.get_or_init(|| IdlePool {
        slot: Mutex::new(IdleSlot::default()),
        wake: Condvar::new(),
    })
}

fn ensure_reaper() {
    static REAPER: OnceLock<()> = OnceLock::new();
    REAPER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("textflow-speech-reaper".into())
            .spawn(|| {
                let pool = idle_pool();
                let mut guard = pool.slot.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let wait = guard
                        .worker
                        .as_ref()
                        .map(|w| TTL.saturating_sub(w.since.elapsed()));
                    match wait {
                        None => {
                            guard = pool.wake.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        Some(d) if d.is_zero() => {
                            let stale = guard.worker.take();
                            drop(guard);
                            drop(stale);
                            guard = pool.slot.lock().unwrap_or_else(|e| e.into_inner());
                        }
                        Some(d) => {
                            let (next, _) = pool
                                .wake
                                .wait_timeout(guard, d)
                                .unwrap_or_else(|e| e.into_inner());
                            guard = next;
                        }
                    }
                }
            });
    });
}

fn take_idle(key: &Option<Identity>) -> Option<Worker> {
    let mut guard = idle_pool().slot.lock().unwrap_or_else(|e| e.into_inner());
    let matched = guard
        .worker
        .as_ref()
        .is_some_and(|w| w.key == *key && w.since.elapsed() < TTL);
    if matched {
        guard.worker.take()
    } else {
        let old = guard.worker.take();
        drop(guard);
        drop(old);
        None
    }
}

fn park_idle(worker: Worker) {
    ensure_reaper();
    let pool = idle_pool();
    let old = {
        let mut guard = pool.slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.worker.replace(worker)
    };
    pool.wake.notify_one();
    drop(old);
}

/// Immediately stop and release any parked Kokoro speech worker.
pub fn release_warm_worker() {
    let old = idle_pool()
        .slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .worker
        .take();
    idle_pool().wake.notify_one();
    drop(old);
}
#[derive(PartialEq)]
struct Identity {
    id: &'static str,
    backend: SpeechBackend,
    root: std::path::PathBuf,
    source: std::path::PathBuf,
    files: Vec<Option<(u64, std::time::SystemTime)>>,
}
impl Identity {
    fn read(root: Option<&Path>, voice: Voice, backend: SpeechBackend) -> Result<Self> {
        let id = model_id(voice);
        let root = match root {
            Some(p) => p.to_owned(),
            None => textflow_models::default_root()?,
        };
        let source = textflow_models::ModelStore::new(&root).path(id)?;
        let files = model(id)?
            .files
            .iter()
            .map(|f| f.name.as_str())
            .chain(["textflow-model.json"])
            .map(|name| {
                let meta = source.join(name).symlink_metadata().ok()?;
                Some((meta.len(), meta.modified().ok()?))
            })
            .collect();
        Ok(Self {
            id,
            backend,
            root,
            source,
            files,
        })
    }
}
struct Worker {
    child: std::process::Child,
    key: Option<Identity>,
    since: Instant,
    diagnostics: Option<std::thread::JoinHandle<String>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn spawn(root: Option<&Path>, key: Option<Identity>) -> Result<Worker> {
    let live = key.is_some();
    let mut cmd = Command::new(super::runtime::program()?);
    cmd.arg(if live {
        "--speech-live-v1"
    } else {
        "--speech-v1"
    })
    .arg("--speech-meta")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    if let Some(path) = root {
        cmd.env("TEXTFLOW_MODEL_DIR", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().context("无法启动语音推理")?;
    let errors = child.stderr.take().unwrap();
    // Drain diagnostics independently so a full stderr pipe cannot stall exit.
    let diagnostics = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut errors = errors;
        let mut used = 0;
        while let Ok(n) = errors.read(&mut buf[used..]) {
            if n == 0 {
                break;
            }
            used += n;
        }
        let _ = std::io::copy(&mut errors, &mut std::io::sink());
        String::from_utf8_lossy(&buf[..used]).into_owned()
    });
    Ok(Worker {
        child,
        key,
        since: Instant::now(),
        diagnostics: Some(diagnostics),
    })
}
#[test]
fn rejects_truncated_or_invalid_audio() -> Result<()> {
    let id = fingerprint()?;
    for size in [0, 3, 4, u32::MAX] {
        let mut data = id.clone().into_bytes();
        data.extend(size.to_le_bytes());
        assert!(receive(Voice::Lvdou, false, false, &data[..], |_| Ok(())).is_err());
    }
    Ok(())
}

#[test]
fn legacy_speech_stays_neutral() {
    let legacy = r#"{"text":"继续","speed":1.0}"#;
    let req: Request = serde_json::from_str(legacy).unwrap();
    assert!(req.valid() && !req.narration);
    assert_eq!(serde_json::to_string(&req).unwrap(), legacy);
    assert!(
        serde_json::from_str::<Request>(r#"{"text":"继续","speed":1,"narration":"yes"}"#).is_err()
    );
    let gpu = Request {
        text: "继续".into(),
        speed: 1.0,
        voice: Voice::KokoroFemale,
        narration: false,
        backend: SpeechBackend::SpecializedGpu,
    };
    let json = serde_json::to_string(&gpu).unwrap();
    assert!(json.contains("\"backend\":\"specialized_gpu\""));
    let parsed: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.backend, SpeechBackend::SpecializedGpu);
    assert_eq!(
        SpeechBackend::parse("vulkan"),
        Some(SpeechBackend::SpecializedGpu)
    );
    assert_eq!(SpeechBackend::parse("cpu"), Some(SpeechBackend::Cpu));
    assert_eq!(SpeechBackend::parse("invalid"), None);
}

#[test]
fn speech_voice_ids_follow_catalog_order() -> Result<()> {
    for (index, label) in model(textflow_models::KOKORO_V1_ID)?
        .labels
        .iter()
        .enumerate()
    {
        let key = format!("kokoro_v1_{label}");
        let voice = Voice::parse(&key).unwrap();
        assert!(voice.original());
        assert_eq!(voice.name(), key);
        assert_eq!(voice.kokoro_index(), Some(index));
        assert_eq!(speaker(voice)?, label);
        assert_eq!(voice.british(), label.starts_with('b'));
        assert_eq!(voice.english(), !label.starts_with('z'));
        assert_eq!(
            serde_json::from_value::<Voice>(serde_json::json!(voice))?,
            voice
        );
    }
    assert!(Voice::parse("kokoro_v1_am_missing").is_none());
    assert_ne!(
        fingerprint_for(Voice::KokoroMichael)?,
        fingerprint_for(Voice::parse("kokoro_v1_am_michael").unwrap())?
    );
    Ok(())
}

#[test]
fn release_warm_worker_is_idempotent_and_safe() {
    ensure_reaper();
    release_warm_worker();
    release_warm_worker();
    assert!(idle_pool().slot.lock().unwrap().worker.is_none());
}
