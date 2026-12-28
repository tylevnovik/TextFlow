//! Exercise the public CLI in isolated directories with no model or worker.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};
use tempfile::{TempDir, tempdir};
use textflow_compute::resources::{self, Budget, Decision, MIB, Mode, RESERVE_ENV, Sample};

const QUERY: &str = r#"{"documents":[{"doc_id":"a","raw_text":"energy market solar"},{"doc_id":"b","raw_text":"solar energy trade"}]}"#;
// A valid reserve of 1 EiB exceeds physical memory on desktop test hosts.
const HUGE: &str = "1099511627776";

fn cli(dir: &TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_textflow-compute"));
    cmd.current_dir(dir.path())
        .env_remove(RESERVE_ENV)
        .env_remove("TEXTFLOW_SEMANTIC_LIMIT_MIB")
        .env_remove("TEXTFLOW_THREADS")
        .env("TEXTFLOW_MODEL_DIR", dir.path().join("no-models"))
        .env("TEXTFLOW_INFER_BIN", dir.path().join("no-inference"));
    cmd
}

fn run(cmd: &mut Command, input: &str) -> Output {
    if input.is_empty() {
        return cmd.output().unwrap();
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn success(cmd: &mut Command, input: &str) -> Vec<u8> {
    let out = run(cmd, input);
    assert!(out.status.success(), "{cmd:?} {out:?}");
    out.stdout
}

fn response(cmd: &mut Command, input: &str) -> Value {
    serde_json::from_slice(&success(cmd, input)).unwrap()
}

fn rejected(cmd: &mut Command, input: &str, reason: &str) {
    let out = run(cmd, input);
    assert!(
        !out.status.success() && out.stdout.is_empty(),
        "{cmd:?} {out:?}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(reason),
        "{cmd:?} {out:?}"
    );
}

fn decision(value: &Value) -> Decision {
    let d: Decision = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(d.estimate.input.documents, 2);
    assert_eq!(d.estimated_bytes, d.estimate.bytes());
    assert_eq!(d.loaded_bytes, d.estimate.request_bytes);
    assert!(d.loaded_bytes > 0 && d.additional_bytes > 0);
    assert_eq!(d.loaded_bytes + d.additional_bytes, d.estimated_bytes);
    d
}

#[test]
fn status_uses_one_snapshot_and_the_explicit_reserve() {
    let dir = tempdir().unwrap();
    let out = response(
        cli(&dir)
            .env(RESERVE_ENV, "invalid")
            .args(["--resources", "--memory-reserve-mib", "3"]),
        "",
    );
    let sample: Sample = serde_json::from_value(out["sample"].clone()).unwrap();
    let budget: Budget = serde_json::from_value(out["budget"].clone()).unwrap();
    assert_eq!(out["sample"]["memory"], out["budget"]["memory"]);
    assert_eq!(budget.configured_reserve_mib, Some(3));
    assert_eq!(budget.reserve_bytes, 3 * MIB);
    assert_eq!((sample.workers, sample.worker_bytes), (0, Some(0)));
    if let Some(ram) = sample.memory {
        assert!(ram.total_bytes > 0 && ram.available_bytes <= ram.total_bytes);
        assert_eq!(
            budget.usable_bytes,
            Some(ram.available_bytes.saturating_sub(3 * MIB))
        );
    } else {
        assert!(budget.usable_bytes.is_none());
    }
    if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        assert!(sample.memory.is_some(), "{sample:?}");
        assert!(sample.process_bytes.is_some_and(|n| n > 0), "{sample:?}");
        assert!(
            sample.process_cpu.is_some() && sample.system_cpu.is_some(),
            "{sample:?}"
        );
    }
    for cpu in [sample.process_cpu, sample.system_cpu]
        .into_iter()
        .flatten()
    {
        assert!((0.0..=100.0).contains(&cpu));
    }
}

#[test]
fn estimates_include_uninstalled_models_without_starting_inference_or_writing() {
    let dir = tempdir().unwrap();
    let preview = |reserve: &str, file: bool| {
        let mut cmd = cli(&dir);
        cmd.args([
            "--estimate",
            "--threads",
            "1",
            "--memory-reserve-mib",
            reserve,
            "--embed",
            "bge-small-zh-v1.5",
            "--search",
            "solar",
        ]);
        if file {
            cmd.args(["--input", "request.json"]);
        }
        let value = response(&mut cmd, if file { "" } else { QUERY });
        assert!(value.get("tables").is_none());
        for key in ["summary", "advice"] {
            assert!(value[key].as_str().is_some_and(|s| !s.is_empty()));
        }
        let d = decision(&value);
        assert_eq!(d.requested_threads, 1);
        assert!(
            d.estimate
                .parts
                .iter()
                .any(|p| p.label.contains("模型") && p.bytes > MIB)
        );
        d
    };
    let normal = preview("1", false);
    assert_eq!(normal.mode, Mode::Normal);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    let file = dir.path().join("request.json");
    fs::write(&file, QUERY).unwrap();
    for planned in [preview(HUGE, false), preview(HUGE, true)] {
        assert_eq!(planned.estimated_bytes, normal.estimated_bytes);
        assert_eq!(planned.budget.reserve_bytes, 1 << 60);
        if planned.budget.memory.is_some() {
            assert_eq!(planned.mode, Mode::Blocked);
            assert_eq!(planned.budget.usable_bytes, Some(0));
        }
    }
    assert_eq!(fs::read_to_string(file).unwrap(), QUERY);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn blocked_stdin_does_not_create_exports_or_output_files() {
    if resources::memory().is_none() {
        return;
    }
    let dir = tempdir().unwrap();
    for flag in ["--output", "--export"] {
        rejected(
            cli(&dir).args(["--memory-reserve-mib", HUGE, flag, "result"]),
            QUERY,
            "预留",
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn reserve_settings_do_not_change_the_query_or_table_digests() {
    let dir = tempdir().unwrap();
    let baseline = response(cli(&dir).env(RESERVE_ENV, "1"), QUERY);
    assert_eq!(decision(&baseline["resources"]).budget.reserve_bytes, MIB);
    let written = success(
        cli(&dir).env(RESERVE_ENV, HUGE).args([
            "--memory-reserve-mib",
            "2",
            "--output",
            "one.json",
        ]),
        QUERY,
    );
    assert!(written.is_empty());
    let summary = response(
        cli(&dir).args(["--memory-reserve-mib", "3", "--export", "bundle"]),
        QUERY,
    );
    assert_eq!(summary["input_sha256"], baseline["input_sha256"]);
    assert_eq!(
        decision(&summary["resources"]).budget.reserve_bytes,
        3 * MIB
    );
    let hash = |report: &Value| {
        assert!(
            !report["tables"]["frequency_table"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        Sha256::digest(serde_json::to_vec(&report["tables"]).unwrap())
    };
    for (path, reserve) in [("one.json", 2), ("bundle/report.json", 3)] {
        let report: Value =
            serde_json::from_slice(&fs::read(dir.path().join(path)).unwrap()).unwrap();
        assert_eq!(
            decision(&report["resources"]).budget.reserve_bytes,
            reserve * MIB
        );
        assert_eq!(report["options"], baseline["options"]);
        assert_eq!(report["input_sha256"], baseline["input_sha256"]);
        assert_eq!(hash(&report), hash(&baseline));
    }
}

#[test]
fn stdio_keeps_the_host_policy_across_rejected_and_successful_frames() {
    let dir = tempdir().unwrap();
    let query: Value = serde_json::from_str(QUERY).unwrap();
    let mut injected = query.clone();
    injected["options"] = json!({"memory_reserve_mib": 1});
    let frames = [
        json!({"id":1, "query":query}),
        json!({"id":2, "query":injected}),
        json!({"id":3, "clear_rules":true}),
        json!({"id":4, "query":query}),
    ];
    let input = frames
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    for reserve in ["4", HUGE] {
        let out = success(
            cli(&dir).args(["--stdio", "--memory-reserve-mib", reserve]),
            &input,
        );
        let replies: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), frames.len());
        for (request, reply) in frames.iter().zip(&replies) {
            assert_eq!(request["id"], reply["id"]);
        }
        assert!(
            replies[1]["error"]
                .as_str()
                .unwrap()
                .contains("memory_reserve_mib")
        );
        assert_eq!(replies[2]["cleared"], true);
        for reply in [&replies[0], &replies[3]] {
            if reserve == HUGE && resources::memory().is_some() {
                assert!(reply["error"].as_str().unwrap().contains("预留"));
                assert!(reply.get("result").is_none());
            } else {
                let d = decision(&reply["result"]["resources"]);
                assert_eq!(d.mode, Mode::Normal);
                assert_eq!(
                    d.budget.configured_reserve_mib,
                    Some(reserve.parse().unwrap())
                );
            }
        }
    }
}

#[test]
fn stdio_drains_oversized_frames_recovers_ids_and_keeps_clear_rules_available() {
    let dir = tempdir().unwrap();
    let rule = json!({"kind":"stopwords","id":"nested","source":"word ".repeat(50_000)});
    let input = format!(
        "{{\"id\":12,\"bind_rules\":[{rule}]}}\r\n\
         {{\"bind_rules\":[{rule}],\"id\":\"尾部编号\"}}\n\
         {{\"id\":14,\"clear_rules\":true}}"
    );
    for reserve in ["1", HUGE] {
        let out = success(
            cli(&dir).args(["--stdio", "--memory-reserve-mib", reserve]),
            &input,
        );
        let replies = serde_json::Deserializer::from_slice(&out)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["id"], 12);
        assert_eq!(replies[1]["id"], "尾部编号");
        for frame in &replies[..2] {
            if reserve == HUGE && resources::memory().is_some() {
                assert!(frame["error"].as_str().unwrap().contains("内存预算不足"));
                assert!(frame.get("rules_sha256").is_none());
            } else {
                assert_eq!(frame["rule_count"], 1);
            }
        }
        assert_eq!(replies[2], json!({"id":14,"cleared":true}));
    }
}

#[test]
fn estimate_can_read_compressed_requests_under_an_impossible_analysis_reserve() {
    use flate2::{Compression, write::GzEncoder};
    let dir = tempdir().unwrap();
    let request = dir.path().join("request.json.gz");
    let input = " ".repeat(200_000) + QUERY;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(input.as_bytes()).unwrap();
    fs::write(&request, encoder.finish().unwrap()).unwrap();
    let estimate = response(
        cli(&dir)
            .env(RESERVE_ENV, HUGE)
            .args(["--estimate", "--input", "request.json.gz"]),
        "",
    );
    let from_stdin = response(cli(&dir).env(RESERVE_ENV, HUGE).arg("--estimate"), &input);
    for value in [estimate, from_stdin] {
        let d = decision(&value);
        assert_eq!(d.budget.reserve_bytes, 1 << 60);
        if d.budget.memory.is_some() {
            assert_eq!(d.mode, Mode::Blocked);
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn estimate_rejects_the_same_invalid_documents_as_analysis() {
    let dir = tempdir().unwrap();
    for (bad, expected) in [
        (QUERY.replace(r#""doc_id":"b""#, r#""doc_id":"a""#), "编号"),
        (
            json!({"documents":[{"doc_id":"missing"}]}).to_string(),
            "缺少",
        ),
    ] {
        for preview in [true, false] {
            let mut cmd = cli(&dir);
            cmd.args(["--memory-reserve-mib", "1"]);
            if preview {
                cmd.arg("--estimate");
            }
            rejected(&mut cmd, &bad, expected);
        }
    }
}

#[test]
fn malformed_and_conflicting_resource_flags_fail_before_writing() {
    let dir = tempdir().unwrap();
    for flags in [
        &["--resources", "--stdio"][..],
        &["--resources", "--input", "missing.json"],
        &["--resources", "--estimate"],
        &["--stdio", "--estimate"],
        &["--estimate", "--reports"],
        &["--estimate", "--vector-cache", "cache"],
        &["--estimate", "--export", "dest"],
        &["--estimate", "--output", "file.json"],
        &["--memory-reserve-mib", "1", "--memory-reserve-mib", "2"],
        &["--memory-reserve-mib"],
    ] {
        rejected(cli(&dir).args(flags), "", flags[0]);
    }
    for invalid in ["0", "-1", "1.5", "17592186044416"] {
        rejected(
            cli(&dir).args(["--memory-reserve-mib", invalid]),
            "",
            "预留",
        );
    }
    rejected(
        cli(&dir).env(RESERVE_ENV, "0").arg("--estimate"),
        QUERY,
        RESERVE_ENV,
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
