use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use textflow_models::{Task, model};
use textflow_semantic::{Options, Projection, research};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    #[default]
    Rten,
    Ort,
    Directml,
}
impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rten => "rten",
            Self::Ort => "ort",
            Self::Directml => "directml",
        }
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Research {
    pub kind_field: String,
    pub discipline_field: String,
    pub options: research::Options,
}
impl Default for Research {
    fn default() -> Self {
        Self {
            kind_field: "source".into(),
            discipline_field: "discipline".into(),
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
    pub fn required(&self) -> Vec<&str> {
        let mut models = Vec::new();
        if let Some(embedding) = &self.embedding {
            models.push(embedding.model.as_str());
        }
        if self.rerank {
            models.push("mmarco-reranker");
        }
        if self.sentiment {
            models.push("chinese-sentiment-bert");
        }
        if self.ner {
            models.push("chinese-ner");
        }
        if !self.labels.is_empty() || !self.stance.is_empty() {
            models.push("minilm-xnli");
        }
        if self.backend != Backend::Rten {
            models.push("ort-directml-x64");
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
    pub fn validate(&self) -> Result<()> {
        self.analysis.validate()?;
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
