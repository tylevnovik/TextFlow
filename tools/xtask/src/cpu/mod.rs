//! Independent protocol checks and CPU/GPU benchmarks. No model downloads.
mod corpus;
pub mod main;
mod metrics;
pub mod samples;
pub mod throughput;
pub mod tune;

#[cfg(test)]
mod records;
#[cfg(test)]
mod tests;

use crate::common::{load, root, save_report};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Task {
    Embedding,
    Ner,
    Rerank,
    Sentiment,
    ZeroShot,
}

#[derive(Debug, Deserialize)]
struct Model {
    id: String,
    task: Task,
    dimensions: usize,
    max_tokens: usize,
    labels: Vec<String>,
    precision: String,
}

#[derive(clap::Args)]
struct Inputs {
    /// Inference worker executable.
    #[arg(long)]
    worker: PathBuf,
    /// Local model library containing the installation receipts.
    #[arg(long)]
    model_dir: PathBuf,
    /// Installed model ID from the TextFlow catalog.
    #[arg(long)]
    model: String,
    /// UTF-8 JSON array or JSONL.
    #[arg(long)]
    corpus: PathBuf,
    /// Comma-separated backend names. RTen always runs first as the baseline.
    #[arg(long)]
    backends: Option<String>,
    /// Optional new JSON report. Existing reports are never replaced.
    #[arg(long)]
    output: Option<PathBuf>,
}

impl Inputs {
    fn validate(&self) -> Result<(Model, Vec<&'static str>)> {
        if let Some(path) = &self.output {
            ensure!(!path.try_exists()?, "output file already exists");
        }
        let catalog = load(root().join("crates/textflow-models/src/catalog.json"))?;
        let model: Model = serde_json::from_value(
            catalog
                .as_array()
                .context("invalid model catalog")?
                .iter()
                .find(|m| m["id"] == self.model && m["task"] != "acceleration")
                .context("expected a supported model from the TextFlow catalog")?
                .clone(),
        )?;
        ensure!(
            model.dimensions > 0
                && (!matches!(model.task, Task::Sentiment | Task::ZeroShot)
                    || model.labels.len() == model.dimensions),
            "invalid model dimensions"
        );
        Ok((
            model,
            selected_backends(&self.model, self.backends.as_deref())?,
        ))
    }

    fn report(&self, report: &Value, display: &Value) -> Result<()> {
        if let Some(output) = &self.output {
            save_report(output, report)?;
        }
        println!("{}", serde_json::to_string_pretty(display)?);
        Ok(())
    }
}

fn quantizable(model: &str) -> bool {
    matches!(model, "bge-small-zh-v1.5" | "minilm-xnli")
}

fn selected_backends(id: &str, explicit: Option<&str>) -> Result<Vec<&'static str>> {
    const BACKENDS: [&str; 5] = [
        "rten",
        "rten_parallel",
        "specialized",
        "specialized_q8",
        "specialized_gpu",
    ];
    let Some(names) = explicit else {
        return Ok(BACKENDS[..if quantizable(id) { 4 } else { 3 }].to_vec());
    };
    let mut selected = Vec::new();
    for name in names.split(',') {
        let backend = BACKENDS
            .into_iter()
            .find(|&b| b == name)
            .context("unknown backend")?;
        ensure!(!selected.contains(&backend), "duplicate backend");
        selected.push(backend);
    }
    selected.retain(|&name| name != "rten");
    selected.insert(0, "rten");
    Ok(selected)
}

fn read_corpus(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        fs::metadata(path)?.len() <= 32 << 20,
        "corpus exceeds 32 MiB"
    );
    Ok(fs::read(path)?)
}

fn force_tiled(backend: &str) -> bool {
    backend == "specialized_gpu" && std::env::var("TEXTFLOW_GPU_FORCE_TILED").as_deref() == Ok("1")
}
