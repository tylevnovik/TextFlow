//! Local, opt-in neural analysis. No downloads, package paths or mutable UI
//! state are accepted in a serialized query.
#![forbid(unsafe_code)]
mod batch;
mod cache;
mod classify;
mod config;
mod embeddings;
mod runtime;
mod segments;
use anyhow::{Result, ensure};
use batch::Batches;
pub use cache::FreshVectors;
pub use config::*;
pub use runtime::{Local, Runtime};
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
pub use textflow_models as models;
pub use textflow_neural::{Input, Prediction};
pub use textflow_semantic as semantic;
use textflow_semantic::Output;
pub type Check<'a> = textflow_semantic::Check<'a>;
pub type Progress<'a> = textflow_semantic::Progress<'a>;
pub type Tokenize<'a> = dyn Fn(&str) -> Vec<String> + 'a;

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
    let Context {
        tokenize,
        cache,
        refresh,
        check,
        progress,
    } = context;
    check()?;
    plan.validate()?;
    ensure!(!records.is_empty(), "请先导入语料");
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
        cache: db,
        active: None,
        engine: None,
        audit: vec![],
        backend: plan.backend,
        batch_size: plan.batch_size,
        check,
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
            tokenize,
            &mut session,
            &mut output,
            &mut |n, s| progress(n * stop, s),
        )?;
        session.stop();
    }
    if neural {
        classify::run(plan, records, &mut session, &mut output, &mut |n, s| {
            progress(stop + n * (1. - stop), s)
        })?;
    }
    check()?;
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
