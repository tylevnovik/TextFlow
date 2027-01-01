//! Acceptance tests against a local Compute installation and provisioned models.
//! Keep corpus text, vectors and paths out of the published metrics.
mod checks;
mod examples;
mod retrieval;
mod runner;
mod suites;

use crate::common::{file_digest, load, save_report, scratch};
use anyhow::{Context, Result, ensure};
use runner::Release;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{PathBuf, absolute},
};

pub use checks::{check_entity_offsets, cosine, verify_embeddings};

pub const BGE: &str = "bge-small-zh-v1.5";
const E5: &str = "multilingual-e5-small";
const INT8: &str = "bge-small-zh-v1.5-int8";
const MODELS: [&str; 8] = [
    BGE,
    INT8,
    E5,
    "bge-m3",
    "chinese-ner",
    "chinese-sentiment-bert",
    "mmarco-reranker",
    "minilm-xnli",
];
const OPERATIONS: [&str; 14] = [
    "semantic_embedding",
    "semantic_neighbors",
    "semantic_duplicates",
    "semantic_search",
    "semantic_rerank",
    "semantic_clusters",
    "semantic_projection",
    "semantic_topics",
    "semantic_keywords",
    "semantic_research",
    "semantic_sentiment",
    "semantic_ner",
    "semantic_zero_shot",
    "semantic_stance",
];
const RESEARCH: [&str; 9] = [
    "research_novelty",
    "research_transfer",
    "research_convergence",
    "research_disciplines",
    "research_institutions",
    "research_routes",
    "research_emerging",
    "research_gaps",
    "research_drift",
];

/// Exercise a Compute build with the eight approved models and a scholarly corpus.
#[derive(clap::Args)]
pub struct Args {
    #[arg(long)]
    exe: PathBuf,
    /// Provisioned model store, or an empty user store for a bundled release.
    #[arg(long)]
    model_dir: PathBuf,
    /// Compute query containing 32+ unique papers and patents with years, titles and Chinese and English texts.
    #[arg(long)]
    corpus: PathBuf,
    #[arg(long)]
    scratch: PathBuf,
    /// New file for aggregate metrics, never overwritten.
    #[arg(long)]
    report: PathBuf,
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u64).range(1..=9_007_199_254_740_991))]
    threads: u64,
    /// Also exercise the standalone ORT CPU pack (ort-cpu-x64).
    #[arg(long)]
    accelerated: bool,
}

fn source_counts(docs: &[Value]) -> Result<BTreeMap<&str, usize>> {
    let mut counts = BTreeMap::new();
    for doc in docs {
        let source = doc["source"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing source")?;
        *counts.entry(source).or_default() += 1;
    }
    Ok(counts)
}

fn rows<'a>(tables: &'a Value, key: &str) -> Result<&'a [Value]> {
    tables[key]
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("missing table {key}"))
}

fn verify(args: &Args) -> Result<Value> {
    ensure!(!args.report.try_exists()?, "choose a new report path");
    ensure!(
        args.model_dir.is_dir(),
        "pass a provisioned model directory"
    );
    let mut worker = args.exe.with_file_name("textflow-infer");
    if let Some(extension) = args.exe.extension() {
        worker.set_extension(extension);
    }
    let fingerprints = || -> Result<_> {
        Ok((
            file_digest(&args.exe)?,
            file_digest(&worker)?,
            file_digest(&args.corpus)?,
        ))
    };
    let files = fingerprints()?;
    let corpus = load(&args.corpus)?;
    let docs = corpus["documents"]
        .as_array()
        .context("expected a Compute query with documents")?;
    ensure!(
        docs.len() >= 32
            && checks::doc_ids(docs)?.len() == docs.len()
            && docs.iter().all(|d| d["raw_text"].is_string()),
        "use a scholarly query with 32+ unique documents"
    );
    let sources = source_counts(docs)?;
    let home = scratch(&args.scratch, "semantic-")?;
    let mut app = Release::new(args, home.path());
    let models = app.models()?;
    suites::cache(&mut app, docs)?;
    suites::chinese(&mut app, docs)?;
    examples::contracts(&mut app)?;
    suites::research(&mut app, docs, &sources)?;
    examples::bounded_cache(&mut app)?;
    examples::examples(&mut app)?;
    ensure!(
        app.used.len() == MODELS.len() && MODELS.iter().all(|&id| app.used.contains(id)),
        "unexpected model coverage"
    );
    ensure!(
        files == fingerprints()?,
        "build or corpus changed during test"
    );
    Ok(json!({
        "schema":1, "threads":args.threads, "compute_sha256":files.0, "infer_sha256":files.1,
        "corpus":{"rows":docs.len(),"sha256":files.2,"sources":sources},
        "models":models, "offline_import_verify_remove":true, "runs":app.runs
    }))
}

pub fn run(mut args: Args) -> Result<()> {
    args.exe = absolute(args.exe)?;
    args.model_dir = absolute(args.model_dir)?;
    args.corpus = absolute(args.corpus)?;
    args.scratch = absolute(args.scratch)?;
    let metrics = verify(&args)?;
    save_report(&args.report, &metrics)?;
    println!(
        "Passed {} scenarios across {} models. Metrics saved to {}",
        metrics["runs"].as_object().context("missing runs")?.len(),
        MODELS.len(),
        args.report.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::fs;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: Args,
    }

    #[test]
    fn parse_paths_and_reject_report_overwrite_before_launch() -> Result<()> {
        let flags = [
            "verify-semantic-release",
            "--exe",
            "not-installed.exe",
            "--model-dir",
            "models",
            "--corpus",
            "input.json",
            "--scratch",
            "some folder",
            "--report",
            "metrics.json",
        ];
        let mut args = Command::try_parse_from(flags)?.args;
        assert_eq!(args.threads, 6);
        assert!(!args.accelerated);
        assert!(Command::try_parse_from(flags.into_iter().chain(["--threads", "0"])).is_err());
        assert!(
            Command::try_parse_from(flags.into_iter().chain(["--accelerated"]))?
                .args
                .accelerated
        );
        let home = tempfile::tempdir()?;
        args.report = home.path().join("metrics.json");
        fs::write(&args.report, b"previous")?;
        assert!(
            verify(&args)
                .unwrap_err()
                .to_string()
                .contains("new report")
        );
        assert_eq!(fs::read(&args.report)?, b"previous");
        Ok(())
    }
}
