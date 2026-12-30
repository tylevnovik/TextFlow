//! Compare protocol 2 replies without persisting worker input or predictions.
use super::{
    Inputs, Model,
    corpus::{FRAME_LIMIT, Frames, prepare},
    force_tiled,
    metrics::{Row, compare},
    quantizable, read_corpus,
};
use crate::common::{capture, file_digest};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path, process::Command, time::Duration};

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    inputs: Inputs,
    #[arg(long, default_value_t = 16)]
    batch: usize,
    #[arg(long, default_value_t = 6)]
    threads: usize,
    #[arg(long, default_value="source", value_parser=["source","length"])]
    order: String,
    /// Repeat with one thread and one row per batch separately.
    #[arg(long)]
    check_stability: bool,
    /// Number of batches to send together in the grouping check.
    #[arg(long)]
    check_group: Option<usize>,
}

#[derive(Deserialize)]
struct Metadata {
    tokens: usize,
    truncated: bool,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Reply {
    Ready {
        protocol: u32,
        engine: String,
        fingerprint: String,
    },
    Predictions {
        rows: Vec<Row>,
    },
    Vectors {
        dimensions: usize,
        rows: Vec<Metadata>,
        values: String,
    },
}

fn frame(line: &str) -> Result<Reply> {
    ensure!(line.len() <= FRAME_LIMIT, "oversized worker reply");
    serde_json::from_str(line).map_err(|_| anyhow::anyhow!("invalid worker reply"))
}

pub(super) struct ResultSet {
    pub engine: String,
    pub rows: Vec<Row>,
}

pub(super) fn predictions(
    bytes: &[u8],
    backend: &str,
    fingerprint: &str,
    indices: &[usize],
    frames: &Frames,
) -> Result<ResultSet> {
    let text = std::str::from_utf8(bytes)?;
    let mut lines = text.split_terminator('\n');
    ensure!(
        text.ends_with('\n') && lines.clone().count() == frames.count + 1,
        "missing or extra worker frame"
    );
    let Reply::Ready {
        protocol,
        engine,
        fingerprint: actual,
    } = frame(lines.next().context("missing handshake")?)?
    else {
        bail!("worker not ready");
    };
    ensure!(
        protocol == 2
            && actual == fingerprint
            && engine.starts_with(&format!("{backend}/"))
            && Regex::new(r"^[a-zA-Z0-9_]+/[a-zA-Z0-9._+-]{1,128}$")?.is_match(&engine),
        "wrong worker protocol, backend or model"
    );
    if backend == "specialized_gpu" {
        ensure!(
            Regex::new(r"^specialized_gpu/[1-9][0-9]*\+(?:fp16\+vk-coop|fp32\+vk-tiled)$")?
                .is_match(&engine),
            "unexpected Vulkan precision or kernel"
        );
    }
    let mut sorted = vec![None; indices.len()];
    for (i, (line, chunk)) in lines
        .zip(indices.chunks(frames.batch * frames.group))
        .enumerate()
    {
        let rows = match (frame(line)?, frames.compact) {
            (Reply::Predictions { rows }, None) => rows,
            (
                Reply::Vectors {
                    dimensions,
                    rows,
                    values,
                },
                Some(width),
            ) => {
                ensure!(
                    dimensions == width
                        && rows.len() == chunk.len()
                        && rows.iter().all(|r| !r.truncated),
                    "invalid compact shape or truncated row"
                );
                let raw = STANDARD
                    .decode(values)
                    .context("invalid compact vector data")?;
                ensure!(
                    raw.len() == 4 * chunk.len() * width,
                    "invalid compact vector length"
                );
                rows.into_iter()
                    .zip(raw.chunks_exact(4 * width))
                    .map(|(row, data)| Row {
                        tokens: row.tokens,
                        truncated: false,
                        entities: vec![],
                        values: data
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|&v| f64::from(f32::from_le_bytes(v)))
                            .collect(),
                    })
                    .collect()
            }
            _ => bail!("{backend} unexpected reply to batch {}", i + 1),
        };
        ensure!(
            rows.len() == chunk.len(),
            "{backend} invalid reply to batch {}",
            i + 1
        );
        for (&index, row) in chunk.iter().zip(rows) {
            sorted[index] = Some(row);
        }
    }
    let rows = sorted
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .context("missing worker replies")?;
    Ok(ResultSet { engine, rows })
}

struct Worker<'a> {
    inputs: &'a Inputs,
    model: &'a Model,
    fingerprint: &'a str,
    indices: &'a [usize],
}

impl Worker<'_> {
    fn predict(&self, backend: &str, threads: usize, frames: &Frames) -> Result<ResultSet> {
        let mut cmd = Command::new(path::absolute(&self.inputs.worker)?);
        let threads = threads.to_string();
        cmd.env_clear()
            .args([
                "--model",
                &self.model.id,
                "--backend",
                backend,
                "--threads",
                &threads,
            ])
            .env(
                "TEXTFLOW_MODEL_DIR",
                path::absolute(&self.inputs.model_dir)?,
            )
            .env("TOKENIZERS_PARALLELISM", "false")
            .env("RTEN_NUM_THREADS", &threads)
            .env("RAYON_NUM_THREADS", &threads);
        #[cfg(windows)]
        {
            let root =
                path::PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot missing")?);
            cmd.env("SystemRoot", &root)
                .env("PATH", std::env::join_paths([root.join("System32"), root])?);
        }
        if force_tiled(backend) {
            cmd.env("TEXTFLOW_GPU_FORCE_TILED", "1");
        }
        let proc = capture(
            &mut cmd,
            Some(frames.input.as_bytes()),
            Duration::from_secs(600),
        )?;
        ensure!(
            proc.status.success(),
            "{backend} worker failed or timed out"
        );
        let result = predictions(
            &proc.stdout,
            backend,
            self.fingerprint,
            self.indices,
            frames,
        )?;
        if force_tiled(backend) {
            ensure!(
                result.engine.ends_with("+fp32+vk-tiled"),
                "Vulkan worker ignored forced FP32"
            );
        }
        if matches!(backend, "specialized" | "specialized_q8") {
            let q8 = self.model.precision == "int8"
                || (backend == "specialized_q8" && quantizable(&self.model.id));
            let expected = if q8 { "int8-token" } else { "fp32" };
            ensure!(
                result.engine.split('+').any(|s| s == expected),
                "unexpected CPU precision"
            );
        }
        Ok(result)
    }
}

fn add(report: &mut Value, values: Value) {
    if let (Value::Object(map), Value::Object(other)) = (report, values) {
        map.extend(other);
    }
}

// Installation timestamps are nanoseconds, outside the numeric range used
// by historical JSON audit reports. Only the model identity belongs here.
fn receipt_fingerprint(file: &path::Path, expected_id: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Receipt {
        id: String,
        fingerprint: String,
    }
    let receipt: Receipt = serde_json::from_slice(
        &std::fs::read(file).with_context(|| format!("Read model receipt {}", file.display()))?,
    )?;
    ensure!(
        receipt.id == expected_id && Regex::new("^[a-f0-9]{64}$")?.is_match(&receipt.fingerprint),
        "invalid model receipt"
    );
    Ok(receipt.fingerprint)
}

#[test]
fn receipt_accepts_native_nanosecond_stamps_and_checks_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("textflow-model.json");
    let fingerprint = "a".repeat(64);
    let receipt = json!({"id":"example","schema":1,"fingerprint":fingerprint,"modified":[1798614350468869000u64]});
    std::fs::write(&path, receipt.to_string())?;
    assert_eq!(receipt_fingerprint(&path, "example")?, fingerprint);
    assert!(receipt_fingerprint(&path, "other").is_err());
    Ok(())
}

pub fn run(args: Args) -> Result<()> {
    let inputs = &args.inputs;
    let (model, selected) = inputs.validate()?;
    let threads = args.threads;
    ensure!((1..=256).contains(&threads), "invalid thread count");
    let fingerprint = receipt_fingerprint(
        &inputs.model_dir.join(&model.id).join("textflow-model.json"),
        &model.id,
    )?;
    let corpus = read_corpus(&inputs.corpus)?;
    let plan = prepare(&corpus, &model, args.batch, &args.order)?;
    let grouped = args
        .check_group
        .map(|n| plan.frames.grouped(&model, n))
        .transpose()?;
    ensure!(
        grouped.is_none() || selected.len() > 1,
        "--check-group requires a grouped backend"
    );
    let mut variants = Vec::new();
    let single;
    if args.check_stability {
        if args.batch != 1 {
            single = prepare(&corpus, &model, 1, &args.order)?.frames;
            variants.push((&single, threads));
        }
        if threads != 1 {
            variants.push((&plan.frames, 1));
        }
        ensure!(
            !variants.is_empty(),
            "--check-stability needs --batch or --threads greater than one"
        );
    }
    let hash = file_digest(&inputs.worker)?;
    let worker = Worker {
        inputs,
        model: &model,
        fingerprint: &fingerprint,
        indices: &plan.indices,
    };
    let mut results = Vec::new();
    let mut reference = None;
    for backend in selected {
        let ResultSet { engine, rows } = worker.predict(backend, threads, &plan.frames)?;
        let mut result = json!({"backend":backend,"engine":engine});
        add(
            &mut result,
            compare(
                &model,
                &plan,
                &rows,
                reference.as_deref().unwrap_or(&rows),
                false,
            )?,
        );
        let repeat = |frames: &Frames, count: usize| -> Result<Vec<Row>> {
            let alt = worker.predict(backend, count, frames)?;
            ensure!(alt.engine == engine, "backend version or kernel changed");
            Ok(alt.rows)
        };
        if !variants.is_empty() {
            let mut checks = Vec::new();
            for &(frames, count) in &variants {
                let alt = repeat(frames, count)?;
                let mut check =
                    json!({"batch":frames.batch,"threads":count,"frames_sha256":frames.sha256});
                add(&mut check, compare(&model, &plan, &alt, &rows, true)?);
                checks.push(check);
            }
            result["stability"] = Value::Array(checks);
        }
        if let Some(frames) = &grouped
            && backend != "rten"
        {
            let alt = repeat(frames, threads)?;
            let mut check = json!({"group":frames.group,"frames":frames.count,"frames_sha256":frames.sha256,
                "reply_format":if frames.compact.is_some(){"f32_le_base64"}else{"json"}});
            // Plain replies contain the shortest round-trip f32 decimals. Restore
            // f32 values before comparing them to the binary group transport.
            let mut rounded;
            let base = if frames.compact.is_some() {
                rounded = rows.clone();
                for x in rounded.iter_mut().flat_map(|r| &mut r.values) {
                    *x = f64::from(*x as f32);
                }
                &rounded
            } else {
                &rows
            };
            add(&mut check, compare(&model, &plan, &alt, base, true)?);
            result["grouped"] = check;
        }
        results.push(result);
        reference.get_or_insert(rows);
    }
    ensure!(
        file_digest(&inputs.worker)? == hash,
        "worker changed during evaluation"
    );
    let mut report = json!({"protocol":2,"model":model.id,"fingerprint":fingerprint,"worker_sha256":hash,"threads":threads});
    add(&mut report, plan.metadata);
    report["results"] = Value::Array(results);
    inputs.report(&report, &report)
}
