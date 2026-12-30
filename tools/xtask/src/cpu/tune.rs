//! Freeze one choice per engine before evaluating the held-out corpus.
use super::{
    Inputs,
    corpus::{Item, prepare},
    read_corpus,
    throughput::{Benchmark, Settings},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    inputs: Inputs,
    /// Path to textflow-worker-bench.
    #[arg(long)]
    bench: PathBuf,
    /// A distinct corpus for measuring the selected settings.
    #[arg(long)]
    validation: Option<PathBuf>,
    #[arg(long, default_value = "4,6,8")]
    threads: String,
    #[arg(long, default_value = "8,16,32")]
    batch: String,
    #[arg(long, default_value_t = 2)]
    rounds: usize,
    #[arg(long, default_value_t = 3)]
    repeats: usize,
}

fn grid(threads: &str, batches: &str) -> Result<Vec<(usize, usize)>> {
    fn numbers(text: &str, max: usize) -> Result<Vec<usize>> {
        let mut items = Vec::new();
        for token in text.split(',') {
            let n = token.parse::<usize>().context("expected an integer")?;
            ensure!(
                token.bytes().all(|b| b.is_ascii_digit())
                    && (1..=max).contains(&n)
                    && !items.contains(&n),
                "expected distinct integers in [1, {max}]"
            );
            items.push(n);
        }
        Ok(items)
    }
    let widths = numbers(batches, 64)?;
    Ok(numbers(threads, 256)?
        .into_iter()
        .flat_map(|threads| widths.iter().map(move |&batch| (threads, batch)))
        .collect())
}

fn disjoint(inputs: &[Item], validation: &[Item]) -> Result<()> {
    fn key(item: &Item) -> (&str, Option<&str>) {
        (&item.text, item.pair.as_deref())
    }
    let seen = inputs.iter().map(key).collect::<HashSet<_>>();
    ensure!(
        validation.iter().map(key).all(|k| !seen.contains(&k)),
        "validation repeats a tuning input"
    );
    Ok(())
}

fn verify(reports: &[Value], source: &Value) -> Result<()> {
    let rows = source["results"].as_array().context("missing results")?;
    let mut engines = HashSet::new();
    ensure!(
        source["results"][0]["backend"] == "rten"
            && rows
                .iter()
                .all(|r| r["backend"].as_str().is_some_and(|b| engines.insert(b))),
        "expected RTen followed by distinct backends"
    );
    for report in reports {
        ensure!(
            [
                "model",
                "fingerprint",
                "bench_sha256",
                "worker_sha256",
                "protocol",
                "order"
            ]
            .iter()
            .all(|&k| report[k] == source[k])
                && ["source_sha256", "corpus_sha256", "texts", "tokens"]
                    .iter()
                    .all(|&k| report[k] == reports[0][k]),
            "cannot mix workers, model versions or inputs"
        );
        let results = report["results"].as_array().context("missing results")?;
        ensure!(
            results.len() == rows.len()
                && results.iter().zip(rows).all(|(b, r)| [
                    "backend",
                    "engine",
                    "precision",
                    "activation_quantization"
                ]
                .iter()
                .all(|&k| b[k] == r[k])
                    && b["median_seconds"]
                        .as_f64()
                        .is_some_and(|s| s > 0. && s.is_finite())),
            "inconsistent engines or times"
        );
    }
    Ok(())
}

pub(super) fn select(trials: &[Value], validation: &[Value]) -> Result<Vec<Value>> {
    let source = trials.first().context("no trials")?;
    verify(trials, source)?;
    if let Some(held) = validation.first() {
        verify(validation, source)?;
        ensure!(
            held["corpus_sha256"] != source["corpus_sha256"],
            "identical validation corpus"
        );
    }
    let mut choices = Vec::new();
    let mut baseline = None;
    for (i, engine) in source["results"]
        .as_array()
        .context("missing results")?
        .iter()
        .enumerate()
    {
        // verify() already rejected null, zero and non-finite timings. Keep
        // the earliest setting when two observations are exactly equal.
        let seconds = |r: &Value| r["results"][i]["median_seconds"].as_f64().unwrap();
        let best = trials
            .iter()
            .fold(source, |a, b| if seconds(a) <= seconds(b) { a } else { b });
        let group = &best["results"][i]["group"];
        let mut choice = json!({"backend":engine["backend"],"engine":engine["engine"],"threads":best["threads"],
            "batch_size":best["batch"],"group":group,"tuning_per_second":best["texts"].as_f64().context("invalid texts")?/seconds(best)});
        if !validation.is_empty() {
            let held = validation
                .iter()
                .find(|r| {
                    r["threads"] == best["threads"]
                        && r["batch"] == best["batch"]
                        && &r["results"][i]["group"] == group
                })
                .context("missing validation at selected settings")?;
            let speed = held["texts"].as_f64().context("invalid texts")? / seconds(held);
            choice["validation_per_second"] = speed.into();
            choice["validation_speedup"] = (speed / *baseline.get_or_insert(speed)).into();
        }
        choices.push(choice);
    }
    Ok(choices)
}

pub fn run(args: Args) -> Result<()> {
    let (model, backends) = args.inputs.validate()?;
    let configs = grid(&args.threads, &args.batch)?;
    let corpus = |file: &Path| prepare(&read_corpus(file)?, &model, 16, "length");
    let train = corpus(&args.inputs.corpus)?;
    let held = args.validation.as_deref().map(corpus).transpose()?;
    if let Some(plan) = &held {
        disjoint(&train.items, &plan.items)?;
    }
    let benchmark = Benchmark {
        inputs: &args.inputs,
        bench: &args.bench,
        model: &model,
        backends: &backends,
    };
    let measure = |threads, batch, file: &Path, source: &Value, validate: bool| -> Result<Value> {
        let stage = if validate { "validation" } else { "tuning" };
        eprintln!("{stage} threads {threads} batch {batch}");
        let rounds = if validate {
            backends.len()
        } else {
            args.rounds
        };
        let result = benchmark.measure(
            file,
            Settings {
                threads,
                batch,
                rounds,
                repeats: args.repeats,
                order: "length",
                group: None,
                plain: false,
            },
        )?;
        ensure!(
            result["source_sha256"] == source["corpus_sha256"],
            "input changed during benchmark"
        );
        Ok(result)
    };
    let trials = configs
        .into_iter()
        .map(|(t, b)| measure(t, b, &args.inputs.corpus, &train.metadata, false))
        .collect::<Result<Vec<_>>>()?;
    let mut validation = Vec::new();
    if let (Some(file), Some(plan)) = (&args.validation, held) {
        let mut seen = HashSet::new();
        for choice in select(&trials, &[])? {
            let t = choice["threads"].as_u64().context("invalid threads")? as usize;
            let b = choice["batch_size"].as_u64().context("invalid batch")? as usize;
            if seen.insert((t, b)) {
                validation.push(measure(t, b, file, &plan.metadata, true)?);
            }
        }
    }
    let selected = select(&trials, &validation)?;
    let report =
        json!({"model":model.id,"selected":selected,"trials":trials,"validation":validation});
    args.inputs.report(&report, &report["selected"])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_checks_bounds_duplicates_and_order() {
        assert_eq!(
            grid("1,16", "8,64").unwrap(),
            [(1, 8), (1, 64), (16, 8), (16, 64)]
        );
        for s in ["", "1,", "1,01", "1.5", "0", "257", "1e2"] {
            assert!(grid(s, "8").is_err());
        }
        assert!(grid("6", "65").is_err());
    }
    #[test]
    fn held_out_sentences_and_pairs_must_be_distinct() {
        let item = |text: &str, pair: Option<&str>| Item {
            text: text.into(),
            pair: pair.map(String::from),
            query: None,
        };
        let inputs = [item("甲", None), item("乙", Some("丙"))];
        assert!(disjoint(&inputs, &[item("乙", None), item("乙", Some("丁"))]).is_ok());
        assert!(disjoint(&inputs, &inputs[..1]).is_err());
        assert!(disjoint(&inputs, &inputs[1..]).is_err());
    }
    fn trial(threads: usize, rt: usize, fast: usize, corpus: &str) -> Value {
        json!({"threads":threads,"batch":16,"worker_sha256":"worker","model":"test","fingerprint":"fp","texts":120,"tokens":720,
            "corpus_sha256":corpus,"source_sha256":corpus,"results":[
            {"backend":"rten","engine":"baseline","group":1,"median_seconds":rt},
            {"backend":"specialized","engine":"fast","group":threads,"median_seconds":fast}]})
    }
    #[test]
    fn validation_freezes_each_engines_choice_including_rten() -> Result<()> {
        let trials = [trial(2, 2, 3, "a"), trial(4, 4, 1, "a")];
        let mut held = [trial(2, 6, 1, "b"), trial(4, 1, 3, "b")];
        let choices = select(&trials, &held)?;
        for (i, t, group, training, validation, speedup) in
            [(0, 2, 1, 60., 20., 1.), (1, 4, 4, 120., 40., 2.)]
        {
            assert_eq!(choices[i]["threads"], t);
            assert_eq!(choices[i]["batch_size"], 16);
            assert_eq!(choices[i]["group"], group);
            assert_eq!(choices[i]["tuning_per_second"], training);
            assert_eq!(choices[i]["validation_per_second"], validation);
            assert_eq!(choices[i]["validation_speedup"], speedup);
        }
        assert_eq!(
            select(&[trial(2, 2, 3, "a"), trial(4, 2, 3, "a")], &[])?[1]["threads"],
            2
        );
        assert!(select(&trials, &held[1..]).is_err());
        assert!(select(&trials, &trials).is_err());
        held[1]["results"][1]["group"] = json!(1);
        assert!(select(&trials, &held).is_err());
        Ok(())
    }
    #[test]
    fn selection_rejects_mixed_workers_models_inputs_precisions_or_invalid_times() {
        let a = trial(2, 2, 3, "a");
        assert!(select(&[], &[]).is_err());
        for (k, v) in [
            ("model", json!("other")),
            ("worker_sha256", json!("other")),
            ("fingerprint", json!("other")),
            ("order", json!("source")),
            ("tokens", json!(17)),
            ("source_sha256", json!("other")),
            ("results", json!([])),
        ] {
            let mut b = a.clone();
            b[k] = v;
            assert!(select(&[a.clone(), b], &[]).is_err());
        }
        for (k, v) in [
            ("backend", json!("other")),
            ("engine", json!("other")),
            ("precision", json!("int8")),
            ("median_seconds", json!(0)),
            ("median_seconds", json!(null)),
            ("median_seconds", json!(-1)),
        ] {
            let mut b = trial(4, 2, 3, "a");
            b["results"][1][k] = v;
            assert!(select(&[a.clone(), b], &[]).is_err());
        }
    }
}
