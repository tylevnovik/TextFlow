//! Time the released inference worker using TextFlow's private protocol.
#![forbid(unsafe_code)]

mod corpus;
mod protocol;
mod runner;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{env, ffi::OsString, fs, io::Write, path::PathBuf};
use textflow_neural::{Backend, MAX_BATCH, MAX_GROUP_BATCHES, MAX_GROUP_ROWS};

const USAGE: &str =
    "textflow-worker-bench --worker <exe> --model-dir <directory> --corpus <UTF-8 file or - for stdin>
 [--model bge-small-zh-v1.5] [--backend rten|rten_parallel|specialized|specialized_q8|specialized_gpu|ort|directml]
 [--threads 6] [--batch 16] [--group 1] [--plain] [--repeats 3] [--output <new-file.json>]
 Use one plain text per line, or one JSON object with text and pair for XNLI and reranking.
 Group 1..8 batches (at most 128 rows) with rten_parallel, specialized, specialized_q8 or specialized_gpu.
 These backends use compact embedding replies by default. Use --plain for JSON number arrays.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Task {
    Embedding,
    Ner,
    Sentiment,
    ZeroShot,
    Rerank,
    #[serde(other)]
    Unsupported,
}

#[derive(Deserialize, Debug)]
struct Model {
    id: String,
    task: Task,
    labels: Vec<String>,
    precision: String,
    dimensions: usize,
    max_tokens: usize,
}

struct Options {
    worker: PathBuf,
    model_dir: PathBuf,
    corpus: PathBuf,
    output: Option<PathBuf>,
    model: Model,
    backend: Backend,
    threads: usize,
    batch: usize,
    group: usize,
    plain: bool,
    repeats: usize,
}

impl Options {
    fn compact(&self) -> bool {
        !self.plain && self.backend.grouped() && self.model.task == Task::Embedding
    }

    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut flags = std::collections::BTreeMap::new();
        let mut plain = false;
        while let Some(flag) = args.next() {
            let key = flag
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid flag"))?;
            if key == "--plain" {
                ensure!(!plain, "Duplicate flag --plain");
                plain = true;
                continue;
            }
            let value = args
                .next()
                .with_context(|| format!("Missing value for {key}"))?;
            ensure!(
                !value.is_empty() && !value.to_string_lossy().starts_with("--"),
                "Missing value for {key}"
            );
            ensure!(
                flags.insert(key.clone(), value).is_none(),
                "Duplicate flag {key}"
            );
        }
        let mut path = |k: &str| {
            flags
                .remove(k)
                .map(PathBuf::from)
                .with_context(|| format!("Missing {k}"))
        };
        let worker = path("--worker")?;
        let model_dir = path("--model-dir")?;
        let corpus = path("--corpus")?;
        let output = flags.remove("--output").map(PathBuf::from);
        let mut option = |name: &str, default: &str| {
            flags
                .remove(name)
                .unwrap_or_else(|| OsString::from(default))
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid value for {name}"))
        };
        let id = option("--model", "bge-small-zh-v1.5")?;
        let backend = option("--backend", "rten")?;
        let backend =
            Backend::parse(&backend).with_context(|| format!("Invalid backend {backend}"))?;
        let mut number = |name: &str, default: &str, max: usize| -> Result<usize> {
            let n = option(name, default)?
                .parse()
                .with_context(|| format!("Invalid {name}"))?;
            ensure!((1..=max).contains(&n), "{name} must be in 1..={max}");
            Ok(n)
        };
        let threads = number("--threads", "6", 256)?;
        let batch = number("--batch", "16", MAX_BATCH)?;
        let group = number("--group", "1", MAX_GROUP_BATCHES)?;
        ensure!(
            group == 1 || backend.grouped(),
            "{} does not support --group > 1",
            backend.name()
        );
        ensure!(
            batch * group <= MAX_GROUP_ROWS,
            "--batch times --group must not exceed {MAX_GROUP_ROWS}"
        );
        let repeats = number("--repeats", "3", 1000)?;
        if let Some(key) = flags.keys().next() {
            bail!("Unknown flag {key}")
        }
        let catalog: Vec<Model> = serde_json::from_str(include_str!(
            "../../../../crates/textflow-models/src/catalog.json"
        ))?;
        let model = catalog
            .into_iter()
            .find(|m| m.id == id && m.task != Task::Unsupported)
            .with_context(|| format!("Unknown or unsupported TextFlow model {id}"))?;
        Ok(Self {
            worker,
            model_dir,
            model,
            corpus,
            output,
            backend,
            threads,
            batch,
            group,
            plain,
            repeats,
        })
    }
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|v| v == "--help" || v == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let options = Options::parse(args).context(USAGE)?;
    if let Some(path) = &options.output {
        ensure!(
            !path.try_exists()?,
            "Report already exists: {}",
            path.display()
        );
    }
    let corpus = corpus::load(&options)?;
    let report = runner::measure(&options, &corpus)?;
    let json = serde_json::to_string_pretty(&report)? + "\n";
    if let Some(path) = &options.output {
        fs::File::create_new(path)
            .with_context(|| format!("Creating report {}", path.display()))?
            .write_all(json.as_bytes())?;
    }
    print!("{json}");
    Ok(())
}

#[cfg(test)]
mod tests;
