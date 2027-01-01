//! Join the original corpus (after corpus selection) with the current token
//! stream. Model inference is a projection, never part of token preparation.
use crate::semantic::semantic::{KeywordRole, keyword_role};
use crate::{
    Document, Options, RunControl, StageRun, Tables, analysis_outputs, corpus, prepare::Prepared,
    semantic,
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, mpsc},
    time::Instant,
};
use textflow_kernels::runtime;

/// Preserve array joining, metadata lookup and missing-value semantics in the UI preview.
pub fn research_field(doc: &Document, field: &str) -> String {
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
}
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
    text: Vec<std::sync::Arc<str>>,
    field_breaks: HashMap<usize, serde_json::Value>,
    fields: BTreeMap<String, Vec<String>>,
    ordered: bool,
}
impl Sources {
    pub(super) fn read(docs: &[Document], options: &Options) -> Self {
        let mut data = Self {
            ordered: options.keep_original_order,
            ..Default::default()
        };
        let mut plans = std::iter::once(options)
            .chain(options.analysis_passes.iter().map(|p| &p.options))
            .filter_map(|o| o.semantic.as_deref())
            .peekable();
        if plans.peek().is_some() || options.uses_rankers() || options.needs_sentence_boundaries() {
            data.text = docs
                .iter()
                .map(|row| row.raw_text.clone().unwrap_or_default())
                .collect();
        }
        if options.uses_rankers() {
            for (index, doc) in docs.iter().enumerate() {
                let offsets = &doc.metadata["extra_metadata"]["_body_breaks"];
                if offsets
                    .as_array()
                    .is_some_and(|offsets| !offsets.is_empty())
                {
                    data.field_breaks.insert(index, offsets.clone());
                }
            }
        }
        for plan in plans {
            if let Some(r) = &plan.research {
                for field in [&r.kind_field, &r.discipline_field, &r.group_field] {
                    if field.is_empty() {
                        continue;
                    }
                    data.fields.entry(field.clone()).or_insert_with(|| {
                        docs.iter().map(|doc| research_field(doc, field)).collect()
                    });
                }
            }
        }
        data
    }

    /// The text path owns the ordering policy, including for secondary
    /// analysis passes. A sorted stream cannot recover source adjacency.
    pub(super) fn raw_text(&self, i: usize) -> Option<&str> {
        self.text
            .get(i)
            .map(AsRef::as_ref)
            .filter(|text| self.ordered && !text.is_empty())
    }

    pub(super) fn keyword_context(&self, i: usize) -> Option<std::borrow::Cow<'_, str>> {
        let text = self.raw_text(i)?;
        Some(match self.field_breaks.get(&i) {
            Some(offsets) => crate::keyword_context(text, offsets),
            None => text.into(),
        })
    }

    pub(super) fn multiple_fields(&self, i: usize) -> bool {
        self.field_breaks.contains_key(&i)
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
                let (kind, discipline, research_group) = plan
                    .research
                    .as_ref()
                    .map(|r| {
                        (
                            self.fields[&r.kind_field][i].as_str(),
                            self.fields[&r.discipline_field][i].as_str(),
                            self.fields
                                .get(&r.group_field)
                                .map_or("", |v| v[i].as_str()),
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
                    research_group,
                }
            })
            .collect::<Vec<_>>();
        let threads = runtime::threads();
        let infer = |report: &mut dyn FnMut(f32, &'static str)| {
            let mut local = semantic::Local::new(threads, plan.backend);
            if let Some(root) = control.model_root() {
                local.set_root(root);
            }
            semantic::semantic::with_host_budget(control.memory_budget()?.usable_bytes, || {
                semantic::analyze_with_token_order(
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
                    semantic::KeywordTagger {
                        name: "jieba_zh_lexical_en",
                        role: &keyword_tagger(),
                    },
                    self.ordered,
                    &|i| docs[i].keyword_tokens().len(),
                )
            })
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
                    .spawn_scoped(
                        scope,
                        runtime::bind_pool(move || {
                            let work = move || {
                                infer(&mut |p, msg| {
                                    let _ = send.send((p, msg));
                                })
                            };
                            if threads == 1 {
                                runtime::with_threads(1, || runtime::install(work))
                                    .map_err(anyhow::Error::msg)?
                            } else {
                                runtime::install(work)
                            }
                        }),
                    )?;
                for (p, msg) in recv {
                    relay(p, msg);
                }
                job.join()
                    .map_err(|_| anyhow::anyhow!("语义分析工作线程异常退出"))?
            })?
        };
        let research_coverage = results.details.get("research").cloned();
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
            if node == "semantic_research"
                && !stage.details["research"].is_object()
                && let Some(info) = &research_coverage
            {
                // Per-instance diagnostics must survive op re-keying and pass merging.
                stage.details["research_coverage"] = info.clone();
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
static SEGMENTER: LazyLock<jieba_rs::Jieba> = LazyLock::new(jieba_rs::Jieba::new);

fn keyword_tagger() -> impl Fn(&str) -> KeywordRole {
    // Bound the cache of this run's dictionary lookups. Unknown terms,
    // including user-preserved compounds, must never be split by the tagger.
    let cache = RefCell::new(HashMap::<String, KeywordRole>::new());
    move |token| {
        if token.is_ascii() {
            return keyword_role(token);
        }
        if let Some(&role) = cache.borrow().get(token) {
            return role;
        }
        let mut role = keyword_role(token);
        if role != KeywordRole::Boundary
            && token.chars().any(semantic::semantic::compact_script)
            && SEGMENTER.has_word(token)
            && let [tag] = SEGMENTER.tag(token, false).as_slice()
        {
            role = match tag.tag {
                "vn" | "an" | "i" | "j" | "l" | "eng" | "x" => KeywordRole::Head,
                t if t.starts_with('n') => KeywordRole::Head,
                "a" | "ag" | "b" | "z" => KeywordRole::Modifier,
                _ => KeywordRole::Boundary,
            };
        }
        let mut cache = cache.borrow_mut();
        if cache.len() >= 8192 {
            // Let frequent terms from a later domain enter the bounded cache.
            cache.clear();
        }
        cache.insert(token.to_owned(), role);
        role
    }
}

fn tokens(s: &str) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_keyword_pass_obeys_the_preparation_order() {
        let docs = [Document {
            raw_text: Some("wind and power".into()),
            ..Default::default()
        }];
        let mut options = Options::default();
        assert!(Sources::read(&docs, &options).raw_text(0).is_none());
        options.analysis_passes.push(crate::AnalysisPass {
            options: Options {
                keywords: true,
                keyword_method: crate::KeywordMethod::Rake,
                ..Default::default()
            },
            bindings: vec![],
        });
        assert_eq!(
            Sources::read(&docs, &options).raw_text(0),
            Some("wind and power")
        );
        options.keep_original_order = false;
        options.semantic = Some(Box::default());
        let sources = Sources::read(&docs, &options);
        assert!(sources.raw_text(0).is_none());
        assert_eq!(&*sources.text[0], "wind and power");
    }

    #[test]
    fn keyword_tagger_handles_mixed_tokens_and_preserves_compounds() {
        let tag = keyword_tagger();
        for _ in 0..2 {
            assert_eq!(tag("城市"), KeywordRole::Head);
            assert_eq!(tag("分析"), KeywordRole::Head);
            assert_eq!(tag("清洁"), KeywordRole::Modifier);
            assert_eq!(tag("推动"), KeywordRole::Boundary);
            assert_eq!(tag("以及"), KeywordRole::Boundary);
            assert_eq!(tag("水资源与城市交通"), KeywordRole::Head);
            assert_eq!(tag("proposes"), KeywordRole::Boundary);
            assert_eq!(tag("rare"), KeywordRole::Modifier);
        }
    }
}
