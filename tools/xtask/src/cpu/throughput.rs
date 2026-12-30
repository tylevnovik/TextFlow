//! Rotate the starting backend between rounds. A timing run never competes
//! with another worker, and the full corpus goes directly to its stdin.
use super::{
    Inputs, Model,
    corpus::{Plan, prepare},
    force_tiled, read_corpus,
};
use crate::common::{capture, digest, file_digest};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{self, Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    inputs: Inputs,
    /// Path to textflow-worker-bench.
    #[arg(long)]
    bench: PathBuf,
    #[arg(long, default_value_t = 16)]
    batch: usize,
    #[arg(long, default_value_t = 6)]
    threads: usize,
    #[arg(long, default_value="length", value_parser=["source","length"])]
    order: String,
    /// Override the automatic batch grouping for parallel backends.
    #[arg(long)]
    group: Option<usize>,
    /// Use JSON replies for embeddings.
    #[arg(long)]
    plain: bool,
    #[arg(long, default_value_t = 3)]
    rounds: usize,
    #[arg(long, default_value_t = 5)]
    repeats: usize,
}

fn lines(plan: &Plan) -> Result<String> {
    let mut data = String::new();
    for &i in &plan.indices {
        let item = &plan.items[i];
        ensure!(
            item.query != Some(true),
            "the timing harness accepts documents only"
        );
        if item.pair.is_some() {
            data.push_str(&serde_json::to_string(item)?);
        } else {
            ensure!(
                !item.text.contains(['\r', '\n']),
                "expected one document per line"
            );
            // The worker strips a leading file BOM. Preserve literal U+FEFF.
            if data.is_empty() && item.text.starts_with('\u{feff}') {
                data.push('\u{feff}');
            }
            data.push_str(&item.text);
        }
        data.push('\n');
    }
    Ok(data)
}

pub(super) fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let i = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[i - 1] + values[i]) / 2.
    } else {
        values[i]
    }
}

fn summarize(runs: &[Value]) -> Result<Value> {
    const SAME: [&str; 11] = [
        "worker_sha256",
        "corpus_sha256",
        "model",
        "fingerprint",
        "threads",
        "batch",
        "repeats",
        "texts",
        "tokens",
        "protocol",
        "source_precision",
    ];
    const PER_ENGINE: [&str; 6] = [
        "engine",
        "precision",
        "activation_quantization",
        "group",
        "reply_format",
        "frames_per_pass",
    ];
    let first = runs.first().context("no timing results")?;
    let repeats = first["repeats"].as_u64().context("missing repeats")? as usize;
    ensure!(repeats > 0, "invalid repeats");
    let mut results = Vec::new();
    let mut baseline = None;
    let mut rounds = None;
    for row in runs {
        let backend = row["backend"].as_str().context("missing backend")?;
        if results.iter().any(|r: &Value| r["backend"] == backend) {
            continue;
        }
        let mut startup = Vec::new();
        let mut warmup = Vec::new();
        let mut passes = Vec::new();
        for run in runs.iter().filter(|r| r["backend"] == backend) {
            let times: Vec<f64> = serde_json::from_value(run["passes_seconds"].clone())?;
            ensure!(
                SAME.iter().all(|&k| run[k] == first[k])
                    && PER_ENGINE.iter().all(|&k| run[k] == row[k])
                    && times.len() == repeats
                    && times.iter().all(|&t| t > 0. && t.is_finite())
                    && run["truncated"] == 0
                    && run["skipped_blank_lines"] == 0,
                "inconsistent timing results"
            );
            startup.push(run["startup_ms"].as_f64().context("invalid startup time")?);
            warmup.push(
                run["warmup_seconds"]
                    .as_f64()
                    .context("invalid warmup time")?,
            );
            passes.push(times);
        }
        ensure!(
            *rounds.get_or_insert(passes.len()) == passes.len(),
            "incomplete round"
        );
        let seconds = median(passes.iter().flatten().copied().collect());
        if backend == "rten" {
            baseline = Some(seconds);
        }
        let mut result = json!({"backend":backend});
        for key in PER_ENGINE {
            if let Some(v) = row.get(key) {
                result[key] = v.clone();
            }
        }
        result["median_startup_ms"] = median(startup.clone()).into();
        result["startup_ms"] = startup.into();
        result["warmup_seconds"] = warmup.into();
        result["passes_seconds"] = passes.into();
        result["median_seconds"] = seconds.into();
        for key in ["texts", "tokens"] {
            result[format!("{key}_per_second")] =
                (first[key].as_f64().context("invalid count")? / seconds).into();
        }
        results.push(result);
    }
    let baseline = baseline.context("missing baseline")?;
    for result in &mut results {
        result["speedup"] = (baseline
            / result["median_seconds"]
                .as_f64()
                .context("invalid duration")?)
        .into();
    }
    let mut report = json!({});
    for key in SAME {
        if let Some(v) = first.get(key) {
            report[key] = v.clone();
        }
    }
    report["results"] = Value::Array(results);
    Ok(report)
}

fn width(backend: &str, threads: usize, batch: usize, explicit: Option<usize>) -> usize {
    if backend == "rten" {
        return 1;
    }
    if let Some(width) = explicit {
        return width;
    }
    let lanes = 8.min(threads);
    let fit = 128 / batch;
    if backend == "rten_parallel" && fit < lanes && fit > lanes / 2 {
        lanes / 2
    } else {
        lanes.min(fit)
    }
}

pub(super) struct Settings<'a> {
    pub threads: usize,
    pub batch: usize,
    pub group: Option<usize>,
    pub plain: bool,
    pub rounds: usize,
    pub repeats: usize,
    pub order: &'a str,
}

pub(super) struct Benchmark<'a> {
    pub inputs: &'a Inputs,
    pub bench: &'a Path,
    pub model: &'a Model,
    pub backends: &'a [&'a str],
}

impl Benchmark<'_> {
    pub fn measure(&self, corpus: &Path, s: Settings<'_>) -> Result<Value> {
        ensure!((1..=256).contains(&s.threads), "invalid --threads");
        ensure!((1..=64).contains(&s.batch), "invalid --batch");
        ensure!((1..=100).contains(&s.rounds), "invalid --rounds");
        ensure!((1..=1000).contains(&s.repeats), "invalid --repeats");
        ensure!(
            s.group
                .is_none_or(|g| (1..=8).contains(&g) && g * s.batch <= 128),
            "invalid --group"
        );
        let bench = path::absolute(self.bench)?;
        let worker = path::absolute(&self.inputs.worker)?;
        let models = path::absolute(&self.inputs.model_dir)?;
        let bench_hash = file_digest(&bench)?;
        let worker_hash = file_digest(&worker)?;
        let plan = prepare(&read_corpus(corpus)?, self.model, s.batch, s.order)?;
        let input = lines(&plan)?;
        let corpus_hash = digest(&input);
        let mut runs = Vec::new();
        let mut orders = Vec::new();
        let mut order = self.backends.to_vec();
        for round in 1..=s.rounds {
            orders.push(order.clone());
            for &backend in &order {
                let group = width(backend, s.threads, s.batch, s.group);
                let mut cmd = Command::new(&bench);
                cmd.arg("--worker")
                    .arg(&worker)
                    .arg("--model-dir")
                    .arg(&models)
                    .args([
                        "--corpus",
                        "-",
                        "--model",
                        &self.model.id,
                        "--backend",
                        backend,
                        "--threads",
                        &s.threads.to_string(),
                        "--batch",
                        &s.batch.to_string(),
                        "--group",
                        &group.to_string(),
                        "--repeats",
                        &s.repeats.to_string(),
                    ]);
                if s.plain {
                    cmd.arg("--plain");
                }
                // The worker benchmark already supervises each response individually.
                let proc = capture(
                    &mut cmd,
                    Some(input.as_bytes()),
                    Duration::from_secs(24 * 3600),
                )?;
                ensure!(
                    proc.status.success(),
                    "worker benchmark failed for {backend}: {}",
                    String::from_utf8_lossy(&proc.stderr)
                );
                let run: Value = serde_json::from_slice(&proc.stdout)?;
                ensure!(
                    run["backend"] == backend
                        && run["model"] == self.model.id
                        && run["group"] == group
                        && run["batch"] == s.batch
                        && run["threads"] == s.threads
                        && run["repeats"] == s.repeats
                        && run["texts"] == plan.items.len()
                        && run["corpus_sha256"] == corpus_hash
                        && run["worker_sha256"] == worker_hash,
                    "wrong timing inputs or worker"
                );
                if force_tiled(backend) {
                    ensure!(
                        run["precision"] == "fp32"
                            && run["engine"]
                                .as_str()
                                .is_some_and(|v| v.ends_with("+fp32+vk-tiled")),
                        "expected Vulkan FP32"
                    );
                }
                eprintln!(
                    "{} {round} {backend} {:.1} rows/s",
                    self.model.id,
                    run["texts_per_second"]
                        .as_f64()
                        .context("missing throughput")?
                );
                runs.push(run);
            }
            order.rotate_left(1);
        }
        ensure!(
            file_digest(&bench)? == bench_hash && file_digest(&worker)? == worker_hash,
            "executable changed during benchmark"
        );
        let mut report = summarize(&runs)?;
        report["bench_sha256"] = bench_hash.into();
        report["source_sha256"] = plan.metadata["corpus_sha256"].clone();
        report["order"] = s.order.into();
        report["orders"] = orders.into();
        Ok(report)
    }
}

pub fn run(args: Args) -> Result<()> {
    let (model, backends) = args.inputs.validate()?;
    let bench = Benchmark {
        inputs: &args.inputs,
        bench: &args.bench,
        model: &model,
        backends: &backends,
    };
    let report = bench.measure(
        &args.inputs.corpus,
        Settings {
            threads: args.threads,
            batch: args.batch,
            group: args.group,
            plain: args.plain,
            rounds: args.rounds,
            repeats: args.repeats,
            order: &args.order,
        },
    )?;
    args.inputs.report(&report, &report)
}

#[cfg(test)]
mod tests {
    use super::super::{Task, tests::model};
    use super::*;

    #[test]
    fn timing_group_width_matches_host_and_override() {
        assert_eq!(width("rten", 6, 32, Some(4)), 1);
        assert_eq!(width("rten_parallel", 6, 32, Some(4)), 4);
        for (threads, batch, expected) in [(6, 32, 3), (6, 16, 6), (6, 64, 2), (16, 32, 4)] {
            assert_eq!(width("rten_parallel", threads, batch, None), expected);
        }
        for backend in ["specialized", "specialized_q8"] {
            assert_eq!(width(backend, 6, 32, None), 4);
        }
    }

    #[test]
    fn timing_preserves_document_text_and_sorts_without_labels() -> Result<()> {
        let spec = model(Task::Embedding);
        let bytes = serde_json::to_vec(
            &json!([{"sentence1":"多字","sentence2":"𠮷","score":1},{"sentence1":"二","sentence2":"重复","score":0}]),
        )?;
        assert_eq!(
            lines(&prepare(&bytes, &spec, 2, "length")?)?,
            "𠮷\n二\n多字\n重复\n"
        );
        assert_eq!(
            lines(&prepare(&bytes, &spec, 2, "source")?)?,
            "多字\n𠮷\n二\n重复\n"
        );
        let plan = |row: Value| prepare(row.to_string().as_bytes(), &spec, 1, "length");
        assert_eq!(
            lines(&plan(json!({"text":"\u{feff}北京"}))?)?,
            "\u{feff}\u{feff}北京\n"
        );
        for row in [
            json!({"text":"标题\n正文"}),
            json!({"text":"短句","query":true}),
        ] {
            assert!(lines(&plan(row)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn timing_pairs_escape_embedded_lines() -> Result<()> {
        let data = serde_json::to_vec(
            &json!([{"text":"查询","pair":"两\n行","score":0},{"text":"a","pair":"b","score":1}]),
        )?;
        let plan = prepare(&data, &model(Task::Rerank), 1, "length")?;
        assert_eq!(
            lines(&plan)?,
            "{\"text\":\"a\",\"pair\":\"b\"}\n{\"text\":\"查询\",\"pair\":\"两\\n行\"}\n"
        );
        Ok(())
    }

    #[test]
    fn pooled_hot_medians_are_independent_of_startup() -> Result<()> {
        let run = |backend: &str, startup: usize, times: [usize; 2]| {
            json!({"model":"test","fingerprint":"abc","texts":100,"tokens":400,"repeats":2,
            "truncated":0,"skipped_blank_lines":0,"backend":backend,"engine":format!("{backend}/1"),"startup_ms":startup,"warmup_seconds":90,"passes_seconds":times})
        };
        let mut runs = [
            run("rten", 2, [1, 7]),
            run("specialized", 3, [1, 2]),
            run("specialized", 5, [2, 1]),
            run("rten", 8, [2, 4]),
        ];
        let results = &summarize(&runs)?["results"];
        for (i, startup, seconds, speed) in [(0, 5., 3., 1.), (1, 4., 1.5, 2.)] {
            assert_eq!(results[i]["median_startup_ms"], startup);
            assert_eq!(results[i]["median_seconds"], seconds);
            assert_eq!(results[i]["speedup"], speed);
            assert_eq!(results[i]["tokens_per_second"], 400. / seconds);
        }
        assert!(summarize(&runs[..3]).is_err());
        assert!(summarize(&runs[1..2]).is_err());
        for (field, value) in [
            ("fingerprint", json!("other")),
            ("tokens", json!(399)),
            ("truncated", json!(1)),
            ("engine", json!("other")),
            ("passes_seconds", json!([null, 2])),
            ("passes_seconds", json!([1])),
        ] {
            let original = runs[3][field].take();
            runs[3][field] = value;
            assert!(summarize(&runs).is_err());
            runs[3][field] = original;
        }
        Ok(())
    }
}
