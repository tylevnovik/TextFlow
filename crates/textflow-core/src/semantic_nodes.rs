//! Native-only workflow catalog. Ports name the actual tables, so exports and
//! history can follow distinct instances through joins, previews and reruns.
use crate::semantic::{
    self,
    models::{self, Task},
};
use serde_json::{Value, json};

pub(crate) const INPUTS: &[&str] = &[
    "semantic_embedding",
    "semantic_sentiment",
    "semantic_ner",
    "semantic_zero_shot",
    "semantic_stance",
];

fn param(key: &str, label: &str, value: impl Into<Value>, help: &str) -> Value {
    let value = value.into();
    let kind = match value {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        _ => "string",
    };
    json!({"param_id":key,"label":label,"kind":kind,"default_value":value,"description":help})
}
fn select(key: &str, label: &str, default: &str, items: &[(&str, &str)]) -> Value {
    let options = items
        .iter()
        .map(|(value, name)| json!({"value":value,"label":name}))
        .collect::<Vec<_>>();
    json!({"param_id":key,"label":label,"kind":"enum","default_value":default,"options":options})
}

fn fields(kind: &str) -> (&'static str, Vec<Value>) {
    match kind {
        "semantic_embedding" => {
            let models = models::catalog()
                .iter()
                .filter(|m| m.task == Task::Embedding)
                .map(|m| (m.id.as_str(), m.name.as_str()))
                .collect::<Vec<_>>();
            (
                "按文档、段落或句子计算本地向量。同一组下游分析共享向量、索引和推理设置。",
                vec![
                    select("model", "向量模型", "bge-small-zh-v1.5", &models),
                    select(
                        "source",
                        "文本来源",
                        "original",
                        &[
                            ("original", "正文"),
                            ("title_body", "标题与正文"),
                            ("terms", "处理后的词项"),
                        ],
                    ),
                    select(
                        "unit",
                        "计算单位",
                        "document",
                        &[
                            ("document", "文档"),
                            ("paragraph", "段落"),
                            ("sentence", "句子"),
                        ],
                    ),
                    param(
                        "window_chars",
                        "长文分段字数",
                        320,
                        "32 至 2048 字。遇到模型长度限制会继续分段。",
                    ),
                    param(
                        "export_vectors",
                        "在结果中保留向量",
                        true,
                        "关闭后仍可供下游分析使用，可缩小结果文件。",
                    ),
                    select(
                        "index",
                        "近邻索引",
                        "auto",
                        &[
                            ("auto", "按规模自动选择"),
                            ("exact", "精确搜索"),
                            ("hnsw", "HNSW 近似搜索"),
                        ],
                    ),
                    param(
                        "top_k",
                        "近邻与检索数量",
                        10,
                        "每个单元最多保留 1 至 256 个候选。",
                    ),
                    param(
                        "batch_size",
                        "推理批次大小",
                        16,
                        "1 至 64。大模型内存不足时请降低。",
                    ),
                    select(
                        "backend",
                        "本组推理引擎",
                        "rten",
                        &[
                            ("rten", "RTen · Rust CPU"),
                            ("ort", "ONNX Runtime · CPU 加速包"),
                            ("directml", "DirectML · Windows GPU 加速包"),
                        ],
                    ),
                ],
            )
        }
        "semantic_neighbors" => (
            "按余弦相似度连接近邻，查看相关文本及关系强度。",
            vec![param(
                "min_similarity",
                "最低相似度",
                0.5,
                "取值为 −1 至 1。",
            )],
        ),
        "semantic_duplicates" => (
            "列出疑似重复的文本和相似度，保留原始语料供人工复核。",
            vec![param(
                "duplicate_threshold",
                "重复阈值",
                0.94,
                "建议从 0.94 起，按语料复核后调整。",
            )],
        ),
        "semantic_search" => (
            "用自然语言检索相关文档，可融合 BM25 词项排序。",
            vec![
                param("query", "检索内容", "", "可输入一句话，最多 384 字。"),
                param(
                    "hybrid",
                    "融合 BM25 词项排序",
                    true,
                    "兼顾语义相近与专有词命中。",
                ),
            ],
        ),
        "semantic_rerank" => ("用跨编码器对检索候选逐一打分，重新排列相关性。", vec![]),
        "semantic_clusters" => (
            "将相近的文本分组，列出各组代表文档。",
            vec![param("cluster_k", "聚类数量", 5, "1 至 128 组。")],
        ),
        "semantic_projection" => (
            "将高维向量投影到二维，按语义主题或聚类结果着色。",
            vec![select(
                "projection",
                "降维方法",
                "umap",
                &[("umap", "UMAP · 局部邻域"), ("pca", "PCA · 主成分")],
            )],
        ),
        "semantic_topics" => (
            "从相邻文本中识别密度主题，输出文档归属和主题代表词。",
            vec![param(
                "min_topic_size",
                "最小主题规模",
                3,
                "至少 2 个文本单元。",
            )],
        ),
        "semantic_keywords" => (
            "以词组和原文的向量相似度为候选关键词打分。",
            vec![
                param("keyword_k", "每篇关键词数", 5, "最多 64 个。"),
                param(
                    "candidate_limit",
                    "每篇候选上限",
                    16,
                    "会计算候选词组的向量。上限越大，运行越久。",
                ),
            ],
        ),
        "semantic_research" => (
            "按年份追踪主题、论文与专利、学科和机构方向。请映射年份与机构，按文档计算。",
            vec![
                param(
                    "kind_field",
                    "文献类型字段",
                    "source",
                    "例如含有论文或专利的元数据列。",
                ),
                param(
                    "discipline_field",
                    "学科字段",
                    "discipline",
                    "例如研究领域或 CPC 分类。",
                ),
                param("top_k", "保留关联数", 5, "1 至 128 条。"),
                param("min_similarity", "关联最低相似度", 0.6, "取值为 −1 至 1。"),
                param(
                    "prior_limit",
                    "前序文档候选上限",
                    4096,
                    "新颖度仅比较早于当前文档的年份。",
                ),
                param("cluster_k", "研究方向分组数", 8, "1 至 128 组。"),
            ],
        ),
        "semantic_sentiment" => ("用中文情感模型估计原文的正负向倾向与分数。", vec![]),
        "semantic_ner" => ("标记中文原文中的人名、地名、机构等实体及其位置。", vec![]),
        "semantic_zero_shot" => (
            "输入候选类别，用多语种自然语言推理模型为原文分类。",
            vec![param(
                "labels",
                "候选类别",
                "科技，教育，经济，环境",
                "用逗号分隔 2 至 32 个类别，每项最多 60 字。",
            )],
        ),
        "semantic_stance" => (
            "估计原文对指定观点的支持、反对或中立倾向，供人工核对。",
            vec![param(
                "claim",
                "目标观点",
                "",
                "用一句陈述句表达观点，最多 160 字。",
            )],
        ),
        _ => unreachable!("unregistered native language node"),
    }
}

fn layout(kind: &str, p: &Value) -> Value {
    let key = p["param_id"].as_str().unwrap();
    let widget = match p["kind"].as_str() {
        Some("enum") => "select",
        Some("boolean") => "switch",
        Some("number") => "number",
        _ => "text",
    };
    let mut v = json!({"config_key":key,"label":p["label"],"widget":widget});
    let (min, max) = match key {
        "top_k" if kind == "semantic_embedding" => (1, 256),
        "cluster_k" | "top_k" => (1, 128),
        "window_chars" => (32, 2048),
        "batch_size" | "keyword_k" => (1, 64),
        "candidate_limit" => (1, 256),
        "min_topic_size" => (2, 4096),
        "prior_limit" => (1, 100000),
        "min_similarity" | "duplicate_threshold" => (-1, 1),
        _ => return v,
    };
    v["min"] = json!(min);
    v["max"] = json!(max);
    v["step"] = if min < 0 { json!(0.01) } else { json!(1) };
    v
}

pub(crate) fn input(kind: &str) -> (&'static str, &'static str, &'static str) {
    if INPUTS.contains(&kind) {
        ("token_corpus_in", "SemanticInput", "原文与词项")
    } else if kind == "semantic_rerank" {
        ("search_in", "SemanticSearch", "检索候选")
    } else {
        ("embedding_in", "SemanticVectors", "文本向量")
    }
}
pub(crate) fn output_type(key: &str) -> &'static str {
    match key {
        "semantic_embedding" => "SemanticVectors",
        "semantic_search" => "SemanticSearch",
        _ => "SemanticTable",
    }
}
pub(crate) fn definitions() -> impl Iterator<Item = Value> {
    semantic::NODES.iter().enumerate().map(|(i,&(kind,title))|{
        let (description,params)=fields(kind);
        let (port,ty,label)=input(kind);
        let outputs=textflow_compute::analysis_outputs(kind).iter().map(|&key|{
            let ty=output_type(key);
            json!({"port_id":key,"port_type":ty,"label":semantic::title(key).unwrap(),"result_bundle_key":key,"artifact_kind":"table"})
        }).collect::<Vec<_>>();
        let layout=params.iter().map(|p|layout(kind,p)).collect::<Vec<_>>();
        json!({
            "type":kind,"title":title,"category":"analysis","description":description,
            "inputs":[{"port_id":port,"port_type":ty,"label":label}],"outputs":outputs,
            "params":params,"ui":{"schema_version":"1.0","layout":layout},
            "runtime":{"step_id":"analysis","executor":"rust.semantic","cacheable":true,"previewable":true},
            "graph":{"size":{"w":320,"h":184+outputs.len()*30},"toolbox_order":420+i}
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{CatalogEntry, Compatibility};
    #[test]
    fn semantic_ports_and_limits_are_part_of_the_editor_schema() {
        let compat = Compatibility::default();
        let entries: Vec<CatalogEntry> = definitions()
            .map(|v| serde_json::from_value(v).unwrap())
            .collect();
        assert_eq!(entries.len(), 14);
        assert_eq!(entries.iter().map(|d| d.outputs.len()).sum::<usize>(), 23);
        for spec in &entries {
            assert!(!spec.outputs.is_empty());
            for p in &spec.outputs {
                assert!(compat.accepts(&p.port_type, "AnyTable"));
                assert!(compat.accepts(&p.port_type, "AnyAnalysisResult"));
            }
        }
        let model = &entries[0];
        assert!(compat.accepts("TokenCorpus", &model.inputs[0].port_type));
        assert!(!compat.accepts("NormalizedCorpus", &model.inputs[0].port_type));
        assert!(model.value("window_chars", "0", &json!(320)).is_err());
        assert!(model.value("model", "untrusted", &json!("")).is_err());
    }
}
