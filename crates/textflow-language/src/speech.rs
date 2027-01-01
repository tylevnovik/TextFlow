//! A bounded, single-use speech worker. Closing an overlay or cancelling a
//! run kills the worker even while it is in a native synthesis call.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use textflow_models::{SPEECH_ID, model};
use textflow_neural::speech::*;
pub use textflow_neural::speech::{MAX_PCM, MAX_TEXT, RATE, Request};

pub fn fingerprint() -> Result<String> {
    Ok(model(SPEECH_ID)?.fingerprint())
}

fn receive(mut stream: impl Read, mut emit: impl FnMut(Vec<u8>) -> Result<()>) -> Result<()> {
    let mut id = [0u8; 64];
    stream.read_exact(&mut id)?;
    ensure!(id == fingerprint()?.as_bytes(), "语音模型指纹不一致");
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
    ensure!(
        total > 0 && stream.read(&mut [0])? == 0,
        "语音输出为空或未正常结束"
    );
    Ok(())
}

pub fn synthesize(
    req: Request,
    root: Option<&Path>,
    check: impl Fn() -> Result<()>,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    check()?;
    ensure!(
        req.valid(),
        "请输入 1 至 65536 字节的有效文本，语速为 0.5 至 2 倍"
    );
    let mut cmd = Command::new(super::runtime::program()?);
    cmd.arg("--speech-v1")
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
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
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
    let (send, rx) = mpsc::sync_channel(2);
    let reader = std::thread::spawn(move || -> Result<()> {
        serde_json::to_writer(&mut input, &req)?;
        drop(input);
        receive(output, |bytes| send.send(bytes).context("停止接收语音"))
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
        let _ = child.kill();
    }
    let read = reader.join();
    let status = child.wait()?;
    let msg = diagnostics.join().unwrap_or_default();
    result?;
    ensure!(status.success(), "绿豆 TTS 未完成合成。{}", msg.trim());
    read.map_err(|_| anyhow::anyhow!("语音接收线程中止"))??;
    check()
}
#[test]
fn rejects_truncated_or_invalid_audio() -> Result<()> {
    let id = fingerprint()?;
    for size in [0, 3, 4, u32::MAX] {
        let mut data = id.clone().into_bytes();
        data.extend(size.to_le_bytes());
        assert!(receive(&data[..], |_| Ok(())).is_err());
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
}
