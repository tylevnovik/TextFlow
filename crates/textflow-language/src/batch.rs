use crate::{
    Check, Progress, Runtime,
    cache::{self, VectorCache},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc, time::Instant};
use textflow_models::{Model, Task};
use textflow_neural::{Input, Prediction};

pub(crate) struct Batches<'a> {
    pub runtime: &'a mut dyn Runtime,
    pub cache: Option<VectorCache>,
    pub active: Option<String>,
    pub engine: Option<String>,
    pub audit: Vec<Value>,
    pub batch_size: usize,
    pub backend: crate::Backend,
    pub check: &'a Check<'a>,
}

impl Drop for Batches<'_> {
    fn drop(&mut self) {
        self.runtime.finish();
    }
}
impl Batches<'_> {
    pub(crate) fn stop(&mut self) {
        self.runtime.finish();
        self.active = None;
        self.engine = None;
    }
    pub fn run(
        &mut self,
        spec: &Model,
        items: &[Input],
        progress: &mut Progress<'_>,
    ) -> Result<Vec<Arc<Prediction>>> {
        (self.check)()?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let started = Instant::now();
        let fingerprint = spec.fingerprint();
        let embedding = spec.task == Task::Embedding;
        let cache_id = format!(
            "{}:{}:{}",
            self.backend.name(),
            env!("CARGO_PKG_VERSION"),
            fingerprint
        );
        let mut unique = HashMap::new();
        let mut output: Vec<Option<Arc<Prediction>>> = vec![None; items.len()];
        let mut todo = Vec::new();
        let mut duplicates = Vec::new();
        let mut hits = 0;
        let mut cache_warning = None;
        for (i, item) in items.iter().enumerate() {
            if i % 128 == 0 {
                (self.check)()?;
            }
            // Pairs and contextual classification never enter the vector cache.
            let key = if embedding {
                cache::key(&cache_id, item)
            } else {
                [0; 32]
            };
            if embedding {
                match unique.entry(key) {
                    std::collections::hash_map::Entry::Occupied(first) => {
                        duplicates.push((i, *first.get()));
                        continue;
                    }
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(i);
                    }
                }
                if spec.precision != "int8"
                    && let Some(c) = &self.cache
                    && let Some(row) = c.get(&key, spec.dimensions).unwrap_or_else(|e| {
                        cache_warning = Some(e.to_string());
                        None
                    })
                    && validate(&row, item, spec).is_ok()
                {
                    output[i] = Some(Arc::new(row));
                    hits += 1;
                    continue;
                }
            }
            let len =
                item.text.chars().count() + item.pair.as_ref().map_or(0, |s| s.chars().count());
            todo.push((i, key, len));
        }
        // Adjacent lengths reduce pad overhead. Stable restoration uses original index,
        // even when duplicate texts appear in different positions or labels.
        todo.sort_by_key(|(_, _, len)| *len);
        let mut batches = 0;
        let mut begin = 0;
        let mut truncated = 0;
        while begin < todo.len() {
            (self.check)()?;
            let mut end = begin + 1;
            // Keep long-context models from allocating quadratic attention matrices
            // for a full batch of unusually long records.
            while end < todo.len() && end - begin < self.batch_size {
                let tokens = (todo[end].2 + 16).min(spec.max_tokens);
                if (end - begin + 1).saturating_mul(tokens.saturating_mul(tokens)) > 2_097_152 {
                    break;
                }
                end += 1;
            }
            // Dynamic INT8 ranges can depend on every member of a batch.
            // Reuse only complete batches with the same inputs in the same order.
            if embedding
                && spec.precision == "int8"
                && let Some(cache) = &self.cache
            {
                let mut group = Sha256::new();
                for (_, key, _) in &todo[begin..end] {
                    group.update(key);
                }
                let common = group.finalize();
                let mut reuse = Vec::new();
                for (index, key, _) in &mut todo[begin..end] {
                    let mut h = Sha256::new();
                    h.update(common);
                    h.update(*key);
                    *key = h.finalize().into();
                    if let Some(row) = cache.get(key, spec.dimensions).unwrap_or_else(|e| {
                        cache_warning = Some(e.to_string());
                        None
                    }) && validate(&row, &items[*index], spec).is_ok()
                    {
                        reuse.push((*index, row));
                    }
                }
                if reuse.len() == end - begin {
                    for (index, row) in reuse {
                        output[index] = Some(Arc::new(row));
                        hits += 1;
                    }
                    begin = end;
                    progress(begin as f32 / todo.len() as f32, "复用已核验的向量批次");
                    continue;
                }
            }
            if self.active.as_ref() != Some(&spec.id) {
                self.stop();
                progress(begin as f32 / todo.len() as f32, "核验并载入本机模型");
                let engine = self.runtime.start(spec, self.check).with_context(|| {
                    format!("无法载入「{}」。请到模型中心检查是否已安装", spec.name)
                })?;
                self.active = Some(spec.id.clone());
                self.engine = Some(engine);
            }
            let range = &todo[begin..end];
            let inputs = range
                .iter()
                .map(|(i, ..)| items[*i].clone())
                .collect::<Vec<_>>();
            let values = self.runtime.predict(&inputs, self.check)?;
            ensure!(values.len() == inputs.len(), "模型返回的记录数量不符");
            for ((i, ..), row) in range.iter().zip(values) {
                validate(&row, &items[*i], spec)?;
                truncated += usize::from(row.truncated);
                output[*i] = Some(Arc::new(row));
            }
            if embedding
                && let Some(cache) = self.cache.as_mut()
                && let Err(e) = cache.save(
                    range
                        .iter()
                        .map(|(i, key, _)| (key, output[*i].as_deref().unwrap())),
                )
            {
                self.cache = None;
                cache_warning = Some(e.to_string());
            }
            begin = end;
            batches += 1;
            progress(begin as f32 / todo.len() as f32, "分批推理并恢复文档顺序");
        }
        if batches == 0 {
            progress(1., "已复用向量缓存");
        }
        self.audit.push(json!({"model":spec.id,"revision":spec.revision,"model_sha256":fingerprint,
            "engine":if batches==0{None}else{self.engine.as_deref()},"inputs":items.len(),"repeated":duplicates.len(),
            "cache_hits":hits,"cache_policy": if spec.precision=="int8"{"batch"}else{"item"},"inferred":items.len()-hits-duplicates.len()-truncated,"batches":batches,"truncated":truncated,
            "precision":spec.precision,"cache_warning":cache_warning,"duration_ms":started.elapsed().as_secs_f64()*1e3}));
        for (i, first) in duplicates {
            output[i] = output[first].clone();
        }
        output
            .into_iter()
            .map(|v| v.context("缺少推理结果"))
            .collect()
    }
}
fn validate(row: &Prediction, item: &Input, spec: &Model) -> Result<()> {
    ensure!(
        row.tokens > 0 && row.tokens <= spec.max_tokens,
        "模型返回的词元长度无效"
    );
    if row.truncated {
        ensure!(
            row.values.is_empty() && row.entities.is_empty(),
            "超长输入不应包含模型输出"
        );
        return Ok(());
    }
    ensure!(
        row.values.iter().all(|v| v.is_finite()),
        "模型输出含非有限数值"
    );
    if spec.task == Task::Ner {
        ensure!(
            row.values.is_empty()
                && row.entities.iter().all(|e| e.start < e.end
                    && item.text.get(e.start..e.end).is_some()
                    && (0.0..=1.0).contains(&e.score)
                    && !e.label.is_empty()),
            "模型返回的实体范围或置信度无效"
        );
    } else {
        ensure!(
            row.entities.is_empty() && row.values.len() == spec.dimensions,
            "模型返回的向量维数不符"
        );
        if spec.task == Task::Embedding {
            let l2 = row.values.iter().map(|x| x * x).sum::<f32>();
            ensure!(
                (0.99..=1.01).contains(&l2),
                "模型向量未归一化，无法计算余弦距离"
            );
        }
    }
    Ok(())
}
