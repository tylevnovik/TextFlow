//! Launch each scenario from the private workspace. Keep only audited counts,
//! model fingerprints and timings in the release report.
use super::{Args, BGE, MODELS, OPERATIONS, rows, verify_embeddings};
use crate::{
    common::{canonical, digest, isolated, load, output, parse_json, same_file},
    exports,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(600);
const PACK: &str = "ort-cpu-x64";

pub(super) enum Mode<'a> {
    Input,
    Flags(&'a [&'a str]),
    Reports,
    Stdio,
}

pub(super) struct Run {
    pub tables: Value,
    pub details: Value,
}

pub(super) struct Release<'a> {
    pub args: &'a Args,
    pub home: &'a Path,
    pub runs: Value,
    pub used: BTreeSet<String>,
    catalog: BTreeMap<String, Value>,
}

pub(super) fn read(command: &mut Command, input: Option<&[u8]>) -> Result<Value> {
    parse_json(&output(command, input, false, LIMIT)?)
}

fn item_path<'a>(item: &'a Value, key: &str) -> Result<&'a Path> {
    Ok(Path::new(item[key].as_str().context("missing model path")?))
}

impl<'a> Release<'a> {
    pub fn new(args: &'a Args, home: &'a Path) -> Self {
        Self {
            args,
            home,
            runs: json!({}),
            used: BTreeSet::new(),
            catalog: BTreeMap::new(),
        }
    }

    pub fn command(&self, flags: &[&str]) -> Command {
        let mut cmd = isolated(self.home, &self.args.exe);
        cmd.env("TEXTFLOW_MODEL_DIR", &self.args.model_dir)
            .args(flags);
        cmd
    }

    pub fn models(&mut self) -> Result<Value> {
        let inventory = read(&mut self.command(&["--models"]), None)?;
        ensure!(
            same_file(item_path(&inventory, "directory")?, &self.args.model_dir)?,
            "model directory override ignored"
        );
        for item in rows(&inventory, "models")? {
            let id = item["id"].as_str().context("missing model ID")?;
            ensure!(
                self.catalog.insert(id.into(), item.clone()).is_none(),
                "duplicate model"
            );
        }
        let mut checked = json!({});
        let mut models = MODELS.to_vec();
        if self.args.accelerated {
            models.push(PACK);
        }
        models.sort_unstable();
        for model in models {
            let item = self
                .catalog
                .get(model)
                .with_context(|| format!("missing model {model}"))?;
            ensure!(
                item["state"] == "ready",
                "install and verify {model} before running this check"
            );
            let verified = read(&mut self.command(&["--model-verify", model]), None)?;
            ensure!(
                verified["status"]["state"] == "ready"
                    && item["bytes"].is_u64()
                    && verified["status"]["bytes"] == item["bytes"]
                    && item["model_sha256"].is_string()
                    && verified["model_sha256"] == item["model_sha256"],
                "model verification failed: {model}"
            );
            for key in ["bytes", "precision", "revision", "model_sha256", "bundled"] {
                if let Some(v) = item.get(key) {
                    checked[model][key] = v.clone();
                }
            }
        }
        ensure!(
            checked["minilm-xnli"]["precision"] == "fp32",
            "need the FP32 NLI model"
        );
        output(
            &mut self.command(&["--model-verify", "not-a-textflow-model"]),
            None,
            true,
            LIMIT,
        )?;
        self.offline_check()?;
        Ok(checked)
    }

    fn offline_check(&self) -> Result<()> {
        // Do not attempt an import or a removal until Compute confirms isolation.
        let store = self.home.join("offline");
        fs::create_dir(&store)?;
        let offline = |flags: &[&str]| {
            let mut cmd = self.command(flags);
            cmd.env("TEXTFLOW_MODEL_DIR", &store);
            cmd
        };
        let listing = read(&mut offline(&["--models"]), None)?;
        ensure!(
            same_file(item_path(&listing, "directory")?, &store)?
                && !same_file(&store, &self.args.model_dir)?,
            "offline isolation failed"
        );
        let models = rows(&listing, "models")?;
        let bundled = |id: &str| models.iter().any(|m| m["id"] == id && m["bundled"] == true);
        let key = "chinese-ner";
        let source = self.catalog[key]["path"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.args.model_dir.join(key));
        let check_fallback = || -> Result<()> {
            let bytes = output(
                &mut offline(&["--model-verify", key]),
                None,
                !bundled(key),
                LIMIT,
            )?;
            if bundled(key) {
                let result = parse_json(&bytes)?;
                let status = &result["status"];
                let packaged = self.args.exe.with_file_name("bundled-models").join(key);
                ensure!(
                    status["bundled"] == true
                        && status["state"] == "ready"
                        && same_file(item_path(status, "path")?, packaged)?,
                    "lost packaged model"
                );
            }
            Ok(())
        };
        check_fallback()?;
        let input = canonical(&json!({"documents":[{"doc_id":"demo","raw_text":"地铁通勤"}]}));
        output(
            &mut offline(&["--embed", BGE]),
            Some(input.as_bytes()),
            !bundled(BGE),
            LIMIT,
        )?;
        ensure!(
            !store.join(BGE).try_exists()?,
            "opening a request installed a model"
        );
        output(
            offline(&["--model-import", key]).arg(&source),
            None,
            false,
            LIMIT,
        )?;
        let test = read(&mut offline(&["--model-verify", key]), None)?;
        let status = &test["status"];
        let path = item_path(status, "path")?;
        ensure!(
            status["state"] == "ready"
                && status["bundled"] != true
                && same_file(path, store.join(key))?
                && !same_file(path, source)?
                && !fs::symlink_metadata(store.join(key))?.is_symlink(),
            "unsafe model import"
        );
        output(&mut offline(&["--model-remove", key]), None, false, LIMIT)?;
        ensure!(!store.join(key).try_exists()?, "user model was not removed");
        check_fallback()?;
        read(&mut self.command(&["--model-verify", key]), None)?;
        Ok(())
    }

    fn stdio(&self, query: &Value, command: &mut Command) -> Result<Value> {
        let frame = |id: Value, semantic: Value| json!({"id":id, "query":{"options":{"semantic":semantic},"documents":query["documents"]}});
        let frames = [
            frame(json!(0), json!({"embedding":{"model":"unknown"}})),
            frame(
                json!("stale"),
                json!({"embedding":{"model":BGE},"model_versions":{(BGE):"0".repeat(64)}}),
            ),
            frame(
                json!("retired"),
                json!({"embedding":{"model":BGE},"backend":"directml"}),
            ),
            frame(
                json!("old_pack"),
                json!({"embedding":{"model":BGE},"backend":"ort","model_versions":{"ort-directml-x64":"0".repeat(64)}}),
            ),
            json!({"id":1,"query":query}),
        ];
        let input: String = frames.iter().map(|item| canonical(item) + "\n").collect();
        let bytes = output(command, Some(input.as_bytes()), false, LIMIT)?;
        let lines = std::str::from_utf8(&bytes)?
            .trim_end()
            .lines()
            .map(|line| parse_json(line.as_bytes()))
            .collect::<Result<Vec<_>>>()?;
        let [first, stale, retired, old_pack, mut second]: [Value; 5] = lines
            .try_into()
            .ok()
            .context("wrong number of stdio replies")?;
        ensure!(
            first["error"].as_str().is_some_and(|s| !s.is_empty())
                && first["id"] == 0
                && second["id"] == 1
                && second["result"].is_object(),
            "stdio error recovery"
        );
        ensure!(
            stale["error"].as_str().is_some_and(|s| !s.is_empty()) && stale["id"] == "stale",
            "model fingerprint mismatch accepted"
        );
        for (reply, id, hint) in [
            (retired, "retired", "specialized_gpu"),
            (old_pack, "old_pack", "ort-cpu-x64"),
        ] {
            ensure!(
                reply["id"] == id
                    && reply["error"].as_str().is_some_and(|s| s.contains(hint))
                    && reply.get("result").is_none(),
                "missing migration advice for {id}"
            );
        }
        Ok(second["result"].take())
    }

    pub fn run(
        &mut self,
        name: &str,
        docs: &[Value],
        plan: &Value,
        cache: Option<&str>,
        mode: Mode<'_>,
    ) -> Result<Run> {
        println!("Checking {name} ({} documents)", docs.len());
        let mut query = json!({"documents":docs});
        if !plan.is_null() {
            query["options"] = json!({"semantic":plan});
        }
        let request = self.home.join(format!("{name}.json"));
        File::create_new(&request)?.write_all(canonical(&query).as_bytes())?;
        let mut cmd = self.command(if matches!(mode, Mode::Stdio) {
            &["--stdio"]
        } else {
            &[]
        });
        cmd.arg("--threads").arg(self.args.threads.to_string());
        if let Some(folder) = cache {
            cmd.arg("--vector-cache").arg(self.home.join(folder));
        }
        let reports = matches!(mode, Mode::Reports);
        let start = Instant::now();
        let mut result = if matches!(mode, Mode::Stdio) {
            self.stdio(&query, &mut cmd)?
        } else {
            cmd.arg("--input").arg(request);
            if let Mode::Flags(flags) = mode {
                cmd.args(flags);
            }
            if reports {
                let folder = self.home.join(name);
                let summary = read(cmd.arg("--export").arg(&folder).arg("--reports"), None)?;
                ensure!(summary["document_count"] == docs.len(), "--export count");
                load(folder.join("report.json"))?
            } else {
                let out = self.home.join(format!("{name}.out.json"));
                output(cmd.arg("--output").arg(&out), None, false, LIMIT)?;
                load(out)?
            }
        };
        let wall_seconds = (start.elapsed().as_secs_f64() * 1000.).round() / 1000.;
        ensure!(result["document_count"] == docs.len(), "document count");
        if reports {
            ensure!(
                OPERATIONS
                    .iter()
                    .all(|&key| result["operations"][key].is_object()),
                "incomplete semantic audit"
            );
        }
        // The export can include other large tables that this check does not use.
        let mut tables = result
            .get_mut("tables")
            .context("missing result tables")?
            .take();
        let table_map = tables.as_object_mut().context("invalid result tables")?;
        table_map.retain(|key, _| key.starts_with("semantic_") || key.starts_with("research_"));
        let options = &result["options"]["semantic"];
        let details = &result["operations"]["semantic_embedding"]["details"];
        let backend = plan["backend"].as_str().unwrap_or("rten");
        ensure!(
            details["backend"] == backend && options["backend"] == backend,
            "backend"
        );
        let threads = details["threads"]
            .as_u64()
            .context("missing thread count")?;
        ensure!(
            (1..=self.args.threads).contains(&threads),
            "semantic thread budget"
        );
        ensure!(
            result["parallelism"] == threads,
            "report does not reflect model thread budget"
        );
        if cache.is_some() {
            ensure!(
                matches!(
                    details["vector_cache_limit_bytes"].as_u64(),
                    Some(1..=1_073_741_824)
                ),
                "missing vector cache budget"
            );
        }
        let models = options["model_versions"]
            .as_object()
            .context("missing model versions")?;
        ensure!(
            models.contains_key(PACK) == (backend == "ort"),
            "wrong CPU package binding"
        );
        for (id, fingerprint) in models {
            ensure!(
                fingerprint.is_string()
                    && self
                        .catalog
                        .get(id)
                        .is_some_and(|model| model["model_sha256"] == *fingerprint),
                "bound model changed"
            );
        }
        let (totals, engines) = audit_batches(
            rows(details, "batches")?,
            &options["model_versions"],
            backend,
            &mut self.used,
        )?;
        let mut counts = json!({});
        for (key, table) in table_map {
            counts[key] = table.as_array().context("invalid table")?.len().into();
        }
        let model = options["embedding"]["model"]
            .as_str()
            .context("missing embedding model")?;
        let dimensions = self
            .catalog
            .get(model)
            .and_then(|entry| entry["dimensions"].as_u64())
            .context("missing embedding dimensions")?;
        verify_embeddings(
            rows(&tables, "semantic_embedding")?,
            model,
            dimensions.try_into()?,
            docs,
        )?;
        let compute_ms = result["duration_ms"].as_f64().context("missing duration")?;
        self.runs[name] = json!({
            "documents":docs.len(), "threads":threads, "engine_version":result["version"], "wall_seconds":wall_seconds,
            "compute_ms":(compute_ms*100.).round()/100., "backend":backend, "engines":engines,
            "models":models.keys().collect::<BTreeSet<_>>(), "batches":totals, "rows":counts,
            "tables_sha256":digest(canonical(&tables))
        });
        if reports {
            self.runs[name]["exports"] = exports::validate(&self.home.join(name), &tables, model)?;
        }
        Ok(Run {
            tables,
            details: details.clone(),
        })
    }
}

fn audit_batches(
    batches: &[Value],
    models: &Value,
    backend: &str,
    used: &mut BTreeSet<String>,
) -> Result<(BTreeMap<&'static str, u64>, BTreeSet<String>)> {
    let mut totals = BTreeMap::<_, u64>::new();
    let mut engines = BTreeSet::new();
    for batch in batches {
        let model = batch["model"].as_str().context("missing batch model")?;
        ensure!(
            batch["model_sha256"].is_string() && batch["model_sha256"] == models[model],
            "worker uses unexpected weights"
        );
        let mut accounted = 0u64;
        for key in ["inputs", "inferred", "repeated", "cache_hits", "truncated"] {
            let count = batch[key].as_u64().context("invalid batch counter")?;
            if key != "inputs" {
                accounted = accounted.checked_add(count).context("batch overflow")?;
            }
            let total = totals.entry(key).or_default();
            *total = total.checked_add(count).context("batch totals overflow")?;
        }
        ensure!(batch["inputs"] == accounted, "batch accounting");
        if batch["inferred"] != 0 {
            let engine = batch["engine"].as_str().context("missing engine")?;
            ensure!(
                engine.split('/').next() == Some(backend)
                    && (backend != "ort" || engine == "ort/1.24.4+cpu"),
                "wrong inference engine"
            );
            used.insert(model.to_owned());
            engines.insert(engine.to_owned());
        }
    }
    Ok((totals, engines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_requires_bound_weights_and_consistent_accounting() -> Result<()> {
        let models = json!({"m":"fingerprint"});
        let batch = json!({"model":"m","engine":"rten/1","model_sha256":"fingerprint","inputs":5,
            "cache_hits":1,"inferred":2,"repeated":1,"truncated":1});
        let mut used = BTreeSet::new();
        let (totals, engines) =
            audit_batches(std::slice::from_ref(&batch), &models, "rten", &mut used)?;
        assert_eq!(totals["inputs"], 5);
        assert!(used.contains("m") && engines.contains("rten/1"));
        for (key, value) in [
            ("inferred", json!(3)),
            ("engine", json!("ort/1")),
            ("model_sha256", json!("stale")),
            ("cache_hits", json!(-1)),
        ] {
            let mut invalid = batch.clone();
            invalid[key] = value;
            assert!(audit_batches(&[invalid], &models, "rten", &mut used).is_err());
        }
        Ok(())
    }
}
