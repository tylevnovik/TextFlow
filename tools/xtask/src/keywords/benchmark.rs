//! Benchmark the public Compute executable against the pinned CSL and Inspec
//! test sets. Temporary vectors and per-document predictions stay local.
use super::{
    LEXICAL, SEMANTIC, SIMILARITY, VARIANTS, decimal,
    metrics::{Baseline, Document, Record, load_corpus, median},
};
use crate::common::{capture_with_peak, digest, file_digest, isolated, save_report, scratch};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf, absolute},
    time::{Duration, Instant},
};
use sysinfo::System;

const DATASETS: [(&str, &str, &str); 2] = [
    (
        "zh",
        "csl.tsv",
        "5337bc382d7d96005a1cfec3d7370057f2470aba3ef72f9c1cd642865c1c4847",
    ),
    (
        "en",
        "inspec.jsonl",
        "61cdc164c41e27da57264626071e46a01a5c26041b37a1e11b9af0fe4691fb6c",
    ),
];

#[derive(clap::Args)]
pub struct Args {
    /// Path to the Compute executable under test.
    #[arg(long)]
    exe: PathBuf,
    /// Directory containing the selected test set(s).
    #[arg(long)]
    data: PathBuf,
    /// Local model library, required unless running lexical methods only.
    #[arg(long)]
    model_dir: Option<PathBuf>,
    /// New aggregate JSON report.
    #[arg(long)]
    out: PathBuf,
    /// Parent directory for temporary workspaces and vector caches.
    #[arg(long)]
    scratch: PathBuf,
    /// Compute worker budget, from 1 to 32.
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u32).range(1..=32))]
    threads: u32,
    /// Repetitions per thread count for lexical and similarity methods.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=30))]
    repeats: u32,
    #[arg(long, default_value = "all", value_parser = ["lexical","semantic","all"])]
    mode: String,
    /// Use the first N documents per selected corpus.
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=1000))]
    limit: u32,
    /// Maximum semantic candidates per document, from 10 to 256.
    #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u32).range(10..=256))]
    candidates: u32,
    /// Identifier of an available local embedding model.
    #[arg(long, default_value = "multilingual-e5-small")]
    model: String,
    #[arg(long, default_value = "both", value_parser = ["zh", "en", "both"])]
    language: String,
    /// Minimum token length for the initial tokenization.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=16))]
    min_length: u32,
}

#[derive(Serialize)]
struct Query<'a> {
    stage: &'static str,
    documents: Vec<&'a Document>,
    options: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    preparation_ms: f64,
    analysis_ms: f64,
    engine_ms: f64,
    wall_ms: f64,
    parallelism: u64,
    #[serde(rename = "computePeakKiB")]
    compute_peak_kib: Option<u64>,
}

struct Experiment<'a> {
    args: &'a Args,
    home: &'a Path,
    records: Vec<Record>,
}

fn numeric(value: &Value) -> Result<f64> {
    value
        .as_f64()
        .filter(|x| x.is_finite())
        .context("missing or invalid measurement")
}

impl Experiment<'_> {
    fn compute(
        &self,
        mut options: Value,
        threads: u32,
        cache: Option<&Path>,
        stage: &'static str,
    ) -> Result<(Value, Stats)> {
        for field in ["frequency", "term_document", "term_year", "cooccurrence"] {
            options[field] = false.into();
        }
        let stdin = serde_json::to_vec(&Query {
            stage,
            documents: self.records.iter().map(|record| &record.input).collect(),
            options,
        })?;
        let mut cmd = isolated(self.home, &self.args.exe);
        cmd.arg("--threads").arg(threads.to_string());
        if let Some(dir) = &self.args.model_dir {
            cmd.env("TEXTFLOW_MODEL_DIR", dir);
        }
        if let Some(cache) = cache {
            cmd.arg("--vector-cache").arg(cache);
        }
        let start = Instant::now();
        let (output, peak) = capture_with_peak(&mut cmd, Some(&stdin), Duration::from_secs(1800))?;
        let wall_ms = start.elapsed().as_secs_f64() * 1000.;
        ensure!(
            output.status.success(),
            "Compute failed: {}",
            String::from_utf8_lossy(&output.stderr[output.stderr.len().saturating_sub(800)..])
        );
        let report: Value = serde_json::from_slice(&output.stdout)?;
        let parallelism = report["parallelism"]
            .as_u64()
            .context("missing parallelism")?;
        ensure!(
            report["document_count"] == self.records.len()
                && (1..=u64::from(threads)).contains(&parallelism),
            "document or thread count mismatch"
        );
        let stats = Stats {
            preparation_ms: numeric(&report["preparation_ms"])?,
            analysis_ms: numeric(&report["vectors_ms"])?,
            engine_ms: numeric(&report["duration_ms"])?,
            wall_ms,
            parallelism,
            compute_peak_kib: peak,
        };
        Ok((report, stats))
    }

    fn prepare(&mut self, file: &str, sha: &str) -> Result<Value> {
        let options = json!({"include_tokens": true, "min_token_length":self.args.min_length});
        let (mut report, stats) = self.compute(options, self.args.threads, None, "raw")?;
        let tokens = report["tables"]["filtered_documents"]
            .as_array_mut()
            .context("missing filtered documents")?;
        ensure!(
            tokens.len() == self.records.len(),
            "missing tokenized documents"
        );
        let (mut all, mut present) = (0, 0);
        for (record, row) in self.records.iter_mut().zip(tokens) {
            ensure!(
                row["doc_id"] == record.input.doc_id,
                "changed document order"
            );
            record.input.filtered_tokens =
                Some(serde_json::from_value(row["filtered_tokens"].take())?);
            all += record.all.len();
            present += record.present.len();
        }
        Ok(json!({
            "file":file, "sha":sha, "docs":self.records.len(), "labels":{"all":all, "present":present},
            "tokenCount":report["token_count"], "tokenization":stats, "runs":{}
        }))
    }

    fn lexical(&self, runs: &mut Value) -> Result<()> {
        let mut baseline = Baseline::default();
        for name in LEXICAL.into_iter().chain(SIMILARITY) {
            let pairs = SIMILARITY.contains(&name);
            let (options, table, expected) = if pairs {
                (
                    json!({"similarity":true,"similarity_method":name,"min_similarity":0.01,"similarity_top_k":200}),
                    "similarity_table",
                    format!("sparse_{name}_top_k"),
                )
            } else {
                (
                    json!({"keyword_method":name,"keywords":true,"top_k_per_doc":10,"top_k_project":100}),
                    "keyword_result",
                    format!("{name}_keywords"),
                )
            };
            let mut result = Value::Null;
            let (mut singles, mut trials) = (vec![], vec![]);
            for i in 0..self.args.repeats {
                // Alternate order so one thread count does not always run first.
                for single in [i % 2 == 0, i % 2 != 0] {
                    let threads = if single { 1 } else { self.args.threads };
                    let (r, stats) = self.compute(options.clone(), threads, None, "filtered")?;
                    let rows = r["tables"][table]
                        .as_array()
                        .filter(|v| !v.is_empty())
                        .context("empty result table")?;
                    let batches = r["batches"].as_array().context("missing batches")?;
                    ensure!(
                        batches.iter().any(|v| v == &expected),
                        "unexpected algorithm {name}"
                    );
                    ensure!(
                        pairs || name == "tfidf" || !batches.iter().any(|v| v == "tfidf"),
                        "unused matrix"
                    );
                    let hash = table_hash(rows)?;
                    if result.is_null() {
                        result = if pairs {
                            check_pairs(name, &self.records, rows)?;
                            json!({"pairs":rows.len()})
                        } else {
                            baseline.quality(rows, &self.records)?
                        };
                        result["hash"] = hash.into();
                        if let Some(bounds) =
                            r.pointer("/operations/keyword_extraction/details/boundaries")
                        {
                            result["boundaries"] = bounds.clone();
                        }
                    } else {
                        ensure!(result["hash"] == hash, "non-deterministic results: {name}");
                    }
                    if single {
                        singles.push(stats);
                    } else {
                        trials.push(stats);
                    }
                }
            }
            result["singleMedianMs"] =
                median(singles.iter().map(|s| s.engine_ms).collect())?.into();
            result["medianMs"] = median(trials.iter().map(|s| s.engine_ms).collect())?.into();
            result["peakKiB"] = json!(trials.iter().filter_map(|s| s.compute_peak_kib).max());
            result["singles"] = serde_json::to_value(singles)?;
            result["trials"] = serde_json::to_value(trials)?;
            println!(
                "{name} ms {} F1@10 {}",
                result["medianMs"], result["at10"]["f1"]
            );
            runs[name] = result;
        }
        Ok(())
    }

    fn semantic(&self, runs: &mut Value, embedding: &mut Value) -> Result<()> {
        let model = &self.args.model;
        for name in SEMANTIC {
            let cache = self.home.join(format!("vectors-{name}"));
            let mut baseline = Baseline::default();
            let (mut reference, mut first) = (String::new(), String::new());
            for (variant, lambda) in VARIANTS {
                let cold = variant == "cold";
                let options = json!({"semantic":{"backend":"rten","embedding":{"model":model,"export_vectors":false},
                    "analysis":{"keywords":true,"keyword_method":name,"keyword_k":10,
                    "candidate_limit":self.args.candidates,"mmr":lambda.is_some(),"mmr_lambda":lambda.unwrap_or(0.7)}}});
                let (report, stats) =
                    self.compute(options, self.args.threads, Some(&cache), "filtered")?;
                let rows = report["tables"]["semantic_keywords"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .context("missing semantic keywords")?;
                let audit = &report["operations"]["semantic_embedding"]["details"];
                let info = &audit["analysis"]["keywords"];
                ensure!(
                    info["keyword_method"].as_str().unwrap_or("keybert") == name
                        && info["mmr"].as_bool().unwrap_or(false) == lambda.is_some()
                        && lambda.is_none_or(|weight| info["mmr_lambda"].as_f64() == Some(weight)),
                    "incorrect semantic method"
                );
                let batches = audit["batches"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .context("missing semantic batches")?;
                let (inferred, hits) = check_cache(batches, model, cold)?;
                let (hash, top) = semantic_hashes(rows, lambda)?;
                if cold {
                    let meta = &batches[0];
                    *embedding = json!({"model":model,"model_sha256":meta["model_sha256"],"revision":meta["revision"],
                        "engine":meta["engine"],"precision":meta["precision"]});
                    first = top;
                    reference = hash.clone();
                } else {
                    ensure!(
                        first == top && (variant.starts_with("mmr") || reference == hash),
                        "cache or lambda=1 changed selection"
                    );
                }
                let mut result = baseline.quality(rows, &self.records)?;
                result["stats"] = serde_json::to_value(&stats)?;
                result["hash"] = hash.into();
                result["inferred"] = inferred.into();
                result["hits"] = hits.into();
                result["lambda"] = json!(lambda);
                result["uniqueCandidates"] = info["unique_candidates"].clone();
                result["comparisons"] = info["mmr_comparisons"].as_u64().unwrap_or_default().into();
                if let Some(bounds) = info.pointer("/content_embedding/boundaries") {
                    result["boundaries"] = bounds.clone();
                }
                println!(
                    "{name} {variant} ms {} F1@10 {}",
                    stats.engine_ms, result["at10"]["f1"]
                );
                runs[format!("{name}_{variant}")] = result;
            }
        }
        Ok(())
    }
}

fn check_pairs(method: &str, records: &[Record], rows: &[Value]) -> Result<()> {
    let mut sets = HashMap::new();
    if method != "cosine" {
        for record in records {
            let tokens = record
                .input
                .filtered_tokens
                .as_ref()
                .context("missing tokens")?;
            let set: HashSet<_> = tokens.iter().flat_map(|s| s.split_whitespace()).collect();
            sets.insert(record.input.doc_id.as_str(), set);
        }
    }
    let mut previous = 1.;
    for row in rows {
        let similarity = numeric(&row["similarity"])?;
        ensure!(
            row["similarity_method"] == method && (0.01..=previous).contains(&similarity),
            "invalid pair ranking"
        );
        previous = similarity;
        if method != "cosine" {
            let tokens = |field: &str| {
                row[field]
                    .as_str()
                    .and_then(|id| sets.get(id))
                    .context("unmatched similarity document")
            };
            let (a, b) = (tokens("doc_id_a")?, tokens("doc_id_b")?);
            let common = a.intersection(b).count();
            let expected = if method == "dice" {
                2. * common as f64 / (a.len() + b.len()) as f64
            } else {
                common as f64 / (a.len() + b.len() - common) as f64
            };
            ensure!(
                (similarity - expected).abs() <= 5.00001e-7,
                "wrong set similarity"
            );
        }
    }
    Ok(())
}

fn check_cache(batches: &[Value], model: &str, cold: bool) -> Result<(u64, u64)> {
    let (mut inferred, mut hits) = (0u64, 0u64);
    for batch in batches {
        let count = batch["inferred"]
            .as_u64()
            .context("missing inference count")?;
        ensure!(
            batch["model"] == model
                && batch["cache_warning"].is_null()
                && (count == 0
                    || batch["engine"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("rten/"))),
            "model or cache mismatch"
        );
        inferred += count;
        hits += batch["cache_hits"].as_u64().context("missing cache hits")?;
    }
    ensure!(
        if cold {
            inferred > 0 && hits == 0
        } else {
            inferred == 0 && hits > 0
        },
        "unexpected cache behavior"
    );
    Ok((inferred, hits))
}

fn semantic_hashes(rows: &[Value], lambda: Option<f64>) -> Result<(String, String)> {
    let mut selection = vec![];
    let mut first = vec![];
    for row in rows {
        let (id, term, rank, score) = (&row["doc_id"], &row["term"], &row["rank"], &row["score"]);
        selection.push([id, term, rank, score]);
        if rank == 1 {
            first.push([id, term, score]);
        }
        if let Some(weight) = lambda {
            let similarity = numeric(&row["max_similarity"])?;
            let expected = weight * numeric(score)? - (1. - weight) * similarity;
            ensure!(
                (-1.00001..=1.00001).contains(&similarity)
                    && (numeric(&row["mmr_score"])? - expected).abs() < 1e-6,
                "incorrect MMR score"
            );
        }
    }
    Ok((table_hash(&selection)?, table_hash(&first)?))
}

// Keep insertion order and the historical compact numeric representation.
fn table_hash<T: Serialize + ?Sized>(table: &T) -> Result<String> {
    struct TableFormatter;
    impl serde_json::ser::Formatter for TableFormatter {
        fn write_f64<W: ?Sized + io::Write>(
            &mut self,
            writer: &mut W,
            value: f64,
        ) -> io::Result<()> {
            writer.write_all(decimal(value).as_bytes())
        }
    }
    let mut bytes = vec![];
    table.serialize(&mut serde_json::Serializer::with_formatter(
        &mut bytes,
        TableFormatter,
    ))?;
    Ok(digest(bytes))
}

pub fn run(mut args: Args) -> Result<()> {
    ensure!(
        args.mode == "lexical" || args.model_dir.is_some(),
        "missing --model-dir"
    );
    ensure!(!args.out.try_exists()?, "use a new report path");
    args.exe = absolute(args.exe)?;
    args.model_dir = args.model_dir.map(absolute).transpose()?;
    let mut system = System::new();
    system.refresh_cpu_list(sysinfo::CpuRefreshKind::everything());
    let mut report = json!({
        "mode":args.mode, "threads":args.threads, "lexicalRepeats":args.repeats, "candidates":args.candidates,
        "limit":args.limit, "minLength":args.min_length, "exeSha256":file_digest(&args.exe)?,
        "host":{"cpu":system.cpus().first().map(|cpu| cpu.brand().trim()),"logicalCPUs":system.cpus().len(),
            "os":env::consts::OS,"arch":env::consts::ARCH,"xtask":env!("CARGO_PKG_VERSION")},
        "corpora":{}
    });
    for (lang, file, sha) in DATASETS {
        if args.language != "both" && args.language != lang {
            continue;
        }
        let temp = scratch(&args.scratch, &format!("keyword-{lang}-"))?;
        let bytes = fs::read(args.data.join(file)).with_context(|| format!("reading {file}"))?;
        ensure!(
            digest(&bytes) == sha,
            "verify benchmark source bytes for {file}"
        );
        let mut records = load_corpus(lang, std::str::from_utf8(&bytes)?)?;
        records.truncate(args.limit as usize);
        let mut experiment = Experiment {
            args: &args,
            home: temp.path(),
            records,
        };
        let mut corpus = experiment.prepare(file, sha)?;
        println!("{lang} {} {}", corpus["docs"], corpus["tokenCount"]);
        if args.mode != "semantic" {
            experiment.lexical(&mut corpus["runs"])?;
        }
        if args.mode != "lexical" {
            experiment.semantic(&mut corpus["runs"], &mut report["embedding"])?;
        }
        report["corpora"][lang] = corpus;
    }
    save_report(args.out, &report)
}

#[cfg(test)]
#[path = "benchmark_tests.rs"]
mod tests;
