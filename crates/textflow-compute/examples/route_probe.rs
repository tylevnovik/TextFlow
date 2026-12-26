//! Measure one saved multi-path request against the same paths submitted
//! independently. Decode and verification are outside the reported times.
//! The output contains only counters, timings and digests.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, io, path::Path};
use textflow_compute::{Options, Query, Report, analysis_outputs, analyze, exchange, result_key};

type Check = BTreeMap<String, (usize, [u8; 32])>;
fn digest(report: &Report) -> Result<Check> {
    exchange::sheets(&report.tables)?
        .into_iter()
        .map(|t| {
            Ok((
                t.key.to_owned(),
                (t.count, t.write_hashed_json(&mut io::sink())?),
            ))
        })
        .collect()
}

fn run(source: &Query, options: Options) -> Result<Report> {
    analyze(Query {
        stage: source.stage,
        documents: source.documents.clone(),
        rules: source.rules.clone(),
        options,
    })
}

fn independent(source: &Query) -> Result<(f64, f64, Check)> {
    let mut primary = source.options.clone();
    let branches = std::mem::take(&mut primary.text_routes);
    let first = run(source, primary)?;
    let mut ms = first.duration_ms;
    let mut prep = first.preparation_ms;
    let mut saved = digest(&first)?;
    drop(first);
    for (index, route) in branches.into_iter().enumerate() {
        let report = run(source, route.options)?;
        ms += report.duration_ms;
        prep += report.preparation_ms;
        let tables = digest(&report)?;
        let mut publish = |base: &str, local: usize, ordinal: usize| -> Result<()> {
            let row = tables
                .get(&result_key(base, local))
                .with_context(|| format!("missing {base}"))?;
            let target = result_key(base, ordinal);
            let old = saved.insert(target.clone(), *row);
            ensure!(
                old.is_none_or(|v| v.0 == 0),
                "multiple outputs mapped to {target}"
            );
            Ok(())
        };
        for key in ["filtered_documents", "audit_table"] {
            publish(key, 1, index + 2)?;
        }
        for out in route.outputs {
            for base in analysis_outputs(&out.binding.operator) {
                publish(base, out.local, out.binding.ordinal)?;
            }
        }
    }
    Ok((ms, prep, saved))
}

fn measure(source: &Query, independent_first: bool) -> Result<(Check, [f64; 4], usize)> {
    let combined = || -> Result<_> {
        let r = run(source, source.options.clone())?;
        let reused = r
            .routes
            .iter()
            .filter(|v| v.shared_from.is_some())
            .map(|v| v.reused)
            .sum::<usize>();
        Ok((r.duration_ms, r.preparation_ms, digest(&r)?, reused))
    };
    let (together, separate) = if independent_first {
        let a = independent(source)?;
        (combined()?, a)
    } else {
        (combined()?, independent(source)?)
    };
    let (ms, prep, check, hits) = together;
    for key in check.keys().chain(separate.2.keys()) {
        ensure!(
            check.get(key) == separate.2.get(key),
            "independent output differs for {key}"
        );
    }
    Ok((check, [ms, separate.0, prep, separate.1], hits))
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let path = args
        .next()
        .context("usage: route_probe request.json.gz [trials]")?;
    let n = args
        .next()
        .map(|s| s.to_string_lossy().parse::<usize>())
        .transpose()?
        .unwrap_or(5);
    ensure!(
        (1..=100).contains(&n) && args.next().is_none(),
        "expected 1 to 100 trials"
    );
    let query = exchange::load(Path::new(&path))?;
    ensure!(
        !query.options.text_routes.is_empty(),
        "request must have several text paths"
    );
    ensure!(
        query.options.table_steps.is_empty(),
        "choose a request without cross-path gates or joins"
    );
    let (baseline, _, hits) = measure(&query, false)?;
    let mut trials = Vec::new();
    for index in 0..n {
        let (check, times, reused) = measure(&query, index % 2 == 0)?;
        ensure!(baseline == check && reused == hits, "non-repeatable result");
        trials.push(times);
    }
    let median = |column: usize| {
        let mut a = trials.iter().map(|v| v[column]).collect::<Vec<_>>();
        a.sort_by(f64::total_cmp);
        (a[(n - 1) / 2] + a[n / 2]) * 0.5
    };
    use std::fmt::Write;
    let mut checksum = String::with_capacity(64);
    for byte in Sha256::digest(serde_json::to_vec(&baseline)?) {
        write!(&mut checksum, "{byte:02x}")?;
    }
    let info = json!({
        "columns":["combined_ms","separate_ms","combined_preparation_ms","separate_preparation_ms"],
        "threads":textflow_kernels::runtime::threads(),
        "warmup_pairs":1, "trials":trials,
        "median_ms":(0..4).map(median).collect::<Vec<_>>(),
        "tables":baseline.len(),"rows":baseline.values().map(|v|v.0).sum::<usize>(),
        "table_digest":checksum,"same_request_reuse":hits,
        "input_documents":query.documents.len(),"paths":query.options.text_routes.len()+1
    });
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}
