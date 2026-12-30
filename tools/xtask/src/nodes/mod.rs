//! Exercise semantic node controls in a private workspace. Only aggregate
//! counts, numeric settings, timings and fingerprints leave the workspace.
mod classification;
mod graph;
mod retrieval;
#[cfg(test)]
mod tests;

use crate::{
    common::{
        canonical, digest, file_digest, isolated, load, output, parse_json, same_file, save_report,
        scratch,
    },
    semantic::{BGE, verify_embeddings},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MODELS: [&str; 5] = [
    BGE,
    "mmarco-reranker",
    "chinese-sentiment-bert",
    "chinese-ner",
    "minilm-xnli",
];

/// Check semantic node parameters against independent calculations.
#[derive(clap::Args)]
pub struct Args {
    /// Path to textflow-compute, beside textflow-infer.
    #[arg(long)]
    exe: PathBuf,
    /// Existing model directory. No models are installed.
    #[arg(long)]
    model_dir: PathBuf,
    /// Compute query with diverse documents including Chinese named entities.
    #[arg(long)]
    corpus: PathBuf,
    #[arg(long)]
    scratch: PathBuf,
    /// New JSON report path.
    #[arg(long)]
    report: PathBuf,
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u64).range(1..=9_007_199_254_740_991))]
    threads: u64,
}

impl Args {
    fn fingerprints(&self) -> Result<Value> {
        let mut worker = self.exe.with_file_name("textflow-infer");
        if let Some(ext) = self.exe.extension() {
            worker.set_extension(ext);
        }
        Ok(
            json!({"compute": file_digest(&self.exe)?, "infer": file_digest(worker)?,
            "corpus": file_digest(&self.corpus)?}),
        )
    }
}

struct Sample {
    docs: Vec<Value>,
    chinese: usize,
    query: String,
}

fn sample(documents: &Value) -> Result<Sample> {
    let han = Regex::new(r"\p{Script=Han}")?;
    let mut docs = Vec::new();
    let mut other = Vec::new();
    let mut seen = HashSet::new();
    for doc in documents
        .as_array()
        .context("expected a Compute query with documents")?
    {
        let Some(raw) = doc["raw_text"].as_str() else {
            continue;
        };
        let group = if han.is_match(raw) {
            &mut docs
        } else {
            &mut other
        };
        if group.len() == 16 || raw.trim().is_empty() || !seen.insert(raw) {
            continue;
        }
        group.push(json!({"doc_id":format!("d{}", seen.len()), "raw_text":raw,
            "title":doc["title"].as_str().unwrap_or_default()}));
        if seen.len() == 32 {
            break;
        }
    }
    let chinese = docs.len();
    ensure!(
        chinese >= 3 && seen.len() >= 8,
        "need 8 distinct sample texts including at least 3 with Han characters"
    );
    let mut control = docs[0].clone();
    let query = control["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| control["raw_text"].as_str().map(str::trim))
        .context("missing query")?
        .chars()
        .take(40)
        .collect();
    control["doc_id"] = json!("control");
    docs.extend(other);
    docs.push(control);
    Ok(Sample {
        docs,
        chinese,
        query,
    })
}

fn rows<'a>(tables: &'a Value, name: &str) -> Result<&'a [Value]> {
    Ok(tables[name]
        .as_array()
        .with_context(|| format!("expected {name} rows"))?)
}

fn number(value: &Value) -> Result<f64> {
    value.as_f64().context("expected finite score")
}

// Use an observed f32 as the threshold so both sides and the tie are exercised.
fn cutoff(scores: impl IntoIterator<Item = f64>, label: &str) -> Result<f64> {
    let mut values: Vec<_> = scores.into_iter().map(|x| x as f32).collect();
    values.sort_unstable_by(f32::total_cmp);
    values.dedup();
    ensure!(
        values.len() >= 2 && values.iter().all(|x| x.is_finite()),
        "{label} needs distinct finite scores"
    );
    Ok(values[values.len() / 2] as f64)
}

struct Run {
    tables: Value,
    details: Value,
    hashes: Value,
    cache_hits: u64,
}

struct Runner<'a> {
    args: &'a Args,
    home: &'a Path,
    versions: Value,
    dimensions: usize,
    runs: Value,
}

impl<'a> Runner<'a> {
    fn new(args: &'a Args, home: &'a Path) -> Result<Self> {
        let bytes = output(
            isolated(home, &args.exe)
                .env("TEXTFLOW_MODEL_DIR", &args.model_dir)
                .arg("--models"),
            None,
            false,
            Duration::from_secs(600),
        )?;
        let inventory = parse_json(&bytes)?;
        ensure!(
            same_file(
                inventory["directory"]
                    .as_str()
                    .context("missing model directory")?,
                &args.model_dir
            )?,
            "unexpected model directory"
        );
        let mut versions = json!({});
        let mut dimensions = 0;
        for id in MODELS {
            let entry = rows(&inventory, "models")?
                .iter()
                .find(|m| m["id"] == id)
                .with_context(|| format!("missing model: {id}"))?;
            ensure!(
                entry["state"] == "ready"
                    && entry["model_sha256"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()),
                "provision model before testing: {id}"
            );
            versions[id] = entry["model_sha256"].clone();
            if id == BGE {
                dimensions = entry["dimensions"]
                    .as_u64()
                    .context("missing embedding dimensions")?
                    .try_into()?;
            }
        }
        Ok(Self {
            args,
            home,
            versions,
            dimensions,
            runs: json!({}),
        })
    }

    fn execute(&mut self, name: &str, docs: &[Value], mut plan: Value) -> Result<Run> {
        plan["backend"] = json!("rten");
        plan["batch_size"] = json!(8);
        let input = canonical(&json!({"documents":docs, "options":{"semantic":plan}}));
        let mut command = isolated(self.home, &self.args.exe);
        command
            .env("TEXTFLOW_MODEL_DIR", &self.args.model_dir)
            .arg("--threads")
            .arg(self.args.threads.to_string());
        if plan.get("embedding").is_some() {
            command.arg("--vector-cache").arg(self.home.join("vectors"));
        }
        let start = Instant::now();
        let bytes = output(
            &mut command,
            Some(input.as_bytes()),
            false,
            Duration::from_secs(600),
        )?;
        let wall_ms = (start.elapsed().as_secs_f64() * 1000.0).round() as u64;
        let mut report = parse_json(&bytes)?;
        let mut tables = report["tables"].take();
        tables
            .as_object_mut()
            .context("missing tables")?
            .retain(|k, _| k.starts_with("semantic_"));
        let ops = &report["operations"];
        let details = ops
            .get("semantic_embedding")
            .filter(|op| !op.is_null())
            .unwrap_or(&ops["semantic_sentiment"])["details"]
            .clone();
        let threads = details["threads"].as_u64().context("missing threads")?;
        ensure!(
            report["document_count"] == docs.len()
                && details["backend"] == "rten"
                && report["parallelism"] == threads
                && (1..=self.args.threads).contains(&threads),
            "execution settings"
        );
        if plan.get("embedding").is_some() {
            verify_embeddings(
                rows(&tables, "semantic_embedding")?,
                BGE,
                self.dimensions,
                docs,
            )?;
        }
        let mut cache_hits = 0u64;
        for batch in rows(&details, "batches")? {
            let model = batch["model"].as_str().context("missing batch model")?;
            ensure!(
                batch["model_sha256"].is_string()
                    && batch["model_sha256"] == self.versions[model]
                    && batch["model_sha256"]
                        == report["options"]["semantic"]["model_versions"][model],
                "model binding changed"
            );
            cache_hits = cache_hits
                .checked_add(batch["cache_hits"].as_u64().context("missing cache hits")?)
                .context("invalid cache hits")?;
        }
        let input_hash = report["input_sha256"]
            .as_str()
            .context("missing input fingerprint")?;
        ensure!(
            input_hash.len() == 64
                && input_hash
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "invalid input fingerprint"
        );
        let hashes = json!({"input":input_hash,"tables":digest(canonical(&tables))});
        let mut counts = json!({});
        for (key, values) in tables.as_object().context("missing tables")? {
            counts[key] = json!(values.as_array().context("invalid table")?.len());
        }
        self.runs[name] = json!({"hashes":hashes, "wall_ms":wall_ms,
            "compute_ms":number(&report["duration_ms"])?.round() as u64,
            "threads":threads,"cache_hits":cache_hits, "rows":counts});
        Ok(Run {
            tables,
            details,
            hashes,
            cache_hits,
        })
    }
}

fn verify(args: &Args) -> Result<Value> {
    ensure!(!args.report.try_exists()?, "choose a new report path");
    ensure!(
        args.model_dir.is_dir(),
        "pass a provisioned model directory"
    );
    let files = args.fingerprints()?;
    let sample = sample(&load(&args.corpus)?["documents"])?;
    let home = scratch(&args.scratch, "node-semantic-")?;
    let mut runner = Runner::new(args, home.path())?;
    let search = retrieval::check(&mut runner, &sample)?;
    let classifiers = classification::check(&mut runner, &sample)?;
    ensure!(
        args.fingerprints()? == files,
        "build or corpus changed during acceptance"
    );
    Ok(
        json!({"schema":1, "files":files, "models":runner.versions, "backend":"rten", "batch_size":8,
        "threads":args.threads, "sample":{"distinct":sample.docs.len()-1, "chinese":sample.chinese,
        "duplicate_controls":1}, "search":search, "classifiers":classifiers, "runs":runner.runs}),
    )
}

pub fn run(mut args: Args) -> Result<()> {
    args.exe = std::path::absolute(&args.exe)?;
    args.model_dir = std::path::absolute(&args.model_dir)?;
    let report = verify(&args)?;
    save_report(&args.report, &report)?;
    println!(
        "Passed {} semantic node checks. Report saved to {}",
        report["runs"].as_object().context("missing runs")?.len(),
        args.report.display()
    );
    Ok(())
}
