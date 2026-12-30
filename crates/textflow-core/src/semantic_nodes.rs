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
    let search = semantic::semantic::Options::default();
    let confidence = |label: &str| {
        param(
            "min_confidence",
            label,
            0.0,
            "范围 0 至 1。低于阈值的文档标为「待确认」，保留模型分数。设为 0 时不筛选。",
        )
    };
    let neighbor_limit = |key: &str, label: &str| {
        param(
            key,
            label,
            0,
            "每个单元主动选出的候选数，双向合并后可能更多。0 跟随上游向量节点，正数不能超过上游实际候选数。",
        )
    };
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
                ],
            )
        }
        "semantic_neighbors" => (
            "按余弦相似度连接近邻，查看相关文本及关系强度。",
            vec![
                param("min_similarity", "最低相似度", 0.5, "取值为 −1 至 1。"),
                neighbor_limit("neighbor_limit", "每个单元的近邻上限"),
            ],
        ),
        "semantic_duplicates" => (
            "列出疑似重复的文本和相似度，保留原始语料供人工复核。",
            vec![
                param(
                    "duplicate_threshold",
                    "重复阈值",
                    0.94,
                    "建议从 0.94 起，按语料复核后调整。",
                ),
                neighbor_limit("duplicate_limit", "每个单元的查重候选上限"),
            ],
        ),
        "semantic_search" => (
            "用自然语言检索。可用 RRF 融合向量和 BM25 排名，词项无命中时回退到余弦相似度。",
            vec![
                param("query", "检索内容", "", "可输入一句话，最多 384 字。"),
                param(
                    "hybrid",
                    "融合 BM25 词项排序",
                    true,
                    "按两路倒数名次加权。没有词项命中时自动改用余弦相似度，两种分数不能直接比较。",
                ),
                param(
                    "search_min_similarity",
                    "检索最低余弦相似度",
                    -1.0,
                    "−1 至 1。即使融合 BM25，也按原始向量余弦过滤。−1 保留全部候选。",
                ),
                param(
                    "search_limit",
                    "检索结果上限",
                    0,
                    "0 跟随上游向量节点。正数取与上游上限较小者。若启用重排，这些结果将作为候选。",
                ),
                param(
                    "bm25_k1",
                    "BM25 词频系数 k1",
                    search.bm25_k1,
                    "0 至 100。越大越看重重复出现的词。设为 0 只看词是否出现。",
                ),
                param(
                    "bm25_b",
                    "BM25 长度系数 b",
                    search.bm25_b,
                    "0 至 1。值越大，长文本的词频优势削弱得越多。设为 0 不按长度调整。",
                ),
                param(
                    "rrf_constant",
                    "排名融合常数 RRF",
                    search.rrf_constant,
                    "0 至 1000 的整数。每路贡献为权重 ÷（常数 + 名次）。越小越重视最前面的几名。",
                ),
                param(
                    "semantic_weight",
                    "语义排名权重",
                    search.semantic_weight,
                    "0 至 100。重视近义表达时调高。余弦筛选仍然生效。",
                ),
                param(
                    "lexical_weight",
                    "BM25 排名权重",
                    search.lexical_weight,
                    "0 至 100。重视专有词命中时调高。两项权重不能同时为 0。",
                ),
            ],
        ),
        "semantic_rerank" => (
            "用跨编码器对检索候选逐一打分，重新排列相关性。",
            vec![param(
                "rerank_limit",
                "重排后保留数量",
                0,
                "启用重排时，先对全部检索候选评分，再保留前几项。0 保留全部。",
            )],
        ),
        "semantic_clusters" => (
            "将相近的文本分组，列出各组代表文档。",
            vec![
                param("cluster_k", "聚类数量", 5, "1 至 128 组。"),
                param(
                    "cluster_iterations",
                    "聚类最大迭代次数",
                    semantic::semantic::Options::default().cluster_iterations,
                    "1 至 512 次。分组不再变化时提前结束。",
                ),
            ],
        ),
        "semantic_projection" => (
            "将高维向量投影到二维，按语义主题或聚类结果着色。",
            vec![
                select(
                    "projection",
                    "降维方法",
                    "umap",
                    &[("umap", "UMAP · 局部邻域"), ("pca", "PCA · 主成分")],
                ),
                param(
                    "projection_iterations",
                    "降维迭代次数",
                    0,
                    "0 按算法和数据规模自动选择，最多 1000。UMAP 设置训练轮数，PCA 设置每个主成分的迭代次数。",
                ),
            ],
        ),
        "semantic_topics" => (
            "从相邻文本中识别密度主题，输出文档归属和主题代表词。",
            vec![
                param("min_topic_size", "最小主题规模", 3, "至少 2 个文本单元。"),
                param(
                    "topic_terms",
                    "每个主题的代表词数",
                    0,
                    "1 至 64。0 使用同组语义关键词的数量设置，未添加关键词节点时默认 5。",
                ),
            ],
        ),
        "semantic_keywords" => (
            "按向量相似度选取短语。KeyBERT 使用原文本单元，EmbedRank 单独编码筛出的内容词。可用 MMR 减少近义项。",
            vec![
                select(
                    "keyword_method",
                    "关键词算法",
                    "keybert",
                    &[
                        ("keybert", "KeyBERT · 文本与短语"),
                        ("embedrank", "EmbedRank · 内容词与名词短语"),
                    ],
                ),
                param(
                    "keyword_k",
                    "每个单元的关键词数",
                    5,
                    "按上游文档、段落或句子分别提取。",
                ),
                param(
                    "candidate_limit",
                    "每个单元的候选上限",
                    16,
                    "提高上限可以扩大候选范围，也会增加推理耗时。",
                ),
                param(
                    "mmr",
                    "MMR 去冗余",
                    false,
                    "保留最相关的第一项。后续优先选取与已选短语语义不同的内容。",
                ),
                param(
                    "mmr_lambda",
                    "MMR 相关性权重",
                    semantic::semantic::Options::default().mmr_lambda,
                    "仅启用 MMR 时生效。0 偏好多样性，1 只看相关性。可从 0.7 开始，怕漏掉相关词可试 0.85。",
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
                    "逐项精确匹配论文或专利，来源库名不代表文献类型。",
                ),
                param(
                    "kind_aliases",
                    "文献类型映射",
                    "",
                    "每行写 原值=论文、原值=专利 或 原值=其他。忽略首尾空格和英文大小写，自定义映射优先，其余沿用内置名称。",
                ),
                param(
                    "research_group_field",
                    "沿用的分组字段",
                    "",
                    "留空时独立拟合研究方向。填入字段时仅沿用正整数，缺失或无效的记录不分组。",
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
        "semantic_sentiment" => (
            "用中文情感模型估计原文的正负向倾向与分数。",
            vec![confidence("情感最低置信度")],
        ),
        "semantic_ner" => (
            "标记中文原文中的人名、地名、机构等实体及其位置。",
            vec![
                param(
                    "entity_types",
                    "保留的实体类型",
                    json!([]),
                    "留空保留全部类型，可多选人名、地名、机构或其他实体。",
                ),
                param(
                    "min_confidence",
                    "实体最低置信度",
                    0.0,
                    "范围 0 至 1。低于阈值的实体不输出，0 保留全部置信度。",
                ),
            ],
        ),
        "semantic_zero_shot" => (
            "输入候选类别，用多语种自然语言推理模型为原文分类。",
            vec![
                param(
                    "labels",
                    "候选类别",
                    "科技，教育，经济，环境",
                    "用逗号分隔 2 至 32 个类别，每项最多 60 字。",
                ),
                confidence("分类最低置信度"),
            ],
        ),
        "semantic_stance" => (
            "估计原文对指定观点的支持、反对或中立倾向，供人工核对。",
            vec![
                param(
                    "claim",
                    "目标观点",
                    "",
                    "用一句陈述句表达观点，最多 160 字。",
                ),
                confidence("立场最低置信度"),
            ],
        ),
        _ => unreachable!("unregistered native language node"),
    }
}

fn classifier_fields() -> [Value; 3] {
    let mut source = select(
        "input_source",
        "模型输入",
        "original",
        &[
            ("original", "导入正文（可能包含标题）"),
            ("body", "正文去掉同名标题行"),
            ("title", "仅标题"),
        ],
    );
    source["description"] =
        json!("去标题仅移除开头与标题完全一致的独立行。分词、停用词和向量设置不改变分类输入。");
    let mut unit = select(
        "classification_unit",
        "分窗方式",
        "document",
        &[
            ("document", "全文倾向"),
            ("paragraph", "按段落找证据"),
            ("sentence", "逐句找表态"),
        ],
    );
    unit["description"] =
        json!("每篇保留一个加权结论。可在结果中查看每窗文本和分数，超长句会继续拆分。");
    let margin = param(
        "min_margin",
        "前两名最低分差",
        0.0,
        "最高分减次高分低于此值也标为「待确认」。0 至 1，0 不筛选。高分仍可能误判，请抽查原文。",
    );
    [source, unit, margin]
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
        "mmr_lambda" | "min_confidence" | "min_margin" | "bm25_b" => (0, 1),
        "bm25_k1" | "semantic_weight" | "lexical_weight" => (0, 100),
        "rrf_constant" => (0, 1000),
        "neighbor_limit" | "duplicate_limit" | "search_limit" | "rerank_limit" => (0, 256),
        "cluster_iterations" => (1, 512),
        "projection_iterations" => (0, 1000),
        "topic_terms" => (0, 64),
        "min_topic_size" => (2, 4096),
        "prior_limit" => (1, 100000),
        "min_similarity" | "duplicate_threshold" | "search_min_similarity" => (-1, 1),
        _ => return v,
    };
    v["min"] = json!(min);
    v["max"] = json!(max);
    v["step"] = if min < 0
        || matches!(
            key,
            "mmr_lambda"
                | "min_confidence"
                | "min_margin"
                | "bm25_k1"
                | "bm25_b"
                | "semantic_weight"
                | "lexical_weight"
        ) {
        json!(0.01)
    } else {
        json!(1)
    };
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
        let (description,mut params)=fields(kind);
        if semantic::classification_column(kind).is_some() {
            params.extend(classifier_fields());
        }
        if INPUTS.contains(&kind) {
            let vectors = kind == "semantic_embedding";
            // Every value accepted by a saved plan must remain editable.
            // Q8 uses the ordinary specialized path for existing INT8 weights.
            let mut choices = semantic::backend_choices(true);
            // Old standalone nodes used the embedding engine of their pass.
            // Preserve this behaviour for graphs saved without a backend.
            let default = if vectors {
                "rten"
            } else {
                choices.insert(0, ("inherit", "跟随本组 · 默认 RTen"));
                "inherit"
            };
            let mut field = select("backend", "推理引擎", default, &choices);
            field["description"] = json!(semantic::BACKEND_HELP);
            params.push(field);
        }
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
            assert!(!spec.params.is_empty());
            if let Some(p) = spec.parameter("min_confidence") {
                assert_eq!(
                    spec.value("min_confidence", "0.87", &p.default_value)
                        .unwrap(),
                    0.87
                );
                assert!(
                    spec.value("min_confidence", "1.01", &p.default_value)
                        .is_err()
                );
            }
            if INPUTS.contains(&spec.kind.as_str()) {
                for backend in semantic::Backend::ALL {
                    let name = backend.name();
                    assert_eq!(spec.value("backend", name, &json!("rten")).unwrap(), name);
                }
            }
            for p in &spec.outputs {
                assert!(compat.accepts(&p.port_type, "AnyTable"));
                assert!(compat.accepts(&p.port_type, "AnyAnalysisResult"));
            }
        }
        for (kind, key, first, last) in [
            ("semantic_neighbors", "neighbor_limit", 0, 256),
            ("semantic_duplicates", "duplicate_limit", 0, 256),
            ("semantic_search", "search_limit", 0, 256),
            ("semantic_search", "rrf_constant", 0, 1000),
            ("semantic_rerank", "rerank_limit", 0, 256),
            ("semantic_clusters", "cluster_iterations", 1, 512),
            ("semantic_projection", "projection_iterations", 0, 1000),
            ("semantic_topics", "topic_terms", 0, 64),
        ] {
            let d = entries.iter().find(|e| e.kind == kind).unwrap();
            let check = |value: &str| d.value(key, value, &d.parameter(key).unwrap().default_value);
            assert!(check(&first.to_string()).is_ok() && check(&last.to_string()).is_ok());
            assert!(check("1.25").is_err());
            assert!(check(&(first - 1).to_string()).is_err());
            assert!(check(&(last + 1).to_string()).is_err());
        }
        let model = &entries[0];
        assert!(compat.accepts("TokenCorpus", &model.inputs[0].port_type));
        assert!(!compat.accepts("NormalizedCorpus", &model.inputs[0].port_type));
        assert!(model.value("window_chars", "0", &json!(320)).is_err());
        assert!(model.value("model", "untrusted", &json!("")).is_err());
        let keywords = entries
            .iter()
            .find(|d| d.kind == "semantic_keywords")
            .unwrap();
        let defaults = semantic::semantic::Options::default();
        let search = entries
            .iter()
            .find(|d| d.kind == "semantic_search")
            .unwrap();
        for (key, expected) in [
            ("bm25_b", json!(defaults.bm25_b)),
            ("bm25_k1", json!(defaults.bm25_k1)),
            ("semantic_weight", json!(defaults.semantic_weight)),
            ("lexical_weight", json!(defaults.lexical_weight)),
        ] {
            assert_eq!(
                search.parameter(key).unwrap().default_value,
                expected,
                "{key}"
            );
            assert_eq!(search.value(key, "0.25", &expected).unwrap(), 0.25);
            assert!(search.value(key, "-0.5", &expected).is_err());
            assert!(search.value(key, "101", &expected).is_err());
        }
        for (key, expected) in [
            ("keyword_method", json!(defaults.keyword_method)),
            ("keyword_k", json!(defaults.keyword_k)),
            ("candidate_limit", json!(defaults.candidate_limit)),
            ("mmr", json!(defaults.mmr)),
            ("mmr_lambda", json!(defaults.mmr_lambda)),
        ] {
            assert_eq!(
                keywords.parameter(key).unwrap().default_value,
                expected,
                "{key}"
            );
        }
        assert_eq!(
            keywords
                .value("keyword_method", "embedrank", &json!("keybert"))
                .unwrap(),
            "embedrank"
        );
        assert!(
            keywords
                .value("keyword_method", "auto", &json!("keybert"))
                .is_err()
        );
        assert_eq!(keywords.value("mmr", "true", &json!(false)).unwrap(), true);
        assert_eq!(
            keywords.value("mmr_lambda", "0.43", &json!(0.7)).unwrap(),
            0.43
        );
        for invalid in ["-0.01", "1.01", "NaN"] {
            assert!(keywords.value("mmr_lambda", invalid, &json!(0.7)).is_err());
        }
    }
}
