//! Time the released inference worker using TextFlow's private protocol.
#![forbid(unsafe_code)]

mod corpus;
mod protocol;
mod runner;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{env, ffi::OsString, fs, io::Write, path::PathBuf};
use textflow_neural::MAX_BATCH;

const USAGE: &str =
    "textflow-worker-bench --worker <exe> --model-dir <directory> --corpus <UTF-8.txt>
 [--model bge-small-zh-v1.5] [--backend rten|ort|directml] [--threads 6]
 [--batch 16] [--repeats 3] [--output <new-file.json>]";

#[derive(Deserialize, Debug)]
struct Model {
    id: String,
    task: String,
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
    backend: String,
    threads: usize,
    batch: usize,
    repeats: usize,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut flags = std::collections::BTreeMap::new();
        while let Some(flag) = args.next() {
            let key = flag
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid flag"))?;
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
        ensure!(
            matches!(backend.as_str(), "rten" | "ort" | "directml"),
            "Invalid backend {backend}"
        );
        let mut number = |name: &str, default: &str, max: usize| -> Result<usize> {
            let n = option(name, default)?
                .parse()
                .with_context(|| format!("Invalid {name}"))?;
            ensure!((1..=max).contains(&n), "{name} must be in 1..={max}");
            Ok(n)
        };
        let threads = number("--threads", "6", 256)?;
        let batch = number("--batch", "16", MAX_BATCH)?;
        let repeats = number("--repeats", "3", 1000)?;
        if let Some(key) = flags.keys().next() {
            bail!("Unknown flag {key}")
        }
        let catalog: Vec<Model> = serde_json::from_str(include_str!(
            "../../../../crates/textflow-models/src/catalog.json"
        ))?;
        let model = catalog
            .into_iter()
            .find(|m| m.id == id && m.task == "embedding")
            .with_context(|| {
                format!("Expected an embedding model from the TextFlow catalog, got {id}")
            })?;
        Ok(Self {
            worker,
            model_dir,
            model,
            corpus,
            output,
            backend,
            threads,
            batch,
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
    let corpus = corpus::load(&options.corpus, options.batch)?;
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
