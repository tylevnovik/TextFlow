//! Present recorded model metadata, never the current user's installed models.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Counts {
    inferred: u64,
    hits: u64,
    repeats: u64,
    batches: u64,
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
    match field(data, "backend") {
        "rten" => "RTen CPU",
        "ort" => "ONNX Runtime CPU",
        "directml" => "DirectML GPU",
        other => other,
    }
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

pub(super) fn detail(ops: &Value, data: &Value) -> Option<String> {
    let mut report = Vec::new();
    let data = if let Some(key) = data["shared_with"].as_str() {
        let label = textflow_core::semantic::title(key).unwrap_or(key);
        report.push(format!("本组推理及分析统一计入「{label}」的耗时。"));
        &ops[key]["details"]
    } else {
        data
    };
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
        groups
            .entry((id, field(batch, "precision")))
            .or_insert_with(Counts::default)
            .add(batch);
    }
    for ((id, precision), stats) in groups {
        report.push(format!(
            "{id} · {precision} · {} 批\n{}",
            stats.batches,
            stats.line()
        ));
        if let Some(hash) = data["models"][id].as_str() {
            report.push(format!("模型版本摘要 {}", clip(hash, 16)));
        }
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
