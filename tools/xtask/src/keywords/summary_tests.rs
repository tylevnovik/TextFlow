use super::*;
use crate::common::{csv_rows, save_report};

fn sha() -> String {
    "a".repeat(64)
}

fn quality_run() -> Value {
    let mut stats = json!({"docs":2,"eligible":1,"f1":0.2,"precision":0.25,"recall":0.3,"coverage":0.5,
        "meanReturned":2,"presentF1":0.4,"lexicalOverlap":0.1,"meanMaxCosine":null});
    let mut run = json!({"at5":stats,"hash":sha()});
    stats["f1"] = json!(0.15);
    run["at10"] = stats;
    run
}

fn lexical() -> Value {
    let mut runs =
        json!({"tfidf":quality_run(), "yake":quality_run(), "dice":{"pairs":1,"hash":sha()}});
    runs["yake"]["pairedAt10"] = json!({"delta":0,"normal95":[-0.1,0.1],"improved":1,"worsened":1});
    for name in ["tfidf", "yake", "dice"] {
        runs[name]["singles"] = json!([{"engineMs":3,"wallMs":4,"computePeakKiB":9},{"engineMs":2,"wallMs":7,"computePeakKiB":7}]);
        runs[name]["trials"] = json!([{"engineMs":2,"wallMs":6,"computePeakKiB":null},{"engineMs":1,"wallMs":2,"computePeakKiB":null}]);
    }
    json!({"mode":"lexical","minLength":1,"candidates":16,"threads":4,"lexicalRepeats":2,"exeSha256":sha(),
        "corpora":{"zh":{"docs":2,"tokenCount":32,"sha":sha(),"labels":{"all":4,"present":1},"runs":runs}}})
}

fn semantic() -> Value {
    let mut report = lexical();
    report["mode"] = json!("semantic");
    report["embedding"] = json!({"model":"multilingual-e5-small","precision":"int8","model_sha256":sha(),
        "engine":"rten/0.28.0","revision":"b".repeat(40)});
    let mut runs = json!({});
    for (name, lambda) in VARIANTS {
        let mut run = quality_run();
        let cold = name == "cold";
        run["lambda"] = json!(lambda);
        run["stats"] = json!({"engineMs":if cold {92} else {4},"wallMs":if cold {120} else {8},"computePeakKiB":200});
        run["inferred"] = json!(if cold { 16 } else { 0 });
        run["hits"] = json!(if cold { 0 } else { 16 });
        if !cold {
            run["pairedAt10"] = json!({"delta":0,"normal95":[0,0],"improved":0,"worsened":0});
        }
        if lambda.is_some() {
            run["at10"]["meanMaxCosine"] = json!(-0.125);
        }
        runs[format!("keybert_{name}")] = run;
    }
    report["corpora"]["zh"]["runs"] = runs;
    report
}

fn rows(reports: &[Value]) -> Result<Vec<Value>> {
    csv_rows(summarize(reports)?.as_bytes())
}

fn check(rows: &[Value], run: &str, fields: Value) {
    let row = rows.iter().find(|r| r["run"] == run).unwrap();
    for (field, expected) in fields.as_object().unwrap() {
        assert_eq!(row[field], *expected, "{run} {field}");
    }
}

fn rejects(reports: &[Value], reason: &str) {
    let error = summarize(reports).unwrap_err().to_string();
    assert!(error.contains(reason), "{error}, expected {reason}");
}

#[test]
fn lexical_and_pair_timings_preserve_empty_cells() -> Result<()> {
    let published =
        fs::read_to_string(root().join("tools/inference-bench/results/keywords-windows-x64.csv"))?;
    assert_eq!(columns().join(","), published.lines().next().unwrap());
    let result = rows(&[lexical()])?;
    assert_eq!(result.len(), 3);
    check(
        &result,
        "tfidf",
        json!({
            "corpus":"CSL","docs":"2","sourceSha256":sha(),"exeSha256":sha(),"tableSha256":sha(),
            "singleEngineMedianMs":"2.5","multiEngineMedianMs":"1.5","singleWallMedianMs":"5.5","multiWallMedianMs":"4",
            "singlePeakKiB":"9","peakKiB":"","pairedBaseline":"","presentLabels":"1","eligible":"1",
            "f1At5":"0.2","f1At10":"0.15","coverage":"0.5","meanMaxCosineAt10":"","lexicalOverlapAt10":"0.1"
        }),
    );
    check(
        &result,
        "yake",
        json!({"pairedBaseline":"tfidf","deltaF1At10":"0","normal95Low":"-0.1","normal95High":"0.1"}),
    );
    check(
        &result,
        "dice",
        json!({"pairs":"1","f1At5":"","f1At10":"","coverage":"","pairedBaseline":"","engineMs":"","model":""}),
    );
    Ok(())
}

#[test]
fn cache_control_mmr_and_pool_settings_remain_distinct() -> Result<()> {
    let mut reports = vec![];
    for length in [1, 2] {
        for pool in [16, 32] {
            let mut report = semantic();
            report["minLength"] = length.into();
            report["candidates"] = pool.into();
            reports.push(report);
        }
    }
    let result = rows(&reports)?;
    assert_eq!(result.len(), 24);
    let csv = summarize(&reports)?;
    reports.reverse();
    assert_eq!(csv, summarize(&reports)?);
    check(
        &result,
        "keybert_cold",
        json!({
            "engine":"rten/0.28.0","modelSha256":sha(),"cache":"cold","lambda":"","hits":"0","engineMs":"92",
            "wallMs":"120","peakKiB":"200","singleEngineMedianMs":"","multiEngineMedianMs":""
        }),
    );
    check(
        &result,
        "keybert_warm",
        json!({"method":"keybert","cache":"warm","lambda":"","inferred":"0","hits":"16","engineMs":"4","wallMs":"8"}),
    );
    check(
        &result,
        "keybert_control",
        json!({"pairedBaseline":"keybert_cold","lambda":"1","meanMaxCosineAt10":"-0.125","normal95Low":"0"}),
    );
    check(&result, "keybert_mmr85", json!({"lambda":"0.85"}));
    Ok(())
}

#[test]
fn duplicate_keys_exclude_inactive_settings() -> Result<()> {
    let mut combined = semantic();
    combined["mode"] = json!("all");
    combined["corpora"]["zh"]["runs"]
        .as_object_mut()
        .unwrap()
        .extend(
            lexical()["corpora"]["zh"]["runs"]
                .as_object()
                .unwrap()
                .clone(),
        );
    let result = rows(std::slice::from_ref(&combined))?;
    assert_eq!(result.len(), 9);
    for row in result {
        let no_model = row["model"] == "";
        assert_eq!(row["candidates"], if no_model { "" } else { "16" });
        assert_eq!(row["lexicalRepeats"], if no_model { "2" } else { "" });
    }
    let mut pool = lexical();
    pool["candidates"] = 32.into();
    let mut repeats = semantic();
    repeats["lexicalRepeats"] = 5.into();
    assert_eq!(
        summarize(std::slice::from_ref(&pool))?,
        summarize(&[lexical()])?
    );
    assert_eq!(
        summarize(std::slice::from_ref(&repeats))?,
        summarize(&[semantic()])?
    );
    rejects(&[combined.clone(), pool], "duplicate");
    rejects(&[combined, repeats], "duplicate");
    Ok(())
}

#[test]
fn comparisons_require_a_local_matching_baseline() {
    let mut language = lexical();
    language["corpora"]["en"] = language["corpora"]["zh"].clone();
    language["corpora"]["en"]["runs"]
        .as_object_mut()
        .unwrap()
        .remove("tfidf");
    rejects(&[language], "baseline");
    let mut pool = semantic();
    pool["candidates"] = 32.into();
    pool["corpora"]["zh"]["runs"]
        .as_object_mut()
        .unwrap()
        .remove("keybert_cold");
    rejects(&[semantic(), pool], "baseline");
    let mut method = semantic();
    let runs = method["corpora"]["zh"]["runs"].as_object_mut().unwrap();
    let cold = runs.remove("keybert_cold").unwrap();
    runs.insert("embedrank_cold".into(), cold);
    rejects(&[method], "baseline");
    for (key, value) in [
        ("/yake/pairedAt10", Value::Null),
        ("/tfidf/pairedAt10", json!({})),
        ("/yake/at10/eligible", json!(2)),
        ("/yake/pairedAt10/delta", json!(0.02)),
    ] {
        let mut report = lexical();
        let runs = &mut report["corpora"]["zh"]["runs"];
        if key == "/tfidf/pairedAt10" {
            runs["tfidf"]["pairedAt10"] = value;
        } else {
            *runs.pointer_mut(key).unwrap() = value;
        }
        rejects(&[report], "baseline");
    }
}

#[test]
fn nonzero_delta_allows_rounding_and_arbitrary_run_order() -> Result<()> {
    let mut report = semantic();
    let runs = &mut report["corpora"]["zh"]["runs"];
    runs["keybert_mmr"]["at10"]["f1"] = json!(0.1);
    runs["keybert_mmr"]["pairedAt10"] =
        json!({"delta":-0.05,"normal95":[-0.1,0],"improved":0,"worsened":1});
    *runs = json!({"keybert_mmr":runs["keybert_mmr"],"keybert_cold":runs["keybert_cold"]});
    let result = rows(std::slice::from_ref(&report))?;
    check(
        &result,
        "keybert_mmr",
        json!({"pairedBaseline":"keybert_cold","deltaF1At10":"-0.05"}),
    );
    report["corpora"]["zh"]["runs"]["keybert_mmr"]["at10"]["f1"] = json!(0.2);
    rejects(&[report], "baseline");
    Ok(())
}

#[test]
fn private_fields_cannot_leak_or_replace_columns() -> Result<()> {
    let mut report = semantic();
    let before = summarize(std::slice::from_ref(&report))?;
    let secret = "=HYPERLINK(\"C:\\Users\\private\")\n正文,标签";
    report["host"] = json!({"cpu":secret});
    report["columns"] = json!(["raw_text", secret]);
    let corpus = &mut report["corpora"]["zh"];
    corpus["file"] = secret.into();
    corpus["documents"] = json!([{"raw_text":secret}]);
    let run = &mut corpus["runs"]["keybert_cold"];
    run["stats"]["note"] = secret.into();
    run["at10"]["keyword"] = secret.into();
    run["tableSha256"] = secret.into();
    run[secret] = secret.into();
    assert_eq!(summarize(std::slice::from_ref(&report))?, before);
    for key in ["model", "precision", "engine", "model_sha256", "revision"] {
        let mut invalid = report.clone();
        invalid["embedding"][key] = secret.into();
        assert!(summarize(&[invalid]).is_err());
    }
    for path in [
        "/corpora/zh/runs/keybert_warm/stats/wallMs",
        "/corpora/zh/runs/keybert_cold/at10/f1",
    ] {
        let mut invalid = semantic();
        *invalid.pointer_mut(path).unwrap() = secret.into();
        assert!(summarize(&[invalid]).is_err());
    }
    for path in ["/corpora", "/corpora/zh/runs"] {
        let mut invalid = semantic();
        let section = invalid.pointer_mut(path).unwrap();
        section[secret] = section
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        assert!(summarize(&[invalid]).is_err());
    }
    Ok(())
}

#[test]
fn rejects_duplicate_configurations_and_malformed_reports() {
    let mut changed = lexical();
    changed["corpora"]["zh"]["runs"]["tfidf"]["hash"] = "b".repeat(64).into();
    rejects(&[lexical(), changed], "duplicate");
    assert!(summarize(&[]).is_err());
    for (path, value) in [
        ("/mode", json!("semantic")),
        ("/corpora", json!({})),
        ("/minLength", json!(0)),
        ("/exeSha256", json!("short")),
        ("/corpora/zh/runs/dice/trials", json!([])),
        (
            "/corpora/zh/runs/yake/pairedAt10/normal95",
            json!([0.5, -0.5]),
        ),
        ("/corpora/zh/runs/tfidf/at10/docs", json!(3)),
        ("/corpora/zh/runs/tfidf/at5/recall", json!(1.1)),
        (
            "/corpora/zh/runs/tfidf/singles/0/engineMs",
            json!(f64::INFINITY),
        ),
    ] {
        let mut invalid = lexical();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(summarize(&[invalid]).is_err(), "{path}");
    }
    let mut invalid = semantic();
    invalid["corpora"]["zh"]["runs"]["keybert_mmr"]["lambda"] = json!(0.85);
    rejects(&[invalid], "lambda");
}

#[test]
fn cli_checks_every_input_before_writing_and_never_overwrites() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let report = dir.path().join("input.json");
    let out = dir.path().join("new/summary.csv");
    save_report(&report, &lexical())?;
    let invoke = |reports| {
        run(Args {
            out: out.clone(),
            reports,
        })
    };
    assert!(invoke(vec![report.clone(), report.clone()]).is_err());
    assert!(!out.exists());
    invoke(vec![report.clone()])?;
    assert!(invoke(vec![report]).is_err());
    assert_eq!(fs::read_to_string(out)?, summarize(&[lexical()])?);
    Ok(())
}
