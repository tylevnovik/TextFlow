//! Local, opt-in neural analysis. No downloads, package paths or mutable UI
//! state are accepted in a serialized query.
#![forbid(unsafe_code)]
mod batch;
mod cache;
mod classify;
mod config;
mod embeddings;
mod runtime;
mod scores;
mod segments;
pub mod speech;
use anyhow::{Result, ensure};
use batch::Batches;
pub use cache::FreshVectors;
pub use classify::{WindowEvidence, input_digest, score_margin, withheld_reason};
pub use config::*;
pub use runtime::{Local, Runtime, active_worker_pids, release_warm_worker};
pub use scores::ClassScores;

/// A failed consumer inside a shared inference pass. The workflow owns
/// decisions about independent consumers and retry, never the model.
#[derive(Debug)]
pub struct ConsumerFailure {
    pub operator: &'static str,
    message: String,
}
impl std::fmt::Display for ConsumerFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl ConsumerFailure {
    fn at(kind: &'static str) -> impl FnOnce(anyhow::Error) -> anyhow::Error {
        move |e| {
            if e.is::<Self>() {
                return e;
            }
            let message = e.to_string();
            e.context(Self {
                operator: kind,
                message,
            })
        }
    }
}
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
pub use textflow_models as models;
pub use textflow_neural::{Input, Prediction, limits as inference_limits};
pub use textflow_semantic as semantic;
use textflow_semantic::Output;
pub type Check<'a> = textflow_semantic::Check<'a>;
pub type Progress<'a> = textflow_semantic::Progress<'a>;
pub type Tokenize<'a> = dyn Fn(&str) -> Vec<String> + 'a;

/// Optional lexical refinement for EmbedRank. The Compute entry point can
/// reuse its built-in dictionary without pulling a second tagger into this crate.
pub struct KeywordTagger<'a> {
    pub name: &'static str,
    pub role: &'a dyn Fn(&str) -> semantic::KeywordRole,
}

struct Lexicon<'a> {
    tokenize: &'a Tokenize<'a>,
    tagger: KeywordTagger<'a>,
    ordered: bool,
    keyword_len: &'a dyn Fn(usize) -> usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Document<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub text: &'a str,
    pub tokens: &'a [String],
    pub year: Option<i64>,
    pub institution: &'a str,
    pub kind: &'a str,
    pub discipline: &'a str,
    pub research_group: &'a str,
}

pub struct Context<'a> {
    pub tokenize: &'a Tokenize<'a>,
    pub cache: Option<&'a Path>,
    pub refresh: Option<FreshVectors>,
    pub check: &'a Check<'a>,
    pub progress: &'a mut Progress<'a>,
}

pub fn analyze(
    plan: &Plan,
    records: &[Document<'_>],
    runtime: &mut dyn Runtime,
    context: Context<'_>,
) -> Result<Output> {
    analyze_with_tagger(
        plan,
        records,
        runtime,
        context,
        KeywordTagger {
            name: "lexical_zh_en",
            role: &semantic::keyword_role,
        },
    )
}

pub fn analyze_with_tagger(
    plan: &Plan,
    records: &[Document<'_>],
    runtime: &mut dyn Runtime,
    context: Context<'_>,
    tagger: KeywordTagger<'_>,
) -> Result<Output> {
    analyze_with_token_order(plan, records, runtime, context, tagger, true, &|i| {
        records[i].tokens.len()
    })
}

/// Use the token order policy of the preparation path, even when multiple
/// downstream analyses are evaluated with separate semantic plans.
/// `keyword_len(i)` gives the number of source tokens before any generated
/// n-gram features appended to record `i`. Only document EmbedRank uses it.
pub fn analyze_with_token_order(
    plan: &Plan,
    records: &[Document<'_>],
    runtime: &mut dyn Runtime,
    context: Context<'_>,
    tagger: KeywordTagger<'_>,
    ordered: bool,
    keyword_len: &dyn Fn(usize) -> usize,
) -> Result<Output> {
    let Context {
        tokenize,
        cache,
        refresh,
        check,
        progress,
    } = context;
    if let Err(err) = check() {
        runtime.discard();
        return Err(err);
    }
    plan.validate()?;
    ensure!(!records.is_empty(), "请先导入语料");
    let cache_namespace = runtime.cache_namespace(plan.backend)?;
    let full_recompute = refresh.is_some();
    runtime.configure_session(cache, full_recompute);
    let start = Instant::now();
    let mut output = Output {
        details: json!({"backend":plan.backend,"batch_size":plan.batch_size,"documents":records.len()}),
        ..Default::default()
    };
    let db = if plan.embedding.is_some()
        && let Some(path) = cache
    {
        match cache::VectorCache::open(path, refresh) {
            Ok(db) => Some(db),
            Err(err) => {
                output.details["cache_warning"] =
                    Value::String(format!("向量缓存不可用。本次直接计算。{err}"));
                None
            }
        }
    } else {
        None
    };
    let mut session = Batches {
        runtime,
        cache_namespace,
        cache: db,
        active: None,
        engine: None,
        audit: vec![],
        backend: plan.backend,
        batch_size: plan.batch_size,
        check,
        full_recompute,
        completed: false,
    };
    let neural = plan.sentiment || plan.ner || !plan.labels.is_empty() || !plan.stance.is_empty();
    let stop = if plan.embedding.is_none() {
        0.
    } else if neural {
        0.68
    } else {
        1.
    };
    if let Some(embedding) = &plan.embedding {
        progress(0., "检查模型和向量缓存");
        embeddings::run(
            plan,
            embedding,
            records,
            Lexicon {
                tokenize,
                tagger,
                ordered,
                keyword_len,
            },
            &mut session,
            &mut output,
            &mut |n, s| progress(n * stop, s),
        )
        .map_err(ConsumerFailure::at("semantic_embedding"))?;
        if neural {
            session.discard();
        } else {
            session.park();
        }
    }
    if neural {
        classify::run(plan, records, &mut session, &mut output, &mut |n, s| {
            progress(stop + n * (1. - stop), s)
        })?;
    }
    check()?;
    session.finish_clean();
    if let Some(cache) = &session.cache {
        cache.record(&mut output.details);
    }
    output.details["batches"] = Value::Array(std::mem::take(&mut session.audit));
    output.details["duration_ms"] = json!(start.elapsed().as_secs_f64() * 1000.);
    progress(1., "语义分析完成");
    Ok(output)
}

#[cfg(test)]
mod tests;
