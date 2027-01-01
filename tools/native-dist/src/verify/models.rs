//! Exercise the shipping binaries with no user model library. The installer,
//! portable app and standalone CLI each have to supply their own models.
use super::*;
use textflow_models::{BUNDLED_DIR, Task, catalog};

const DEFAULT: &str = "bge-small-zh-v1.5";
const QUERY: &str = "如何缩短地铁换乘时间？";

pub(super) fn empty(path: &Path) -> Result<()> {
    ensure!(
        !path.try_exists()? || fs::read_dir(path)?.next().is_none(),
        "Unexpected model download or first-run copy into {}",
        path.display()
    );
    Ok(())
}

fn inventory(env: &Sandbox<'_>, listing: &Value) -> Result<()> {
    let entries = listing["models"]
        .as_array()
        .context("Missing model catalog")?;
    ensure!(
        entries.len() == catalog().len()
            && listing["directory"].as_str().map(Path::new) == Some(env.models().as_path()),
        "Unexpected catalog size or user model directory"
    );
    for spec in catalog() {
        let entry = entries
            .iter()
            .find(|item| item["id"] == spec.id)
            .with_context(|| format!("Missing model {}", spec.id))?;
        let bundled = spec.task != Task::Acceleration;
        let root = if bundled {
            env.dir.join(BUNDLED_DIR)
        } else {
            env.models()
        };
        let state = if bundled { "ready" } else { "missing" };
        ensure!(
            entry["state"] == state
                && entry["bundled"] == bundled
                && entry["path"].as_str().map(Path::new) == Some(root.join(&spec.id).as_path())
                && entry["model_sha256"] == spec.fingerprint(),
            "Unexpected source, state or version for {}: {entry}",
            spec.id
        );
    }
    Ok(())
}

fn check_search(output: &Value) -> Result<()> {
    let details = &output["operations"]["semantic_embedding"]["details"];
    let rows = output["tables"]["semantic_search"]
        .as_array()
        .context("Missing search results")?;
    ensure!(
        output["document_count"] == 2
            && details["backend"] == "rten"
            && details["embedding"]["model"] == DEFAULT
            && details["embedding"]["dimensions"] == 512
            && details["batches"][0]["precision"] == "fp32"
            && details["batches"][0]["inferred"] == 2
            && rows.len() == 2
            && rows[0]["doc_id"] == "metro"
            && rows[0]["query"] == QUERY
            && rows[1]["doc_id"] == "rain"
            && matches!((rows[0]["score"].as_f64(), rows[1]["score"].as_f64()),
                (Some(a), Some(b)) if a > b + 0.1),
        "Default Chinese RTen search failed: {details} {rows:?}"
    );
    Ok(())
}

fn check_articles(output: &Value) -> Result<()> {
    let details = &output["operations"]["semantic_embedding"]["details"];
    let tables = &output["tables"];
    let rows = tables["semantic_search"]
        .as_array()
        .context("Missing article search results")?;
    // The top two articles tie in reciprocal-rank fusion. Compare IDs, not
    // tie-breaking order. Article 54 is relevant but lacks the time limit.
    let top = rows
        .iter()
        .take(2)
        .filter_map(|row| row["doc_id"].as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        output["document_count"] == 63
            && details["backend"] == "rten"
            && details["embedding"]["model"] == "bge-small-zh-v1.5-int8"
            && details["batches"][0]["precision"] == "int8"
            && positive(&details["batches"][0]["inferred"])
            && rows.len() == 5
            && top == BTreeSet::from(["A24", "A25"])
            && rows
                .iter()
                .all(|row| row["query"] == "哪些条文提到七日内退货？"
                    && row["search_method"] == "bm25_rrf")
            && rows.iter().any(|row| row["doc_id"] == "A54"),
        "Unexpected article search results in the packaged INT8 example: {top:?}"
    );
    ensure!(
        tables["frequency_table"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["term"] == "退货" && row["tf"] == 13 && row["df"] == 6)
        }),
        "Inconsistent article counts in the packaged example"
    );
    Ok(())
}

pub(super) fn check(env: &Sandbox<'_>) -> Result<Value> {
    empty(&env.models())?;
    let listing = env.query(&["--models"], &[])?;
    inventory(env, &listing)?;
    let count = catalog()
        .iter()
        .filter(|m| m.task != Task::Acceleration)
        .count();
    ensure!(
        count == 11 && catalog().len() == 12,
        "Expected eight semantic models, three speech models and optional acceleration"
    );
    let input = env.scratch.join("speech-input.txt");
    let wav = env.scratch.join("speech-output.wav");
    fs::write(&input, "你好，欢迎使用文本工作台。")?;
    let voice = env.query(
        &[
            "--speech",
            input.to_str().context("Speech input")?,
            wav.to_str().context("Speech output")?,
        ],
        &[],
    )?;
    let audio = fs::read(&wav)?;
    ensure!(
        voice["model"] == textflow_models::SPEECH_ID
            && voice["sample_rate_hz"] == 24000
            && audio.starts_with(b"RIFF")
            && audio.len() > 4800
            && audio[44..].iter().any(|&x| x != 0),
        "Packaged speech unavailable"
    );
    fs::remove_file(&wav)?;
    let mut kokoro = vec![];
    let mut seen = std::collections::HashSet::new();
    for (speaker, label) in [
        ("kokoro_female", "zf_028"),
        ("kokoro_male", "zm_011"),
        ("kokoro_maple", "af_maple"),
        ("kokoro_sol", "af_sol"),
        ("kokoro_michael", "am_michael"),
        ("kokoro_fenrir", "am_fenrir"),
        ("kokoro_v1_am_michael", "am_michael"),
        ("kokoro_v1_am_fenrir", "am_fenrir"),
        ("kokoro_v1_bf_emma", "bf_emma"),
        ("kokoro_v1_zf_xiaoxiao", "zf_xiaoxiao"),
    ] {
        let id = if speaker.starts_with("kokoro_v1_") {
            textflow_models::KOKORO_V1_ID
        } else {
            textflow_models::KOKORO_ID
        };
        fs::write(
            &input,
            if label.starts_with('z') {
                "你好，欢迎使用文本工作台。"
            } else {
                "Welcome to TextFlow. Compare the two reports."
            },
        )?;
        let report = env.query(
            &[
                "--speech",
                input.to_str().context("speech input")?,
                wav.to_str().context("speech output")?,
                "1.2",
                speaker,
            ],
            &[],
        )?;
        let data = fs::read(&wav)?;
        ensure!(
            report["model"] == id
                && report["voice"] == speaker
                && report["model_sha256"] == textflow_models::model(id)?.fingerprint()
                && report["sample_rate_hz"] == 24000
                && data.starts_with(b"RIFF")
                && data.len() > 4800
                && data[44..].iter().any(|x| *x != 0)
                && report["speaker"] == label
                && seen.insert(data),
            "Kokoro voice missing or duplicated at {speaker}"
        );
        kokoro.push(report);
        fs::remove_file(&wav)?;
    }
    fs::remove_file(input)?;
    let query = json!({"documents":[
        {"doc_id":"metro","raw_text":"地铁站缩短换乘步行距离，乘客通勤时间明显减少。"},
        {"doc_id":"rain","raw_text":"雨水花园利用植物根系和土壤蓄水，缓解城市道路积水。"}
    ]});
    let output = env.query(
        &["--embed", DEFAULT, "--search", QUERY],
        &serde_json::to_vec(&query)?,
    )?;
    check_search(&output)?;
    // Run the exact example delivered to a user, including its INT8 workflow.
    let example = env.query(&["--input", "example-semantic.json"], &[])?;
    check_articles(&example)?;
    let top = &example["tables"]["semantic_search"][0]["doc_id"];
    empty(&env.models())?;
    Ok(json!({
        "speech":voice,"kokoro":kokoro,"bundled_models": count, "user_models_empty": true,
        "model": DEFAULT, "backend": "rten", "dimensions": 512,
        "top": output["tables"]["semantic_search"][0]["doc_id"],
        "example_top": top
    }))
}

/// Check the missing-model error path on disposable copies without touching
/// the archives or moving the real model directory out of the way.
pub(super) fn without_bundles(packaged: &Sandbox<'_>) -> Result<()> {
    let dir = packaged.scratch.join("unbundled");
    fs::create_dir(&dir)?;
    for file in ["textflow-compute.exe", "textflow-infer.exe", "example.csv"] {
        fs::copy(packaged.dir.join(file), dir.join(file))?;
    }
    let env = Sandbox {
        scratch: packaged.scratch,
        dir: &dir,
    };
    let listing = env.query(&["--models"], &[])?;
    ensure!(
        listing["models"]
            .as_array()
            .is_some_and(|entries| entries.len() == catalog().len()
                && entries
                    .iter()
                    .all(|m| m["state"] == "missing" && m["bundled"] == false)),
        "Expected no models when running the bare executables"
    );
    let worker = env.command(
        &dir.join("textflow-infer.exe"),
        &["--model", DEFAULT, "--backend", "rten"],
    )?;
    let output = env.execute(worker, &[])?;
    let reply: Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "Worker startup: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    ensure!(
        output.status.code() == Some(1)
            && reply["event"] == "error"
            && reply["message"]
                .as_str()
                .is_some_and(|s| s.contains("尚未安装")),
        "Unexpected worker response: {reply}"
    );
    for backend in [
        None,
        Some("rten_parallel"),
        Some("specialized"),
        Some("specialized_q8"),
    ] {
        let mut args = vec!["--input", "example.csv", "--embed", DEFAULT];
        if let Some(name) = backend {
            args.extend(["--backend", name]);
        }
        let trial = env.execute(env.compute(&args)?, &[])?;
        let error = String::from_utf8_lossy(&trial.stderr);
        ensure!(
            !trial.status.success() && error.contains("尚未安装"),
            "Missing-model error mismatch for {backend:?}: {error}"
        );
    }
    empty(&env.models())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_rejects_user_copies_stale_revisions_and_missing_models() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let env = Sandbox {
            scratch: temp.path(),
            dir: temp.path(),
        };
        let entries: Vec<_> = catalog()
            .iter()
            .map(|m| {
                let bundled = m.task != Task::Acceleration;
                let root = if bundled {
                    env.dir.join(BUNDLED_DIR)
                } else {
                    env.models()
                };
                json!({"id":m.id,"model_sha256":m.fingerprint(),"bundled":bundled,
                "path":root.join(&m.id),"state":if bundled {"ready"} else {"missing"}})
            })
            .collect();
        let listing = json!({"directory":env.models(),"models":entries});
        inventory(&env, &listing)?;
        for (field, invalid) in [
            ("bundled", json!(false)),
            ("state", json!("missing")),
            ("model_sha256", json!("other")),
            ("path", json!(env.models().join(DEFAULT))),
        ] {
            let mut modified = listing.clone();
            modified["models"][0][field] = invalid;
            assert!(inventory(&env, &modified).is_err(), "{field}");
        }
        empty(&env.models())?;
        fs::create_dir_all(env.models().join(DEFAULT))?;
        assert!(empty(&env.models()).is_err());
        Ok(())
    }

    #[test]
    fn search_requires_actual_inference_and_a_relevant_result() -> Result<()> {
        let mut output = json!({
            "document_count":2,
            "operations":{"semantic_embedding":{"details":{
                "backend":"rten","embedding":{"model":DEFAULT,"dimensions":512},
                "batches":[{"precision":"fp32","inferred":2}]
            }}},
            "tables":{"semantic_search":[
                {"doc_id":"metro","score":0.72,"query":QUERY},
                {"doc_id":"rain","score":0.23,"query":QUERY}
            ]}
        });
        check_search(&output)?;
        output["tables"]["semantic_search"][1]["score"] = 0.75.into();
        assert!(check_search(&output).is_err());
        output["tables"]["semantic_search"][1]["score"] = 0.23.into();
        output["operations"]["semantic_embedding"]["details"]["batches"][0]["inferred"] = 0.into();
        assert!(check_search(&output).is_err());
        Ok(())
    }
}
