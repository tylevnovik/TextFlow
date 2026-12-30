//! Only whitelisted identifiers, digests and checked numbers reach the CSV.
//! Never copy paths, host details, predictions or unknown fields.
use super::{LEXICAL, MAX_SAFE, SEMANTIC, SIMILARITY, VARIANTS, decimal, metrics::median};
use crate::common::{load, root};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, fs, io::Write, path::PathBuf, sync::LazyLock};

#[derive(clap::Args)]
pub struct Args {
    /// New aggregate CSV. Existing files are never overwritten.
    #[arg(long)]
    out: PathBuf,
    #[arg(required = true, value_name = "REPORT.json")]
    reports: Vec<PathBuf>,
}

const METRICS: [&str; 8] = [
    "f1",
    "precision",
    "recall",
    "presentF1",
    "hitRate",
    "meanReturned",
    "lexicalOverlap",
    "meanMaxCosine",
];
const KEY: [&str; 14] = [
    "minLength",
    "candidates",
    "language",
    "model",
    "method",
    "run",
    "docs",
    "threads",
    "lexicalRepeats",
    "sourceSha256",
    "exeSha256",
    "engine",
    "revision",
    "modelSha256",
];

fn columns() -> Vec<String> {
    let mut names = "corpus,language,method,run,model,cache,lambda,minLength,candidates,threads,lexicalRepeats,docs,tokenCount,labels,presentLabels,eligible,coverage,pairs"
        .split(',').map(str::to_owned).collect::<Vec<_>>();
    for k in [5, 10] {
        names.extend(METRICS.map(|metric| format!("{metric}At{k}")));
    }
    names.extend(concat!(
        "pairedBaseline,deltaF1At10,normal95Low,normal95High,improved,worsened,",
        "singleEngineMedianMs,singleWallMedianMs,multiEngineMedianMs,multiWallMedianMs,",
        "engineMs,wallMs,singlePeakKiB,peakKiB,inferred,hits,uniqueCandidates,comparisons,",
        "gapCount,partialUnits,unmatchedTokens,engine,precision,revision,modelSha256,sourceSha256,exeSha256,tableSha256"
    ).split(',').map(str::to_owned));
    names
}

fn entries(value: &Value) -> Result<&Map<String, Value>> {
    value
        .as_object()
        .filter(|map| !map.is_empty())
        .context("expected a nonempty report section")
}

fn number(value: &Value, min: f64, max: f64) -> Result<f64> {
    value
        .as_f64()
        .filter(|x| x.is_finite() && (min..=max).contains(x))
        .context("invalid benchmark value")
}

fn count(value: &Value, min: u64, max: u64) -> Result<u64> {
    value
        .as_u64()
        .filter(|x| (min..=max).contains(x))
        .context("invalid benchmark count")
}

fn hex(value: &Value, len: usize) -> Result<&str> {
    value
        .as_str()
        .filter(|v| {
            v.len() == len
                && v.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .context("invalid hexadecimal fingerprint")
}

fn quality(row: &mut Value, run: &Value, runs: &Value, docs: u64) -> Result<()> {
    for k in [5, 10] {
        let metrics = &run[format!("at{k}")];
        ensure!(metrics["docs"] == docs, "inconsistent document count");
        for metric in METRICS {
            if metric != "f1" && metrics[metric].is_null() {
                continue;
            }
            let (min, max) = match metric {
                "meanReturned" => (0., k as f64),
                "meanMaxCosine" => (-1.00001, 1.00001),
                _ => (0., 1.),
            };
            row[format!("{metric}At{k}")] = number(&metrics[metric], min, max)?.into();
        }
    }
    let eligible = count(&run["at10"]["eligible"], 0, docs)?;
    row["eligible"] = eligible.into();
    row["coverage"] = number(&run["at10"]["coverage"], 0., 1.)?.into();

    // Resolve the paired reference in this exact corpus and experiment.
    let paired = &run["pairedAt10"];
    let baseline = if row["model"].is_null() {
        "tfidf".to_owned()
    } else {
        format!("{}_cold", row["method"].as_str().context("missing method")?)
    };
    if row["run"] == baseline {
        ensure!(paired.is_null(), "unexpected comparison on paired baseline");
        return Ok(());
    }
    let reference = &runs[&baseline]["at10"];
    ensure!(
        paired.is_object() && reference["docs"] == docs && reference["eligible"] == eligible,
        "missing or mismatched paired baseline"
    );
    row["pairedBaseline"] = baseline.into();
    let delta = number(&paired["delta"], -1., 1.)?;
    // The macro averages and the mean paired difference accumulate rounding
    // errors in a different order.
    ensure!(
        (number(&row["f1At10"], 0., 1.)? - number(&reference["f1"], 0., 1.)? - delta).abs()
            <= 1e-12,
        "F1 delta does not match paired baseline"
    );
    row["deltaF1At10"] = delta.into();
    if !paired["normal95"].is_null() {
        let interval = paired["normal95"]
            .as_array()
            .filter(|v| v.len() == 2)
            .context("invalid interval")?;
        row["normal95Low"] = number(&interval[0], f64::NEG_INFINITY, delta)?.into();
        row["normal95High"] = number(&interval[1], delta, f64::INFINITY)?.into();
    }
    let improved = count(&paired["improved"], 0, docs)?;
    row["improved"] = improved.into();
    row["worsened"] = count(&paired["worsened"], 0, docs - improved)?.into();
    Ok(())
}

fn timings(row: &mut Value, run: &Value, repeats: u64) -> Result<()> {
    for (prefix, key, peak) in [
        ("single", "singles", "singlePeakKiB"),
        ("multi", "trials", "peakKiB"),
    ] {
        let trials = run[key]
            .as_array()
            .filter(|v| v.len() == repeats as usize)
            .context("inconsistent timing samples")?;
        for (field, suffix) in [("engineMs", "EngineMedianMs"), ("wallMs", "WallMedianMs")] {
            let samples = trials
                .iter()
                .map(|t| number(&t[field], 0., MAX_SAFE as f64))
                .collect::<Result<_>>()?;
            row[format!("{prefix}{suffix}")] = median(samples)?.into();
        }
        let peaks = trials
            .iter()
            .filter(|t| !t["computePeakKiB"].is_null())
            .map(|t| count(&t["computePeakKiB"], 0, MAX_SAFE))
            .collect::<Result<Vec<_>>>()?;
        if let Some(max) = peaks.into_iter().max() {
            row[peak] = max.into();
        }
    }
    Ok(())
}

fn embedding(
    row: &mut Value,
    run: &Value,
    model: &Value,
    catalog: &[Value],
    method: &str,
    variant: &str,
) -> Result<()> {
    static ENGINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^rten/[0-9]+\.[0-9]+\.[0-9]+$").unwrap());
    ensure!(
        catalog.iter().any(|m| m["task"] == "embedding"
            && m["id"] == model["model"]
            && m["precision"] == model["precision"])
            && model["engine"].as_str().is_some_and(|s| ENGINE.is_match(s)),
        "invalid embedding metadata"
    );
    let (_, lambda) = VARIANTS
        .iter()
        .find(|&&(v, _)| v == variant)
        .context("unknown benchmark variant")?;
    let actual = run.get("lambda").context("missing MMR lambda")?;
    ensure!(
        if let Some(expected) = lambda {
            actual.as_f64() == Some(*expected)
        } else {
            actual.is_null()
        },
        "incorrect MMR lambda"
    );
    row["method"] = method.into();
    for key in ["model", "engine", "precision"] {
        row[key] = model[key].clone();
    }
    row["revision"] = hex(&model["revision"], 40)?.into();
    row["modelSha256"] = hex(&model["model_sha256"], 64)?.into();
    row["cache"] = if variant == "cold" { "cold" } else { "warm" }.into();
    row["lambda"] = actual.clone();
    for key in ["engineMs", "wallMs"] {
        row[key] = number(&run["stats"][key], 0., MAX_SAFE as f64)?.into();
    }
    if !run["stats"]["computePeakKiB"].is_null() {
        row["peakKiB"] = count(&run["stats"]["computePeakKiB"], 0, MAX_SAFE)?.into();
    }
    for key in ["inferred", "hits", "uniqueCandidates", "comparisons"] {
        if !run[key].is_null() {
            row[key] = count(&run[key], 0, MAX_SAFE)?.into();
        }
    }
    Ok(())
}

fn cells<'a>(
    row: &Value,
    keys: impl IntoIterator<Item = &'a str>,
    delimiter: &str,
) -> Result<String> {
    let cells = keys
        .into_iter()
        .map(|key| match &row[key] {
            Value::Null => Ok(String::new()),
            Value::String(s) if !s.contains([',', '\r', '\n', '"', '|']) => Ok(s.clone()),
            Value::Number(n) => Ok(decimal(n.as_f64().context("invalid number")?)),
            _ => anyhow::bail!("invalid summary cell {key}"),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(cells.join(delimiter))
}

fn summarize(reports: &[Value]) -> Result<String> {
    let catalog = load(root().join("crates/textflow-models/src/catalog.json"))?;
    let models = catalog.as_array().context("expected a model catalog")?;
    let columns = columns();
    let mut rows = BTreeMap::new();
    for report in reports {
        let mode = report["mode"].as_str().context("missing benchmark mode")?;
        ensure!(
            matches!(mode, "all" | "lexical" | "semantic"),
            "unknown benchmark mode"
        );
        let min_length = count(&report["minLength"], 1, 16)?;
        let threads = count(&report["threads"], 1, 32)?;
        let exe_hash = hex(&report["exeSha256"], 64)?;
        let candidates = count(&report["candidates"], 10, 256)?;
        let repeats = count(&report["lexicalRepeats"], 1, 30)?;
        for (lang, corpus) in entries(&report["corpora"])? {
            let source = match lang.as_str() {
                "en" => "Inspec",
                "zh" => "CSL",
                _ => anyhow::bail!("unknown corpus"),
            };
            let docs = count(&corpus["docs"], 1, 1000)?;
            let mut common = json!({
                "minLength": min_length, "threads": threads, "exeSha256": exe_hash, "language":lang, "corpus":source,
                "docs": docs, "tokenCount": count(&corpus["tokenCount"], 0, MAX_SAFE)?, "sourceSha256": hex(&corpus["sha"], 64)?
            });
            if !corpus["labels"].is_null() {
                let all = count(&corpus["labels"]["all"], docs, MAX_SAFE)?;
                common["labels"] = all.into();
                common["presentLabels"] = count(&corpus["labels"]["present"], 0, all)?.into();
            }
            for (name, run) in entries(&corpus["runs"])? {
                let mut row = common.clone();
                row["method"] = name.as_str().into();
                row["run"] = name.as_str().into();
                row["tableSha256"] = hex(&run["hash"], 64)?.into();
                let pairs = SIMILARITY.contains(&name.as_str());
                if let Some((method, variant)) =
                    name.split_once('_').filter(|(m, _)| SEMANTIC.contains(m))
                {
                    ensure!(mode != "lexical", "unexpected semantic run");
                    row["candidates"] = candidates.into();
                    embedding(&mut row, run, &report["embedding"], models, method, variant)?;
                } else {
                    ensure!(
                        mode != "semantic" && (pairs || LEXICAL.contains(&name.as_str())),
                        "unknown or misplaced benchmark run"
                    );
                    row["lexicalRepeats"] = repeats.into();
                    timings(&mut row, run, repeats)?;
                }
                if pairs {
                    ensure!(
                        run["pairedAt10"].is_null(),
                        "unexpected keyword comparison for similarity"
                    );
                    row["pairs"] = count(&run["pairs"], 1, 200)?.into();
                } else {
                    quality(&mut row, run, &corpus["runs"], docs)?;
                }
                for (src, dst) in [
                    ("gap_count", "gapCount"),
                    ("partial_units", "partialUnits"),
                    ("unmatched_tokens", "unmatchedTokens"),
                ] {
                    if !run["boundaries"][src].is_null() {
                        row[dst] = count(&run["boundaries"][src], 0, MAX_SAFE)?.into();
                    }
                }
                // Inactive settings, timings and table hashes never distinguish reruns.
                let key = cells(&row, KEY, "|")?;
                let line = cells(&row, columns.iter().map(String::as_str), ",")?;
                ensure!(rows.insert(key, line).is_none(), "duplicate benchmark row");
            }
        }
    }
    ensure!(!rows.is_empty(), "expected at least one benchmark report");
    Ok(format!(
        "{}\n{}\n",
        columns.join(","),
        rows.into_values().collect::<Vec<_>>().join("\n")
    ))
}

pub fn run(args: Args) -> Result<()> {
    ensure!(
        args.out
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
        "use a new CSV path"
    );
    let reports = args.reports.iter().map(load).collect::<Result<Vec<_>>>()?;
    let csv = summarize(&reports)?;
    let parent = args.out.parent().context("missing CSV directory")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(csv.as_bytes())?;
    tmp.persist_noclobber(args.out)
        .context("use a new CSV path")?;
    println!("Saved {} benchmark rows", csv.lines().count() - 1);
    Ok(())
}

#[cfg(test)]
#[path = "summary_tests.rs"]
mod tests;
