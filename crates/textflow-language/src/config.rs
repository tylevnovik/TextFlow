use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use textflow_models::{Task, model};
use textflow_semantic::{Options, Projection, research};

pub use textflow_neural::Backend;

pub const ENTITY_TYPES: &[(&str, &str)] = &[
    ("PER", "人名"),
    ("ORG", "机构"),
    ("LOC", "地名"),
    ("MISC", "其他实体"),
];

pub fn validate_entity_types(types: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    ensure!(
        types
            .iter()
            .all(|v| ENTITY_TYPES.iter().any(|(id, _)| *id == v.as_str()) && seen.insert(v)),
        "请选择不重复的实体类型 PER、ORG、LOC 或 MISC，留空保留全部类型"
    );
    Ok(())
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Use the same names in the Studio wizard, node inspector and exported runs.
/// An older or unknown engine stays identifiable when reading saved history.
pub fn backend_label(name: &str) -> &str {
    match Backend::parse(name) {
        Some(Backend::Rten) => "RTen CPU",
        Some(Backend::RtenParallel) => "RTen CPU · 并行批次",
        Some(Backend::Specialized) => "专用 CPU · 实验",
        Some(Backend::SpecializedQ8) => "专用 CPU · Q8（实验）",
        Some(Backend::SpecializedGpu) => "Vulkan GPU · 实验",
        Some(Backend::Ort) => "ONNX Runtime CPU",
        None if name == "directml" => "DirectML GPU（已退役）",
        None => name,
    }
}

pub fn backend_choices(allow_q8: bool) -> Vec<(&'static str, &'static str)> {
    Backend::ALL
        .into_iter()
        .filter(|b| allow_q8 || *b != Backend::SpecializedQ8)
        .map(|b| (b.name(), backend_label(b.name())))
        .collect()
}

pub const BACKEND_HELP: &str = "默认 RTen CPU。Vulkan GPU 需 Windows x64 和兼容驱动。仅 ONNX Runtime CPU 需单独安装 ort-cpu-x64。切换引擎可能改变结果。";

/// Interpret only the metadata recorded with the result. Older runs do not
/// have enough information to infer the activation scaling policy.
pub fn precision_label(batch: &serde_json::Value) -> &str {
    let precision = batch["precision"].as_str().unwrap_or_default();
    if batch["gpu_profile"].is_string() {
        return match precision {
            "fp16" => "FP16 · Vulkan 协作矩阵",
            "fp32" => "FP32 · Vulkan 分块",
            _ => precision,
        };
    }
    if precision == "int8" && batch["activation_quantization"] == "per_token" {
        if batch["weight_precision"] == "fp32" {
            "FP32 转 INT8 · 逐词元量化"
        } else {
            "INT8 · 逐词元量化"
        }
    } else {
        precision
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    #[default]
    Document,
    Paragraph,
    Sentence,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSource {
    #[default]
    Original,
    TitleBody,
    Terms,
}

/// A classifier sees the imported document, independently of the token
/// stream or embedding source. Body only removes an exact opening title line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationSource {
    #[default]
    Original,
    Body,
    Title,
}

impl ClassificationSource {
    pub fn input<'a>(self, title: &'a str, raw: &'a str) -> &'a str {
        match self {
            Self::Original => raw,
            Self::Title => title,
            Self::Body => raw
                .strip_prefix(title.trim())
                .filter(|_| !title.trim().is_empty())
                .and_then(|rest| {
                    rest.strip_prefix("\r\n")
                        .or_else(|| rest.strip_prefix('\n'))
                })
                .map(str::trim_start)
                .unwrap_or(raw),
        }
    }

    pub fn description(self, title: &str, raw: &str) -> &'static str {
        let has_title = Self::Body.input(title, raw) != raw;
        match self {
            Self::Original if has_title => "导入正文 · 首行包含标题",
            Self::Original => "导入正文",
            Self::Body if has_title => "正文 · 已移除同名标题行",
            Self::Body => "正文 · 未匹配同名标题行，保留全文",
            Self::Title => "仅标题",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Classification {
    pub source: ClassificationSource,
    pub unit: Unit,
    pub min_margin: f32,
}

pub fn classification_column(key: &str) -> Option<&'static str> {
    match key {
        "semantic_sentiment" => Some("sentiment"),
        "semantic_stance" => Some("stance"),
        "semantic_zero_shot" => Some("label"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Embedding {
    pub model: String,
    pub unit: Unit,
    pub source: TextSource,
    pub window_chars: usize,
    pub export_vectors: bool,
}
impl Default for Embedding {
    fn default() -> Self {
        Self {
            model: "bge-small-zh-v1.5".into(),
            unit: Unit::Document,
            source: TextSource::Original,
            window_chars: 320,
            export_vectors: true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Research {
    pub kind_field: String,
    pub discipline_field: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group_field: String,
    pub options: research::Options,
}
impl Research {
    /// Explicitly selected but invalid/missing ids are unassigned, even if
    /// none of the records have a usable id. Only an absent field allows fit.
    pub fn group_id(&self, value: &str) -> Option<i64> {
        (!self.group_field.is_empty()).then(|| {
            value
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|&g| g > 0)
                .unwrap_or(0)
        })
    }
}
impl Default for Research {
    fn default() -> Self {
        Self {
            kind_field: "source".into(),
            discipline_field: "discipline".into(),
            group_field: String::new(),
            options: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plan {
    pub embedding: Option<Embedding>,
    pub analysis: Options,
    pub query: String,
    pub rerank: bool,
    pub research: Option<Research>,
    pub sentiment: bool,
    pub ner: bool,
    pub labels: Vec<String>,
    pub stance: String,
    pub batch_size: usize,
    pub backend: Backend,
    /// Filled at compilation time or on first CLI use; prevents an old request
    /// from silently switching tokenizer, weights or pooling conventions.
    pub model_versions: BTreeMap<String, String>,
    /// These are post-inference policies. Their defaults are omitted so an
    /// older query and vector cache namespace stay byte-for-byte compatible.
    #[serde(skip_serializing_if = "is_default")]
    pub rerank_limit: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub sentiment_min_confidence: f32,
    #[serde(skip_serializing_if = "is_default")]
    pub ner_min_confidence: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entity_types: Vec<String>,
    #[serde(skip_serializing_if = "is_default")]
    pub zero_shot_min_confidence: f32,
    #[serde(skip_serializing_if = "is_default")]
    pub stance_min_confidence: f32,
    #[serde(skip_serializing_if = "is_default")]
    pub stance_options: Classification,
    #[serde(skip_serializing_if = "is_default")]
    pub sentiment_options: Classification,
    #[serde(skip_serializing_if = "is_default")]
    pub zero_shot_options: Classification,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            embedding: None,
            analysis: Default::default(),
            query: String::new(),
            rerank: false,
            research: None,
            sentiment: false,
            ner: false,
            labels: vec![],
            stance: String::new(),
            batch_size: 16,
            backend: Backend::default(),
            model_versions: Default::default(),
            rerank_limit: 0,
            sentiment_min_confidence: 0.,
            ner_min_confidence: 0.,
            entity_types: Vec::new(),
            zero_shot_min_confidence: 0.,
            stance_min_confidence: 0.,
            stance_options: Default::default(),
            sentiment_options: Default::default(),
            zero_shot_options: Default::default(),
        }
    }
}

pub const NODES: &[(&str, &str)] = &[
    ("semantic_embedding", "文本向量"),
    ("semantic_neighbors", "语义近邻网络"),
    ("semantic_duplicates", "语义去重"),
    ("semantic_search", "语义检索"),
    ("semantic_rerank", "相关性重排"),
    ("semantic_clusters", "语义聚类"),
    ("semantic_projection", "语义地图"),
    ("semantic_topics", "语义主题"),
    ("semantic_keywords", "语义关键词"),
    ("semantic_research", "研究趋势与关联"),
    ("semantic_sentiment", "情感分析"),
    ("semantic_ner", "命名实体识别"),
    ("semantic_zero_shot", "零样本分类"),
    ("semantic_stance", "立场识别"),
];
pub fn title(name: &str) -> Option<&'static str> {
    NODES
        .iter()
        .find_map(|&(id, title)| (id == name).then_some(title))
        .or(match name {
            "semantic_topic_terms" => Some("主题代表词"),
            "research_novelty" => Some("历年新颖度"),
            "research_transfer" => Some("论文与专利关联"),
            "research_convergence" => Some("技术融合线索"),
            "research_disciplines" => Some("学科语义距离"),
            "research_institutions" => Some("机构方向相似度"),
            "research_routes" => Some("技术演化路径"),
            "research_emerging" => Some("新兴主题"),
            "research_gaps" => Some("覆盖缺口线索"),
            "research_drift" => Some("年度语义漂移"),
            _ => None,
        })
}

impl Plan {
    pub fn enabled(&self, key: &str) -> bool {
        match key {
            "semantic_embedding" => self.embedding.is_some(),
            "semantic_neighbors" => self.analysis.neighbors,
            "semantic_duplicates" => self.analysis.duplicates,
            "semantic_search" => self.analysis.search,
            "semantic_rerank" => self.rerank,
            "semantic_clusters" => self.analysis.clusters,
            "semantic_projection" => self.analysis.projection != Projection::None,
            "semantic_topics" => self.analysis.topics,
            "semantic_keywords" => self.analysis.keywords,
            "semantic_research" => self.research.is_some(),
            "semantic_sentiment" => self.sentiment,
            "semantic_ner" => self.ner,
            "semantic_zero_shot" => !self.labels.is_empty(),
            "semantic_stance" => !self.stance.is_empty(),
            _ => false,
        }
    }
    /// The model executed by this node. Consumers of an embedding do not
    /// own another encoder and must not be marked as failed encoders.
    pub fn model_for_operator(&self, kind: &str) -> Option<&str> {
        match kind {
            "semantic_embedding" => self.embedding.as_ref().map(|m| m.model.as_str()),
            "semantic_rerank" if self.rerank => Some("mmarco-reranker"),
            "semantic_sentiment" if self.sentiment => Some("chinese-sentiment-bert"),
            "semantic_ner" if self.ner => Some("chinese-ner"),
            "semantic_zero_shot" if !self.labels.is_empty() => Some("minilm-xnli"),
            "semantic_stance" if !self.stance.is_empty() => Some("minilm-xnli"),
            _ => None,
        }
    }
    pub fn required(&self) -> Vec<&str> {
        let mut models = Vec::new();
        for &(kind, _) in NODES {
            if let Some(id) = self.model_for_operator(kind)
                && !models.contains(&id)
            {
                models.push(id);
            }
        }
        if self.backend.needs_acceleration() {
            models.push(textflow_models::acceleration::ID);
        }
        models
    }
    fn versions(&self) -> Result<BTreeMap<String, String>> {
        self.required()
            .into_iter()
            .map(|id| Ok((id.to_owned(), model(id)?.fingerprint())))
            .collect()
    }
    pub fn bind(&mut self) -> Result<()> {
        self.validate()?;
        if self.model_versions.is_empty() {
            self.model_versions = self.versions()?;
        }
        Ok(())
    }
    pub fn validate_output_filters(&self) -> Result<()> {
        self.analysis.validate()?;
        ensure!(
            self.rerank_limit <= 256 && (self.rerank || self.rerank_limit == 0),
            "重排保留数量须在 0 至 256 之间，并需要启用重排"
        );
        for (name, active, min) in [
            ("情感分析", self.sentiment, self.sentiment_min_confidence),
            ("实体识别", self.ner, self.ner_min_confidence),
            (
                "零样本分类",
                !self.labels.is_empty(),
                self.zero_shot_min_confidence,
            ),
            (
                "立场识别",
                !self.stance.is_empty(),
                self.stance_min_confidence,
            ),
        ] {
            ensure!(
                (0.0..=1.0).contains(&min),
                "{name}的置信阈值须在 0 至 1 之间"
            );
            ensure!(active || min == 0., "设置置信阈值前请启用{name}");
        }
        ensure!(
            self.ner || self.entity_types.is_empty(),
            "设置实体类型前请启用实体识别"
        );
        for (name, active, settings) in [
            ("情感分析", self.sentiment, self.sentiment_options),
            (
                "零样本分类",
                !self.labels.is_empty(),
                self.zero_shot_options,
            ),
            ("立场识别", !self.stance.is_empty(), self.stance_options),
        ] {
            ensure!(
                (0.0..=1.0).contains(&settings.min_margin),
                "{name}的最低分差须在 0 至 1 之间"
            );
            ensure!(
                active || is_default(&settings),
                "设置分类输入或分差前请启用{name}"
            );
        }
        ensure!(
            (self.zero_shot_min_confidence == 0. && self.zero_shot_options.min_margin == 0.)
                || self.labels.iter().all(|s| s.trim() != "待确认"),
            "启用分类阈值时，「待确认」用于标记低置信度结果，请更换同名候选类别"
        );
        validate_entity_types(&self.entity_types)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self
                .model_versions
                .contains_key(textflow_models::acceleration::RETIRED_ID),
            "{} 请保留原快照，在新流程中重新选择引擎并保存。请在 JSON 副本的 model_versions 中移除旧包项，保留模型摘要。使用 ort 时，另填入 ort-cpu-x64 及其 --model-verify 返回的 model_sha256。",
            textflow_models::acceleration::MIGRATION
        );
        self.validate_output_filters()?;
        ensure!(
            NODES.iter().any(|(key, _)| self.enabled(key)),
            "请至少选择一项语义分析"
        );
        ensure!(
            (1..=textflow_neural::MAX_BATCH).contains(&self.batch_size),
            "批次大小应在 1 至 64 之间"
        );
        if let Some(e) = &self.embedding {
            let m = model(&e.model)?;
            ensure!(m.task == Task::Embedding, "请指定文本向量模型");
            ensure!(
                (32..=2048).contains(&e.window_chars),
                "分段长度应在 32 至 2048 字符之间"
            );
            ensure!(
                e.source != TextSource::Terms || e.unit == Unit::Document,
                "过滤词项缺少原文的断句与分段信息，请选择按文档计算"
            );
        } else {
            ensure!(
                !self.analysis.enabled() && self.research.is_none(),
                "请先接入文本向量节点"
            );
        }
        ensure!(
            !self.rerank || self.analysis.search,
            "相关性重排需要语义检索结果"
        );
        ensure!(
            !self.analysis.hybrid || self.analysis.search,
            "混合检索需要查询文本"
        );
        ensure!(
            !self.analysis.search
                || (!self.query.trim().is_empty() && self.query.chars().count() <= 384),
            "请输入 1 至 384 字的语义检索文本"
        );
        ensure!(
            self.stance.is_empty()
                || (!self.stance.trim().is_empty() && self.stance.chars().count() <= 160),
            "立场分析需要 1 至 160 字的目标观点"
        );
        if !self.labels.is_empty() {
            let mut seen = BTreeSet::new();
            ensure!(
                (2..=32).contains(&self.labels.len())
                    && self.labels.iter().all(|s| !s.trim().is_empty()
                        && s.chars().count() <= 60
                        && seen.insert(s.trim().to_lowercase())),
                "请指定 2 至 32 个不重复的分类标签，单项不超过 60 字"
            );
        }
        if let Some(r) = &self.research {
            r.options.validate()?;
            ensure!(
                !r.kind_field.trim().is_empty() && !r.discipline_field.trim().is_empty(),
                "研究指标需要指定文献类型和学科字段"
            );
            ensure!(
                r.group_field.trim() == r.group_field,
                "研究分组字段不能包含首尾空格"
            );
            ensure!(
                self.embedding
                    .as_ref()
                    .is_some_and(|e| e.unit == Unit::Document),
                "研究指标按文档计数，请将文本向量单位设为文档"
            );
        }
        let versions = self.versions()?;
        ensure!(
            self.model_versions.is_empty() || self.model_versions == versions,
            "模型版本或处理方式已变化，请保留对应版本或重新保存新流程"
        );
        Ok(())
    }
}
