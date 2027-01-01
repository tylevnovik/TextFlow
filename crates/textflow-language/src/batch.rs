use crate::{
    Check, Progress, Runtime,
    cache::{self, VectorCache},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc, time::Instant};
use textflow_models::{Model, Task};
use textflow_neural::{Batch, BatchGroup, Input, MAX_GROUP_ROWS, Prediction, limits};

type Todo = (usize, [u8; 32], usize);

fn batch_end(todo: &[Todo], begin: usize, size: usize, max_tokens: usize) -> usize {
    let mut end = begin + 1;
    // Keep long-context models from allocating quadratic attention matrices
    // for a full batch of unusually long records.
    while end < todo.len() && end - begin < size {
        let width = limits::estimated_width(todo[end].2 as u64, max_tokens);
        if end - begin >= limits::logical_rows(size, width) {
            break;
        }
        end += 1;
    }
    end
}

fn reuse_batch(
    cache: &VectorCache,
    todo: &mut [Todo],
    output: &mut [Option<Arc<Prediction>>],
    items: &[Input],
    spec: &Model,
    warning: &mut Option<String>,
) -> bool {
    let mut group = Sha256::new();
    for (_, key, _) in todo.iter() {
        group.update(key);
    }
    let common = group.finalize();
    let mut reuse = Vec::new();
    // Always derive the key of every row, even if the first one is a miss.
    for (index, key, _) in todo.iter_mut() {
        let mut h = Sha256::new();
        h.update(common);
        h.update(*key);
        *key = h.finalize().into();
        if let Some(row) = cache.get(key, spec.dimensions).unwrap_or_else(|e| {
            *warning = Some(e.to_string());
            None
        }) && validate(&row, &items[*index], spec).is_ok()
        {
            reuse.push((*index, row));
        }
    }
    if reuse.len() != todo.len() {
        return false;
    }
    for (index, row) in reuse {
        output[index] = Some(Arc::new(row));
    }
    true
}

pub(crate) struct Batches<'a> {
    pub runtime: &'a mut dyn Runtime,
    pub cache_namespace: String,
    pub cache: Option<VectorCache>,
    pub active: Option<String>,
    pub engine: Option<String>,
    pub audit: Vec<Value>,
    pub batch_size: usize,
    pub backend: crate::Backend,
    pub check: &'a Check<'a>,
    pub full_recompute: bool,
    pub completed: bool,
}

impl Drop for Batches<'_> {
    fn drop(&mut self) {
        if !self.completed || self.full_recompute || (self.check)().is_err() {
            self.runtime.discard();
        } else {
            self.runtime.finish();
        }
    }
}
impl Batches<'_> {
    pub(crate) fn park(&mut self) {
        if self.full_recompute {
            self.runtime.discard();
        } else {
            self.runtime.finish();
        }
        self.active = None;
        self.engine = None;
    }
    pub(crate) fn discard(&mut self) {
        self.runtime.discard();
        self.active = None;
        self.engine = None;
    }
    pub(crate) fn finish_clean(&mut self) {
        self.completed = true;
        self.park();
    }
    fn ensure_active(&mut self, spec: &Model) -> Result<()> {
        if self.active.as_ref() == Some(&spec.id) {
            return Ok(());
        }
        if self.active.is_some() {
            self.discard();
        }
        let engine = self
            .runtime
            .start(spec, self.check)
            .inspect_err(|_| self.discard())
            .with_context(|| {
                if self.backend.specialized_gpu() {
                    "无法初始化 Vulkan，请检查显卡驱动，或将推理引擎改为 RTen CPU".to_owned()
                } else {
                    format!("无法载入「{}」。请到模型中心检查是否已安装", spec.name)
                }
            })?;
        self.active = Some(spec.id.clone());
        self.engine = Some(engine);
        Ok(())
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
        let (mut precision, quantization) = self.backend.precision(&spec.id, &spec.precision);
        let mut namespace = self.cache_namespace.clone();
        if self.backend.specialized_gpu() {
            // Device selection can silently change the arithmetic even with
            // identical model bytes and backend name. Resolve it before lookup.
            if self.active.as_ref() != Some(&spec.id) {
                progress(0., "检查 Vulkan 设备与计算精度");
            }
            self.ensure_active(spec)?;
            let engine = self.engine.as_deref().context("缺少 Vulkan 引擎信息")?;
            precision = self
                .backend
                .gpu_precision(engine)
                .context("未知的 Vulkan 计算精度")?;
            let profile = self.runtime.gpu_profile().unwrap_or("external");
            namespace = format!("{namespace}:{engine}:{profile}");
        }
        // Grouping is a transport optimization. The original ONNX INT8 graph
        // still sees exactly the same ordered batch as the default backend.
        let batch_cache = quantization == "onnx_dynamic";
        let cache_id = format!(
            "{}:{}:{}",
            namespace,
            env!("CARGO_PKG_VERSION"),
            fingerprint
        );
        let mut unique = HashMap::new();
        let mut output: Vec<Option<Arc<Prediction>>> = vec![None; items.len()];
        let mut todo = Vec::new();
        let mut duplicates = Vec::new();
        let mut hits = 0;
        let mut cache_warning = None;
        let mut lookup_keys = Vec::new();
        let mut lookup_indices = Vec::new();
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
                if !batch_cache && self.cache.is_some() {
                    lookup_keys.push(key);
                    lookup_indices.push(i);
                    continue;
                }
            }
            let len =
                item.text.chars().count() + item.pair.as_ref().map_or(0, |s| s.chars().count());
            todo.push((i, key, len));
        }
        if !lookup_keys.is_empty()
            && let Some(c) = &self.cache
        {
            match c.get_batch(&lookup_keys, spec.dimensions) {
                Ok(found) => {
                    for ((i, key), maybe) in lookup_indices.into_iter().zip(lookup_keys).zip(found)
                    {
                        let item = &items[i];
                        if let Some(row) = maybe
                            && validate(&row, item, spec).is_ok()
                        {
                            output[i] = Some(Arc::new(row));
                            hits += 1;
                            continue;
                        }
                        let len = item.text.chars().count()
                            + item.pair.as_ref().map_or(0, |s| s.chars().count());
                        todo.push((i, key, len));
                    }
                }
                Err(e) => {
                    cache_warning = Some(e.to_string());
                    for (i, key) in lookup_indices.into_iter().zip(lookup_keys) {
                        let item = &items[i];
                        let len = item.text.chars().count()
                            + item.pair.as_ref().map_or(0, |s| s.chars().count());
                        todo.push((i, key, len));
                    }
                }
            }
        }
        // Adjacent lengths reduce pad overhead. Stable restoration uses original index,
        // even when duplicate texts appear in different positions or labels.
        todo.sort_by_key(|(_, _, len)| *len);
        let mut batches = 0;
        let lanes = self.backend.group_capacity(self.runtime.group_size());
        let mut begin = 0;
        // Preflight cache lookups, including entire dynamic-INT8 batches,
        // before the SQLite connection is lent to the writer. Keep only
        // ranges here: the runtime materializes at most two groups of text.
        struct Group {
            ranges: Vec<std::ops::Range<usize>>,
            len: usize,
            end: usize,
        }
        let mut planned = Vec::new();
        let mut truncated = 0;
        while begin < todo.len() {
            let mut limit = lanes;
            let mut ranges = Vec::new();
            let mut len = 0;
            while begin < todo.len() && ranges.len() < limit {
                (self.check)()?;
                let end = batch_end(&todo, begin, self.batch_size, spec.max_tokens);
                if ranges.is_empty() {
                    limit = self.backend.group_limit(lanes, end - begin);
                }
                if len + end - begin > MAX_GROUP_ROWS {
                    break;
                }
                let range = begin..end;
                begin = end;
                if embedding
                    && batch_cache
                    && let Some(cache) = &self.cache
                    && reuse_batch(
                        cache,
                        &mut todo[range.clone()],
                        &mut output,
                        items,
                        spec,
                        &mut cache_warning,
                    )
                {
                    hits += range.len();
                    if ranges.is_empty() {
                        break;
                    }
                } else {
                    len += range.len();
                    ranges.push(range);
                }
            }
            if ranges.is_empty() {
                if planned.is_empty() {
                    progress(begin as f32 / todo.len() as f32, "复用已核验的向量批次");
                }
                continue;
            }
            batches += ranges.len();
            planned.push(Group {
                ranges,
                len,
                end: begin,
            });
        }
        let groups = planned.len();
        if let Some(first) = planned.first() {
            if self.active.as_ref() != Some(&spec.id) {
                progress(
                    first.ranges[0].start as f32 / todo.len() as f32,
                    "核验并载入本机模型",
                );
                self.ensure_active(spec)?;
            }
            let mut requests = planned.iter().map(|group| BatchGroup {
                batches: group
                    .ranges
                    .iter()
                    .map(|r| Batch {
                        items: todo[r.clone()]
                            .iter()
                            .map(|(i, ..)| items[*i].clone())
                            .collect(),
                    })
                    .collect(),
            });
            let runtime = &mut self.runtime;
            let check = self.check;
            let writing = embedding && self.cache.is_some();
            let target = self.cache.as_mut().filter(|_| writing);
            let warning = cache::with_writer(target, |save| {
                let mut done = 0;
                let mut pending = Vec::new();
                runtime.predict_series(
                    &mut requests,
                    &mut |values| {
                        let group = planned.get(done).context("模型返回了额外的批次组")?;
                        ensure!(values.len() == group.len, "模型返回的记录数量不符");
                        let indices = group.ranges.iter().flat_map(|r| &todo[r.clone()]);
                        for (&(i, key, _), row) in indices.zip(values) {
                            validate(&row, &items[i], spec)?;
                            truncated += usize::from(row.truncated);
                            let row = Arc::new(row);
                            if writing {
                                pending.push((key, Arc::clone(&row)));
                            }
                            output[i] = Some(row);
                        }
                        done += 1;
                        progress(
                            if done == groups {
                                1.
                            } else {
                                group.end as f32 / todo.len() as f32
                            },
                            "分批推理并恢复文档顺序",
                        );
                        check()?;
                        if writing && (done.is_multiple_of(4) || done == groups) {
                            save(std::mem::take(&mut pending));
                        }
                        Ok(())
                    },
                    check,
                )?;
                ensure!(done == groups, "模型返回的批次组不足");
                check()
            })?;
            if let Some(warning) = warning {
                self.cache = None;
                cache_warning = Some(warning);
            }
            check()?;
        }
        if batches == 0 {
            progress(1., "已复用向量缓存");
        }
        let mut audit = json!({
            "model":spec.id, "revision":spec.revision, "model_sha256":fingerprint,
            "engine":if batches == 0 { None } else { self.engine.as_deref() },
            "inputs":items.len(), "repeated":duplicates.len(), "cache_hits":hits,
            "cache_policy": if !embedding { "none" } else if batch_cache { "batch" } else { "item" },
            "inferred":items.len()-hits-duplicates.len()-truncated,
            "batches":batches, "truncated":truncated, "groups":groups,
            "weight_precision":spec.precision, "precision":precision,
            "activation_quantization":quantization,
            "cache_warning":cache_warning, "duration_ms":started.elapsed().as_secs_f64()*1e3
        });
        if self.backend.specialized_gpu() {
            audit["gpu_profile"] = json!(self.runtime.gpu_profile());
            if embedding {
                audit["cache_engine"] = json!(self.engine);
            }
        }
        self.audit.push(audit);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logical_batch_boundary_preserves_the_original_character_budget() {
        for model_limit in [256, 512, 8192] {
            for size in 1usize..=64 {
                for chars in [0usize, 32, 165, 166, 240, 496, 497, 1008, 1009, 2048, 8192] {
                    let todo = vec![(0, [0; 32], chars); 65];
                    let tokens = (chars + 16).min(model_limit);
                    let expected = size.min((2_097_152 / (tokens * tokens)).max(1));
                    assert_eq!(batch_end(&todo, 1, size, model_limit), 1 + expected);
                }
            }
        }
    }
}
