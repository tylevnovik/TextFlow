//! Present recorded model metadata, never the current user's installed models.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Counts {
    inferred: u64,
    hits: u64,
    repeats: u64,
    batches: u64,
    groups: u64,
    overflows: u64,
}
impl Counts {
    fn add(&mut self, b: &Value) {
        self.inferred = self
            .inferred
            .saturating_add(b["inferred"].as_u64().unwrap_or(0));
        self.hits = self
            .hits
            .saturating_add(b["cache_hits"].as_u64().unwrap_or(0));
        self.repeats = self
            .repeats
            .saturating_add(b["repeated"].as_u64().unwrap_or(0));
        self.batches = self
            .batches
            .saturating_add(b["batches"].as_u64().unwrap_or(0));
        self.groups = self
            .groups
            .saturating_add(b["groups"].as_u64().unwrap_or(0));
        self.overflows = self
            .overflows
            .saturating_add(b["truncated"].as_u64().unwrap_or(0));
    }
    fn line(&self) -> String {
        let mut line = format!(
            "推理 {} 条 · 缓存命中 {} 条 · 批内复用 {} 条",
            self.inferred, self.hits, self.repeats
        );
        if self.overflows != 0 {
            line.push_str(&format!(" · 超长重分 {} 条", self.overflows));
        }
        line
    }
}

fn backend(data: &Value) -> &str {
    textflow_core::semantic::backend_label(field(data, "backend"))
}
pub(super) fn summary(trace: &Value) -> Option<String> {
    if trace["result_reuse_source"].is_string() {
        return None;
    }
    let mut runs = BTreeMap::new();
    for op in trace.get("operations")?.as_object()?.values() {
        let data = &op["details"];
        for batch in rows(&data["batches"]) {
            let key = (field(batch, "model"), backend(data));
            if !key.0.is_empty() {
                runs.entry(key).or_insert_with(Counts::default).add(batch);
            }
        }
    }
    if runs.is_empty() {
        return None;
    }
    Some(
        runs.iter()
            .map(|((model, backend), c)| format!("{model} · {backend}\n{}", c.line()))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn keyword_detail(audit: &Value) -> Option<String> {
    let method = match field(audit, "method") {
        "document_phrase_cosine" | "keybert" => "KeyBERT",
        "embedrank" => "EmbedRank",
        _ => return None,
    };
    // KeyBERT records from before MMR was introduced omit the flag.
    let mut line = if audit["mmr"] == true {
        let mut line = format!("{method} · MMR 已开启");
        if let Some(weight) = audit["mmr_lambda"].as_f64() {
            line.push_str(&format!(" · 相关性权重 λ = {weight}"));
        }
        line
    } else {
        format!("{method} · MMR 已关闭")
    };
    if let (Some(limit), Some(k)) = (
        audit["candidate_limit"].as_u64(),
        audit["keyword_k"].as_u64(),
    ) {
        line.push_str(&format!(
            "\n每个单元最多比较 {limit} 个候选，最多保留 {k} 个关键词。"
        ));
    }
    Some(line)
}

pub(super) fn detail(ops: &Value, data: &Value) -> Option<String> {
    let mut report = Vec::new();
    // The owner carries a whole group's audit, including other nodes' results.
    let keywords = data["semantic_operator"] == "semantic_keywords";
    let data = if let Some(key) = data["shared_with"].as_str() {
        let label = textflow_core::semantic::title(key).unwrap_or(key);
        report.push(format!("本组推理及分析统一计入「{label}」的耗时。"));
        &ops[key]["details"]
    } else {
        data
    };
    if keywords && let Some(line) = keyword_detail(&data["analysis"]["keywords"]) {
        report.push(line);
    }
    if data["batches"].is_array() {
        let threads = data["threads"]
            .as_u64()
            .map(|n| format!(" · 线程上限 {n}"))
            .unwrap_or_default();
        report.push(format!(
            "{}{threads} · 每批最多 {} 条 · 本组计算 {:.1} ms",
            backend(data),
            display(&data["batch_size"]),
            data["duration_ms"].as_f64().unwrap_or_default()
        ));
    }
    let embedding = &data["embedding"];
    if let Some(n) = embedding["units"].as_u64() {
        let unit = match field(embedding, "unit") {
            "sentence" => "句子",
            "paragraph" => "段落",
            _ => "文档",
        };
        let source = match field(embedding, "source") {
            "title_body" => "标题与正文",
            "terms" => "处理后词项",
            _ => "正文",
        };
        report.push(format!(
            "{source} · {n} 个{unit} · {} 维 · {} 个长文分段 · 跳过空文本 {} 篇",
            display(&embedding["dimensions"]),
            display(&embedding["windows"]),
            display(&embedding["skipped_empty"])
        ));
    }
    let mut groups = BTreeMap::new();
    let mut warnings = BTreeSet::new();
    let mut engines = BTreeSet::new();
    let mut cached_engines = BTreeSet::new();
    if let Some(s) = data["cache_warning"].as_str() {
        warnings.insert(s);
    }
    for batch in rows(&data["batches"]) {
        let id = field(batch, "model");
        if id.is_empty() {
            continue;
        }
        if let Some(s) = batch["cache_warning"].as_str() {
            warnings.insert(s);
        }
        if let Some(engine) = batch["engine"].as_str() {
            engines.insert(engine);
        } else if let Some(engine) = batch["cache_engine"].as_str() {
            cached_engines.insert(engine);
        }
        groups
            .entry((id, textflow_core::semantic::precision_label(batch)))
            .or_insert_with(Counts::default)
            .add(batch);
    }
    for ((id, precision), stats) in groups {
        let submitted = if stats.groups > 0 && stats.groups < stats.batches {
            format!(" · 分 {} 组提交", stats.groups)
        } else {
            String::new()
        };
        report.push(format!(
            "{id} · {precision} · {} 批{submitted}\n{}",
            stats.batches,
            stats.line()
        ));
        if let Some(hash) = data["models"][id].as_str() {
            report.push(format!("模型版本摘要 {}", clip(hash, 16)));
        }
    }
    for engine in cached_engines.difference(&engines) {
        report.push(format!("缓存向量的计算引擎 {engine}"));
    }
    for engine in engines {
        report.push(format!("实际引擎 {engine}"));
    }
    for msg in warnings {
        report.push(format!("缓存提示 · {msg}"))
    }
    (!report.is_empty()).then(|| report.join("\n"))
}
#[cfg(test)]
mod tests {
    use super::{detail, summary};
    use serde_json::json;
    #[test]
    fn only_the_keyword_node_shows_its_shared_ranking() {
        let ops = json!({
            "@emb":{"details":{"semantic_operator":"semantic_embedding",
                "analysis":{"keywords":{"method":"embedrank","mmr":true,
                    "mmr_lambda":0.43,"candidate_limit":32,"keyword_k":6}}}},
            "@kw":{"details":{"semantic_operator":"semantic_keywords","shared_with":"@emb"}},
            "@map":{"details":{"semantic_operator":"semantic_map","shared_with":"@emb"}}
        });
        let info = detail(&ops, &ops["@kw"]["details"]).unwrap();
        assert!(info.contains("EmbedRank · MMR 已开启 · 相关性权重 λ = 0.43"));
        assert!(info.contains("最多比较 32 个候选，最多保留 6 个关键词"));
        for key in ["@emb", "@map"] {
            let info = detail(&ops, &ops[key]["details"]).unwrap_or_default();
            assert!(!info.contains("EmbedRank") && !info.contains("MMR"));
        }
    }

    #[test]
    fn legacy_and_standalone_keyword_details_use_only_the_recorded_method() {
        let mut data = json!({"semantic_operator":"semantic_keywords",
            "analysis":{"keywords":{"method":"document_phrase_cosine"}}});
        let ops = json!({});
        assert_eq!(detail(&ops, &data).unwrap(), "KeyBERT · MMR 已关闭");
        data["analysis"]["keywords"] = json!({"method":"embedrank","mmr":false,"mmr_lambda":0.3});
        assert_eq!(detail(&ops, &data).unwrap(), "EmbedRank · MMR 已关闭");
        data["analysis"]["keywords"] =
            json!({"method":"document_phrase_cosine","mmr":true,"mmr_lambda":0.0});
        assert!(detail(&ops, &data).unwrap().contains("λ = 0"));
        data["analysis"]["keywords"] = json!({});
        assert!(detail(&ops, &data).is_none());
    }

    #[test]
    fn recorded_cpu_policy_survives_cache_hits_and_reports_the_actual_kernel() {
        let details = json!({"backend":"specialized_q8","threads":6,"batch_size":16,"batches":[
            {"model":"bge","precision":"int8","weight_precision":"fp32","activation_quantization":"per_token",
            "batches":6,"groups":1,"inferred":90,"engine":"specialized_q8/1+x64-vnni+int8-token+avx512vnni"},
            {"model":"bge","precision":"int8","weight_precision":"fp32","activation_quantization":"per_token",
            "batches":0,"groups":0,"cache_hits":4,"engine":null}
        ]});
        let info = detail(&json!({}), &details).unwrap();
        assert!(info.contains("FP32 转 INT8 · 逐词元量化"));
        assert!(info.contains("6 批 · 分 1 组提交"));
        assert!(info.contains("缓存命中 4 条") && info.contains("avx512vnni"));
    }

    #[test]
    fn gpu_history_distinguishes_cached_vectors_from_live_execution() {
        let details = json!({"backend":"specialized_gpu","threads":4,"batch_size":16,"batches":[
            {"model":"bge","precision":"fp32","weight_precision":"int8","gpu_profile":"abc",
            "batches":0,"groups":0,"cache_hits":4,"engine":null,
            "cache_engine":"specialized_gpu/2+fp32+vk-tiled"}
        ]});
        let info = detail(&json!({}), &details).unwrap();
        assert!(info.contains("FP32 · Vulkan 分块"));
        assert!(info.contains("缓存向量的计算引擎 specialized_gpu/2+fp32+vk-tiled"));
        assert!(!info.contains("实际引擎"));
    }

    #[test]
    fn shared_history_counts_inference_only_once() {
        let mut trace = json!({"operations":{
           "@emb":{"details":{"backend":"rten","threads":4,"batch_size":16,"batches":[{"model":"bge","inferred":4,"repeated":1,"cache_hits":6,"truncated":2},{"model":"bge","inferred":2,"cache_hits":3}]}},
           "@map":{"details":{"shared_with":"@emb"}}
        }});
        let summary_text = summary(&trace).unwrap();
        assert!(summary_text.contains("推理 6 条") && summary_text.contains("命中 9 条"));
        assert_eq!(summary_text.matches("bge").count(), 1);
        let info = detail(
            &trace["operations"],
            &trace["operations"]["@map"]["details"],
        )
        .unwrap();
        assert!(info.contains("@emb") && info.contains("命中 9 条"));
        assert!(info.contains("线程上限 4") && info.contains("超长重分 2 条"));
        trace["result_reuse_source"] = "old".into();
        assert!(summary(&trace).is_none());
    }
}
