//! A fixed synthetic throughput probe for the three-pass similarity path.
//! Compatible with dd60616. No input files, model weights or project storage.
//! Commands: TEXTFLOW_THREADS=1 or 6, then pass_probe [trials] [documents].
use anyhow::{Result, ensure};
use serde_json::json;
use std::{env, io, time::Instant};
use textflow_compute::{
    AnalysisBinding, AnalysisPass, BranchCache, Document, Options, Query, Report, RunControl,
    Snapshot, Stage, analyze, fingerprint,
};

const WIDTH: usize = 96;
const BASE: [usize; 3] = [32, 64, 96];
const CASES: [(&str, [usize; 3], usize); 4] = [
    ("cold", BASE, 0),
    ("all_hit", BASE, 3),
    ("one_pending", [32, 48, 96], 2),
    ("two_pending", [40, 56, 96], 1),
];

fn query(documents: &[Document], limits: [usize; 3]) -> Query {
    let pass = |limit| Options {
        frequency: false,
        term_document: false,
        term_year: false,
        cooccurrence: false,
        similarity: true,
        similarity_top_k: limit,
        min_similarity: 0.01,
        ..Default::default()
    };
    let mut options = pass(limits[0]);
    for (i, limit) in limits.into_iter().enumerate().skip(1) {
        options.analysis_passes.push(AnalysisPass {
            options: pass(limit),
            bindings: vec![AnalysisBinding {
                node_id: format!("similarity-{i}"),
                operator: "similarity_analysis".to_string(),
                ordinal: i + 1,
                label: format!("Top {limit}"),
            }],
        });
    }
    Query {
        stage: Stage::Filtered,
        documents: documents.to_vec(),
        options,
        ..Default::default()
    }
}

// Verify canonical inputs, ordered typed results, cluster data and per-node
// audit. Physical work and elapsed times legitimately differ across schedules.
fn digest(mut report: Report) -> Result<String> {
    report.operations.remove("shared_tfidf");
    for op in report.operations.values_mut() {
        op.duration_ms = 0.;
    }
    fingerprint(&(
        report.input_sha256,
        report.tables,
        report.clusters,
        report.operations,
        report.document_count,
        report.token_count,
    ))
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let trials = args
        .next()
        .map(|v| v.parse::<usize>())
        .transpose()?
        .unwrap_or(5);
    let size = args
        .next()
        .map(|v| v.parse::<usize>())
        .transpose()?
        .unwrap_or(1_024);
    ensure!(
        (1..=100).contains(&trials) && (64..=16_384).contains(&size) && args.next().is_none(),
        "usage: pass_probe [trials: 1..100] [documents: 64..16384]"
    );
    let documents = (0..size)
        .map(|i| Document {
            doc_id: format!("doc-{i:05}"),
            filtered_tokens: Some(
                (0..WIDTH)
                    .map(|j| format!("term-{}", (i * 23 + j * 31 + (i % 19) * j) % 4093))
                    .collect(),
            ),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let mut results = Vec::new();
    for (name, limits, expected_hits) in CASES {
        let expected = digest(analyze(query(&documents, limits))?)?;
        let mut times = Vec::with_capacity(trials);
        let mut readers = Vec::with_capacity(trials);
        let mut overlaps = Vec::with_capacity(trials);
        let mut budgets = Vec::with_capacity(trials);
        for repeat in 0..=trials {
            // A new cache isolates each observation. Seed outside the timer
            // so a partial miss cannot become a full hit on later trials.
            let cache = BranchCache::default();
            if expected_hits > 0 {
                let seed = Snapshot::capture(query(&documents, BASE), io::sink())?;
                let write = RunControl::default().with_branch_cache(&cache, "seed", false);
                seed.analyze_cancellable(None, &write, |_, _| {})?;
            }
            let input = Snapshot::capture(query(&documents, limits), io::sink())?;
            let control = RunControl::default().with_branch_cache(&cache, "probe", true);
            let start = Instant::now();
            let report = input.analyze_cancellable(None, &control, |_, _| {})?;
            let ms = start.elapsed().as_secs_f64() * 1_000.;
            ensure!(
                report.checkpoints.len() == expected_hits
                    && report.checkpoints.values().all(|source| source == "seed"),
                "{name}: unexpected cache ownership"
            );
            if repeat > 0 {
                times.push(ms);
                readers.push(
                    report
                        .operations
                        .get("shared_tfidf")
                        .and_then(|stage| stage.details["readers"].as_u64())
                        .unwrap_or(0),
                );
                overlaps.push(report.parallel_branches);
                budgets.push(report.parallelism);
            }
            ensure!(
                digest(report)? == expected,
                "{name}: results diverged from a fresh analysis"
            );
        }
        let mut sorted = times.clone();
        sorted.sort_by(f64::total_cmp);
        let median = (sorted[(trials - 1) / 2] + sorted[trials / 2]) * 0.5;
        results.push(json!({
            "case":name, "hits":expected_hits, "shared_matrix_readers":readers,
            "parallel_branches":overlaps, "worker_budgets":budgets,
            "median_ms":median, "trials_ms":times, "result_sha256":expected,
        }));
    }
    let output = json!({
        "threads":textflow_kernels::runtime::threads(),
        "documents":size,"tokens_per_document":WIDTH,
        "warmups_per_case":1,"trials":trials,"results":results,
    });
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
