//! Join the original corpus (after corpus selection) with the current token
//! stream. Model inference is a projection, never part of token preparation.
use crate::{
    Document, Options, RunControl, StageRun, Tables, analysis_outputs, corpus, prepare::Prepared,
    semantic,
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{LazyLock, mpsc},
    time::Instant,
};
use textflow_kernels::runtime;

impl Options {
    pub fn required_models(&self) -> std::collections::BTreeSet<&str> {
        let mut all = std::collections::BTreeSet::new();
        if let Some(plan) = &self.semantic {
            all.extend(plan.required());
        }
        for pass in &self.analysis_passes {
            all.extend(pass.options.required_models());
        }
        for route in &self.text_routes {
            all.extend(route.options.required_models());
        }
        all
    }
    pub fn bind_models(&mut self) -> Result<()> {
        if let Some(plan) = self.semantic.as_mut() {
            plan.bind()?;
        }
        for pass in &mut self.analysis_passes {
            pass.options.bind_models()?;
        }
        for route in &mut self.text_routes {
            route.options.bind_models()?;
        }
        Ok(())
    }
    pub fn uses_models(&self) -> bool {
        self.semantic.is_some()
            || self
                .analysis_passes
                .iter()
                .any(|p| p.options.semantic.is_some())
            || self.text_routes.iter().any(|r| r.options.uses_models())
    }
}
#[derive(Default)]
pub(super) struct Sources {
    text: Vec<String>,
    fields: BTreeMap<String, Vec<String>>,
}
impl Sources {
    pub(super) fn read(docs: &[Document], options: &Options) -> Self {
        let mut data = Self::default();
        for plan in std::iter::once(options)
            .chain(options.analysis_passes.iter().map(|p| &p.options))
            .filter_map(|o| o.semantic.as_deref())
        {
            if data.text.is_empty() {
                data.text = docs
                    .iter()
                    .map(|row| row.raw_text.clone().unwrap_or_default())
                    .collect();
            }
            if let Some(r) = &plan.research {
                for field in [&r.kind_field, &r.discipline_field] {
                    data.fields.entry(field.clone()).or_insert_with(|| {
                        docs.iter()
                            .map(|doc| {
                                let v = corpus::lookup(doc, field);
                                if let Some(values) = v.as_array() {
                                    values
                                        .iter()
                                        .map(textflow_files::value_text)
                                        .collect::<Vec<_>>()
                                        .join(";")
                                } else {
                                    textflow_files::value_text(&v)
                                }
                            })
                            .collect()
                    });
                }
            }
        }
        data
    }

    pub(super) fn project(
        &self,
        plan: &semantic::Plan,
        docs: &[Prepared],
        control: &RunControl,
        tables: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<()> {
        let start = Instant::now();
        ensure!(docs.len() == self.text.len(), "原文与词项数量不一致");
        let rows = docs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (kind, discipline) = plan
                    .research
                    .as_ref()
                    .map(|r| {
                        (
                            self.fields[&r.kind_field][i].as_str(),
                            self.fields[&r.discipline_field][i].as_str(),
                        )
                    })
                    .unwrap_or_default();
                semantic::Document {
                    id: &d.id,
                    title: &d.title,
                    text: &self.text[i],
                    tokens: &d.tokens,
                    year: d.year,
                    institution: d.institution.as_deref().unwrap_or_default(),
                    kind,
                    discipline,
                }
            })
            .collect::<Vec<_>>();
        let threads = runtime::threads();
        let infer = |report: &mut dyn FnMut(f32, &'static str)| {
            let mut local = semantic::Local::new(threads, plan.backend);
            if let Some(root) = control.model_root() {
                local.set_root(root);
            }
            semantic::analyze(
                plan,
                &rows,
                &mut local,
                semantic::Context {
                    tokenize: &tokens,
                    check: &|| control.check(),
                    cache: control.vector_cache(),
                    refresh: control.refresh_vectors(),
                    progress: report,
                },
            )
        };
        // Progress may borrow the caller's SQLite transaction. Never move the
        // callback, and never park one of our own workers waiting on this pool.
        let mut relay = |p, msg| progress(0.66 + p * 0.26, msg);
        let mut results = if runtime::on_worker_thread() {
            infer(&mut relay)?
        } else {
            std::thread::scope(|scope| -> Result<_> {
                let (send, recv) = mpsc::channel();
                let job = std::thread::Builder::new()
                    .name("textflow-semantic".to_owned())
                    .spawn_scoped(scope, move || {
                        let work = move || {
                            infer(&mut |p, msg| {
                                let _ = send.send((p, msg));
                            })
                        };
                        if threads == 1 {
                            rayon::ThreadPoolBuilder::new()
                                .num_threads(1)
                                .build()?
                                .install(work)
                        } else {
                            runtime::install(work)
                        }
                    })?;
                for (p, msg) in recv {
                    relay(p, msg);
                }
                job.join()
                    .map_err(|_| anyhow::anyhow!("语义分析工作线程异常退出"))?
            })?
        };
        let mut first = true;
        for &(node, title) in semantic::NODES.iter().filter(|(id, _)| plan.enabled(id)) {
            let mut count = 0;
            for &key in analysis_outputs(node) {
                let result = results
                    .tables
                    .remove(key)
                    .with_context(|| format!("「{title}」缺少输出 {key}"))?;
                count += result.len();
                tables.extra.insert(key, result);
            }
            let mut stage = StageRun::elapsed(start, title, docs.len(), count);
            if first {
                stage.details = std::mem::take(&mut results.details);
                stage.details["models"] = json!(plan.model_versions);
                // Retain thresholds and requested counts independently from
                // the graph's internal index width. Historical exports have
                // no reason to read the user's current workflow or raw query.
                stage.details["analysis_options"] = json!(plan.analysis);
                if let Some(research) = &plan.research {
                    stage.details["research_options"] = json!(research.options);
                }
                first = false;
            } else {
                stage.duration_ms = 0.;
                stage.details = json!({"shared_with":semantic::NODES.iter().find(|(id,_)|plan.enabled(id)).map(|p|p.0),"backend":plan.backend});
            }
            // Requested worker limit, including cache hits with no inference.
            stage.details["threads"] = threads.into();
            stage.details["semantic_operator"] = node.into();
            ops.insert(node.to_owned(), stage);
        }
        ensure!(results.tables.is_empty(), "语义分析输出和注册表不符");
        Ok(())
    }
}
fn tokens(s: &str) -> Vec<String> {
    static SEGMENTER: LazyLock<jieba_rs::Jieba> = LazyLock::new(jieba_rs::Jieba::new);
    let lower = s.to_lowercase();
    if lower.chars().any(|c| ('一'..='鿿').contains(&c)) {
        SEGMENTER
            .cut(&lower, true)
            .into_iter()
            .filter(|t| t.word.chars().any(char::is_alphanumeric))
            .map(|t| t.word.to_owned())
            .collect()
    } else {
        lower
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    }
}
