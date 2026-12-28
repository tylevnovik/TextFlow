use super::{
    Options,
    corpus::{self, Corpus},
    protocol,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    env, fs,
    io::BufReader,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

// Keep the timer outside the blocking protocol reader. A hung worker is
// terminated even if it has stopped reading stdin or closed only one pipe.
fn supervise(mut child: Child, rx: Receiver<()>) -> Result<ExitStatus> {
    loop {
        match rx.recv_timeout(Duration::from_secs(180)) {
            Ok(()) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Worker did not respond within 180 s");
            }
        }
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(code) = child.try_wait()? {
            return Ok(code);
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("Worker did not exit after EOF")
}

fn command(options: &Options) -> Result<Command> {
    let path = std::path::absolute(&options.worker)?;
    ensure!(
        path.is_file(),
        "Missing worker executable {}",
        path.display()
    );
    let models = std::path::absolute(&options.model_dir)?;
    ensure!(
        models.is_dir(),
        "Missing model library {}",
        models.display()
    );
    let mut cmd = Command::new(path);
    for (name, _) in env::vars_os() {
        let key = name.to_string_lossy().to_ascii_uppercase();
        if ["TEXTFLOW_", "ORT_", "RAYON_", "RTEN_"]
            .iter()
            .any(|p| key.starts_with(p))
        {
            cmd.env_remove(name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let root =
            std::path::PathBuf::from(env::var_os("SystemRoot").context("SystemRoot missing")?);
        cmd.env("PATH", env::join_paths([root.join("System32"), root])?)
            .creation_flags(0x0800_0000);
    }
    if options.backend.specialized_gpu()
        && env::var("TEXTFLOW_GPU_FORCE_TILED").as_deref() == Ok("1")
    {
        cmd.env("TEXTFLOW_GPU_FORCE_TILED", "1");
    }
    let threads = options.threads.to_string();
    cmd.args([
        "--model",
        &options.model.id,
        "--backend",
        options.backend.name(),
        "--threads",
        &threads,
    ])
    .env("TEXTFLOW_MODEL_DIR", models)
    .env("RTEN_NUM_THREADS", &threads)
    .env("RAYON_NUM_THREADS", &threads)
    .env("TOKENIZERS_PARALLELISM", "false")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::inherit());
    Ok(cmd)
}

pub(super) fn measure(options: &Options, corpus: &Corpus) -> Result<Value> {
    let mut cmd = command(options)?;
    let start = Instant::now();
    let mut child = cmd.spawn().context("Could not start textflow-infer")?;
    let input = BufReader::new(child.stdout.take().context("Missing worker stdout")?);
    let output = child.stdin.take().context("Missing worker stdin")?;
    let (tx, rx) = mpsc::channel();
    let guard = thread::spawn(move || supervise(child, rx));
    let result = protocol::run(options, corpus, start, input, output, || {
        let _ = tx.send(());
    });
    drop(tx);
    let status = guard
        .join()
        .map_err(|_| anyhow::anyhow!("Worker supervisor failed"))??;
    let mut report = result?;
    ensure!(status.success(), "Worker failed with {status}");
    let receipt = options
        .model_dir
        .join(&options.model.id)
        .join("textflow-model.json");
    let installed: Value =
        serde_json::from_slice(&fs::read(&receipt).context("Missing installed model receipt")?)?;
    ensure!(
        installed["id"] == options.model.id && installed["fingerprint"] == report["fingerprint"],
        "Worker and model receipt disagree"
    );
    report["worker_sha256"] = corpus::sha256(&fs::read(&options.worker)?).into();
    Ok(report)
}
