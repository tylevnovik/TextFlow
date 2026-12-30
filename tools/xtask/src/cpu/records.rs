//! Offline checks on published benchmark records.
use super::{throughput::median, tune::select};
use crate::common::{load, root};
use serde_json::{Value, json};
use std::collections::HashSet;

fn report(name: &str) -> Value {
    load(root().join(format!(
        "tools/inference-bench/results/cpu-{name}-windows-x64.json"
    )))
    .unwrap()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn entries(v: &Value) -> &serde_json::Map<String, Value> {
    v.as_object().unwrap()
}
fn number(v: &Value) -> f64 {
    v.as_f64().unwrap()
}
fn close(actual: &Value, expected: f64, digits: i32) {
    assert!(
        (number(actual) - expected).abs() < 0.5 * 10f64.powi(-digits),
        "{actual} != {expected}"
    );
}
fn recorded_median(values: &Value) -> f64 {
    median(list(values).iter().map(number).collect())
}
fn hot(row: &Value) -> f64 {
    median(
        list(&row["passes_seconds"])
            .iter()
            .flat_map(list)
            .map(number)
            .collect(),
    )
}

#[test]
fn quality_and_speed_measurements_use_identical_worker_and_input() {
    let quality = report("quality");
    let speed = report("speed");
    let worker = &speed["compute"]["worker_sha256"];
    assert!(
        regex::Regex::new("^[a-f0-9]{64}$")
            .unwrap()
            .is_match(worker.as_str().unwrap())
    );
    for q in entries(&quality["workloads"]).values() {
        assert_eq!(q["worker_sha256"], *worker);
        assert_eq!(
            quality["samples"][q["sample"].as_str().unwrap()],
            json!({"rows":q["records"],"sha256":q["corpus_sha256"]})
        );
        for row in list(&q["results"]) {
            assert_eq!(row["tokens"], q["results"][0]["tokens"]);
            if let Some(g) = row.get("grouped") {
                assert_eq!(g["changed_rows"], 0);
            }
            if let Some(checks) = row.get("stability")
                && row["backend"].as_str().unwrap().starts_with("specialized")
            {
                let observed = list(checks)
                    .iter()
                    .map(|s| json!([s["batch"], s["threads"], s["changed_rows"]]))
                    .collect::<Vec<_>>();
                assert_eq!(
                    observed,
                    [json!([1, q["threads"], 0]), json!([q["batch"], 1, 0])]
                );
            }
        }
    }
    for (name, run) in entries(&speed["workloads"]) {
        let q = &quality["workloads"][name];
        for k in [
            "worker_sha256",
            "model",
            "fingerprint",
            "protocol",
            "threads",
            "batch",
            "order",
            "sample",
        ] {
            assert_eq!(run[k], q[k]);
        }
        assert_eq!(run["source_sha256"], q["corpus_sha256"]);
        assert_eq!(run["texts"], q["inputs"]);
        assert_eq!(run["tokens"], q["results"][0]["tokens"]);
        assert_eq!(list(&run["results"]).len(), list(&q["results"]).len());
        for (i, row) in list(&run["results"]).iter().enumerate() {
            assert_eq!(row["engine"], q["results"][i]["engine"]);
            let group = &q["results"][i]["grouped"];
            assert_eq!(row["group"], *group.get("group").unwrap_or(&json!(1)));
            assert_eq!(
                row["reply_format"],
                *group.get("reply_format").unwrap_or(&json!("json"))
            );
            assert_eq!(
                row["frames_per_pass"],
                *group.get("frames").unwrap_or(&q["batches"])
            );
            for peak in list(&row["memory_bytes"]) {
                assert!(number(&peak["peak"]) >= number(&peak["end"]));
                assert!(number(&peak["peak"]) >= number(&peak["ready_peak"]));
                assert!(number(&peak["ready_peak"]) >= number(&peak["ready"]));
            }
        }
    }
}

#[test]
fn published_cpu_speedups_exclude_the_first_pass() {
    let speed = report("speed");
    let tuning = report("tuning");
    for workloads in
        std::iter::once(&speed["workloads"]).chain(entries(&tuning["variants"]).values())
    {
        for (name, run) in entries(workloads) {
            let original = &speed["workloads"][name];
            for k in [
                "worker_sha256",
                "bench_sha256",
                "source_sha256",
                "model",
                "fingerprint",
                "texts",
                "tokens",
            ] {
                assert_eq!(run[k], original[k]);
            }
            if run["order"] == original["order"] {
                assert_eq!(run["corpus_sha256"], original["corpus_sha256"]);
            }
            let base = list(&run["results"])
                .iter()
                .find(|r| r["backend"] == "rten")
                .unwrap();
            for row in list(&run["results"]) {
                let passes = list(&row["passes_seconds"]);
                assert_eq!(passes.len(), list(&run["orders"]).len());
                for pass in passes {
                    assert_eq!(list(pass).len(), run["repeats"].as_u64().unwrap() as usize);
                    assert!(list(pass).iter().all(|t| number(t) > 0.));
                }
                let t = hot(row);
                close(&row["median_seconds"], t, 9);
                close(&row["texts_per_second"], number(&run["texts"]) / t, 6);
                close(&row["tokens_per_second"], number(&run["tokens"]) / t, 6);
                close(&row["speedup"], number(&base["median_seconds"]) / t, 9);
                close(
                    &row["median_startup_ms"],
                    recorded_median(&row["startup_ms"]),
                    6,
                );
                let first = list(&row["startup_ms"])
                    .iter()
                    .enumerate()
                    .map(|(i, ms)| number(ms) + number(&row["warmup_seconds"][i]) * 1000.)
                    .collect();
                close(&row["first_pass_ms"], median(first), 6);
            }
        }
    }
}

#[test]
fn compute_measurements_account_for_all_documents_without_cache_hits() {
    let quality = report("quality");
    let speed = report("speed");
    let compute = &speed["compute"];
    assert_eq!(
        compute["source_sha256"],
        quality["samples"]["pairs-2048"]["sha256"]
    );
    let checked = &compute["group_check"]["results"];
    assert_eq!(
        checked["rten"]["table_sha256"],
        checked["rten_parallel"]["table_sha256"]
    );
    for (k, expected) in [("rten", 8), ("rten_parallel", 3), ("specialized", 2)] {
        assert_eq!(checked[k]["groups"], expected);
    }
    for case in list(&compute["cases"]) {
        let results = &case["results"];
        for row in entries(results).values() {
            assert_eq!(row["cache_hits"], 0);
            assert_eq!(row["truncated"], 0);
            assert_eq!(row["inputs"], case["rows"]);
            assert_eq!(
                number(&row["inferred"]) + number(&row["repeated"]),
                number(&case["rows"])
            );
            assert_eq!(
                row["model_sha256"],
                speed["workloads"]["bge"]["fingerprint"]
            );
            assert_eq!(list(&row["wall_ms"]).len(), list(&compute["orders"]).len());
            close(&row["median_ms"], recorded_median(&row["wall_ms"]), 6);
            close(
                &row["speedup"],
                number(&results["rten"]["median_ms"]) / number(&row["median_ms"]),
                9,
            );
        }
    }
}

#[test]
fn selected_settings_are_applied_to_distinct_inputs() {
    let speed = report("speed");
    let tuning = report("tuning");
    let samples = entries(&tuning["external_cpu_samples"]);
    assert_eq!(samples.len(), 56);
    for values in samples.values() {
        let (last, others) = list(values).split_last().unwrap();
        assert!(number(last) <= 2.5 && others.iter().all(|n| number(n) > 2.5));
    }
    for (name, validation) in entries(&tuning["validation"]) {
        let base = &speed["workloads"][name];
        assert_ne!(validation["source_sha256"], base["source_sha256"]);
        assert_eq!(
            validation["worker_sha256"],
            speed["compute"]["worker_sha256"]
        );
        assert_eq!(validation["fingerprint"], base["fingerprint"]);
        let candidates = list(&validation["candidates"])
            .iter()
            .map(|tag| {
                if tag == "bulk" {
                    base.clone()
                } else {
                    tuning["variants"][tag.as_str().unwrap()][name].clone()
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(candidates.len(), 22);
        assert_eq!(
            candidates
                .iter()
                .map(|r| (&r["threads"], &r["batch"]))
                .collect::<HashSet<_>>()
                .len(),
            22
        );
        let settings = select(&candidates, &[]).unwrap();
        for (i, row) in list(&validation["results"]).iter().enumerate() {
            for k in ["backend", "group", "threads"] {
                assert_eq!(settings[i][k], row[k]);
            }
            assert_eq!(settings[i]["batch_size"], row["batch"]);
            let chosen = candidates
                .iter()
                .min_by(|a, b| {
                    number(&a["results"][i]["median_seconds"])
                        .total_cmp(&number(&b["results"][i]["median_seconds"]))
                })
                .unwrap();
            for k in ["threads", "batch"] {
                assert_eq!(row[k], chosen[k]);
            }
            for k in ["engine", "group"] {
                assert_eq!(row[k], chosen["results"][i][k]);
            }
            assert_eq!(
                row["quality"]["tokens"],
                validation["results"][0]["quality"]["tokens"]
            );
            let duration = hot(row);
            close(
                &row["texts_per_second"],
                number(&validation["texts"]) / duration,
                6,
            );
            close(
                &row["speedup"],
                number(&validation["results"][0]["median_seconds"]) / duration,
                9,
            );
        }
    }
    for selection in entries(&tuning["group_selection"]).values() {
        let orders = list(&selection["orders"]);
        assert!(list(&orders[0]).iter().eq(list(&orders[1]).iter().rev()));
        for (group, run) in entries(&selection["groups"]) {
            assert!(group.parse::<f64>().unwrap() * number(&selection["batch"]) <= 128.);
            assert_eq!(list(&run["passes_seconds"]).len(), orders.len());
            let texts = &speed["workloads"][selection["workload"].as_str().unwrap()]["texts"];
            close(&run["texts_per_second"], number(texts) / hot(run), 6);
        }
    }
}

#[test]
fn avx2_comparison_counts_identical_inputs_and_identifies_each_kernel() {
    let speed = report("speed");
    let tuning = report("tuning");
    let check = &tuning["avx2_gemm_check"];
    assert_eq!(check["hashes"][0], speed["compute"]["worker_sha256"]);
    assert_ne!(check["hashes"][1], check["hashes"][0]);
    let cases = list(&check["cases"]);
    assert_eq!(
        cases
            .iter()
            .map(|c| (&c["key"], &c["backend"]))
            .collect::<HashSet<_>>()
            .len(),
        12
    );
    assert_eq!(
        cases.iter().map(|c| number(&c["inputs"])).sum::<f64>(),
        number(&check["inputs"])
    );
    assert_eq!(
        cases
            .iter()
            .map(|c| number(&c["results"]["changed_rows"]))
            .sum::<f64>(),
        number(&check["changed_rows"])
    );
    let fallback = regex::Regex::new(r"\+rten-i8(-split)?$").unwrap();
    for case in cases {
        let workload = &speed["workloads"][case["key"].as_str().unwrap()];
        assert_eq!(case["inputs"], workload["texts"]);
        let engines = &case["engines"];
        let found = list(&workload["results"])
            .iter()
            .find(|r| r["backend"] == case["backend"])
            .unwrap();
        assert_eq!(engines[0], found["engine"]);
        if engines[0].as_str().unwrap().ends_with("+avx512vnni") {
            assert!(fallback.is_match(engines[1].as_str().unwrap()));
        } else {
            assert_eq!(engines[1], engines[0]);
        }
    }
}
