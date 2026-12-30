//! Atomic semantic workflow edits. A template is saved as normal, editable
//! nodes and edges. Executing a saved project never depends on template data.
use super::{Node, Position, Workflow};
use crate::model::Workspace;
use crate::semantic::semantic::{KeywordMethod, Options, Projection};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Map,
    Search,
    Compare,
    Phrases,
    Research,
    Read,
    Classify,
    Stance,
    Vectors,
}
impl Preset {
    pub fn vectors(self) -> bool {
        !matches!(self, Self::Read | Self::Classify | Self::Stance)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct SemanticTemplate {
    pub source: String,
    pub model: String,
    pub backend: String,
    pub unit: String,
    pub preset: Preset,
    pub query: String,
    /// Each extra question becomes an ordinary search (and optional rerank)
    /// node. Existing single-query templates keep their literal query text.
    pub additional_queries: Vec<String>,
    pub labels: String,
    pub claim: String,
    pub kind_field: String,
    pub discipline_field: String,
    pub kind_aliases: String,
    pub research_group_field: String,
    pub rerank: bool,
    pub hybrid: bool,
    pub top_k: usize,
    pub search_min_similarity: f64,
    pub search_limit: usize,
    pub bm25_k1: f64,
    pub bm25_b: f64,
    pub rrf_constant: usize,
    pub semantic_weight: f64,
    pub lexical_weight: f64,
    pub rerank_limit: usize,
    pub min_similarity: f64,
    pub neighbor_limit: usize,
    pub duplicate_threshold: f64,
    pub duplicate_limit: usize,
    pub cluster_k: usize,
    pub cluster_iterations: usize,
    pub min_topic_size: usize,
    pub topic_terms: usize,
    pub projection: Projection,
    pub projection_iterations: usize,
    pub sentiment_min_confidence: f64,
    pub ner_min_confidence: f64,
    pub entity_types: Vec<String>,
    pub zero_shot_min_confidence: f64,
    pub stance_min_confidence: f64,
    pub input_source: crate::semantic::ClassificationSource,
    pub classification_unit: crate::semantic::Unit,
    pub min_margin: f64,
    pub keyword_method: KeywordMethod,
    pub keyword_k: usize,
    pub candidate_limit: usize,
    pub mmr: bool,
    pub mmr_lambda: f64,
    pub export_vectors: bool,
    pub csv: bool,
}
impl Default for SemanticTemplate {
    fn default() -> Self {
        let defaults = Options::default();
        Self {
            source: String::new(),
            model: crate::semantic::Embedding::default().model,
            backend: "rten".into(),
            unit: "document".into(),
            preset: Preset::Map,
            query: String::new(),
            additional_queries: vec![],
            labels: String::new(),
            claim: String::new(),
            kind_field: "source".into(),
            discipline_field: "discipline".into(),
            kind_aliases: String::new(),
            research_group_field: String::new(),
            rerank: false,
            hybrid: true,
            top_k: defaults.top_k,
            search_min_similarity: defaults.search_min_similarity.into(),
            search_limit: defaults.search_limit,
            bm25_k1: defaults.bm25_k1,
            bm25_b: defaults.bm25_b,
            rrf_constant: defaults.rrf_constant,
            semantic_weight: defaults.semantic_weight,
            lexical_weight: defaults.lexical_weight,
            rerank_limit: 0,
            min_similarity: defaults.min_similarity.into(),
            neighbor_limit: defaults.neighbor_limit,
            duplicate_threshold: 0.94,
            duplicate_limit: defaults.duplicate_limit,
            cluster_k: defaults.cluster_k,
            cluster_iterations: defaults.cluster_iterations,
            min_topic_size: defaults.min_topic_size,
            topic_terms: defaults.topic_terms,
            projection: Projection::Umap,
            projection_iterations: defaults.projection_iterations,
            sentiment_min_confidence: 0.,
            ner_min_confidence: 0.,
            entity_types: vec![],
            zero_shot_min_confidence: 0.,
            stance_min_confidence: 0.,
            input_source: Default::default(),
            classification_unit: Default::default(),
            min_margin: 0.,
            keyword_method: defaults.keyword_method,
            keyword_k: defaults.keyword_k,
            candidate_limit: defaults.candidate_limit,
            mmr: defaults.mmr,
            mmr_lambda: defaults.mmr_lambda,
            export_vectors: false,
            csv: false,
        }
    }
}

pub struct SemanticEdit {
    pub graph: Workflow,
    pub focus: String,
    pub models: Vec<String>,
}

impl Workflow {
    /// Offer only live paths that the native compiler can lower. For a corpus
    /// with no token processing yet the template can add the missing tokenizer.
    pub fn semantic_inputs(&self, preset: Preset) -> Vec<&Node> {
        let mut sources = Vec::new();
        for kind in [
            "semantic_embedding",
            "filter_terms",
            "apply_dictionary_rules",
            "tokenize",
            "normalize_text",
            "clean_text",
            "filter_by_metadata",
            "sample_corpus",
            "deduplicate_documents",
            "normalize_metadata",
            "corpus_input",
        ] {
            if kind == "semantic_embedding" && (!preset.vectors() || preset == Preset::Vectors) {
                continue;
            }
            if kind == "normalize_text" && !sources.is_empty() {
                break;
            }
            let before = sources.len();
            sources.extend(self.nodes.iter().filter(|n| {
                n.node_type == kind
                    && !n.bypassed()
                    && !(kind == "semantic_embedding"
                        && preset == Preset::Research
                        && n.config.get("unit").is_some_and(|v| v != "document"))
            }));
            if !matches!(
                kind,
                "semantic_embedding" | "filter_terms" | "apply_dictionary_rules" | "tokenize"
            ) && sources.len() > before
            {
                break;
            }
        }
        sources
    }
}

fn append(
    g: &mut Workflow,
    ws: &Workspace,
    kind: &str,
    source: &str,
    config: Value,
) -> Result<String> {
    let def = ws
        .definition(kind)
        .with_context(|| format!("缺少 {kind} 节点定义"))?;
    let input = def.inputs.first().context("此节点需要一个输入")?;
    let src = g.node(source).context("找不到上游节点")?;
    let out = src
        .outputs
        .iter()
        .find(|p| ws.port_compatibility.can_link(p, input))
        .context("此来源没有可用的输出端口")?
        .port_id
        .clone();
    let mut pos = Position {
        x: src.position.x + 450.,
        y: src.position.y,
    };
    // Do not rearrange existing manually placed nodes.
    let mut occupied = g
        .nodes
        .iter()
        .filter(|n| (n.position.x - pos.x).abs() < 355.)
        .map(|n| n.position.y)
        .collect::<Vec<_>>();
    occupied.sort_by(f32::total_cmp);
    for y in occupied {
        if (y - pos.y).abs() < 250. {
            pos.y = y + 295.;
        }
    }
    let label = (1..)
        .map(|i| {
            if i == 1 {
                def.title.clone()
            } else {
                format!("{} · {i}", def.title)
            }
        })
        .find(|s| g.nodes.iter().all(|n| &n.label != s))
        .unwrap();
    let id = g.add(def, pos);
    let node = g.node_mut(&id).unwrap();
    node.label = label;
    for (key, value) in config.as_object().context("节点参数格式有误")? {
        ensure!(def.parameter(key).is_some(), "无法设置 {key}");
        node.config[key] = value.clone();
    }
    g.connect(source, &out, &id, &input.port_id, &ws.port_compatibility)?;
    Ok(id)
}

impl SemanticTemplate {
    pub fn apply(&self, original: &Workflow, ws: &Workspace) -> Result<SemanticEdit> {
        let mut graph = original.clone();
        graph.mark_native()?;
        let source = graph
            .semantic_inputs(self.preset)
            .into_iter()
            .find(|n| n.node_id == self.source)
            .context("请指定可用的语料或文本向量节点")?;
        let mut parent = source.node_id.clone();
        let is_embedding = source.node_type == "semantic_embedding";
        if !is_embedding
            && !matches!(
                source.node_type.as_str(),
                "filter_terms" | "apply_dictionary_rules" | "tokenize"
            )
        {
            parent = append(&mut graph, ws, "tokenize", &parent, json!({}))?;
        }
        let mut added = Vec::new();
        if self.preset.vectors() && !is_embedding {
            let params = json!({"model":self.model,"unit":self.unit,"backend":self.backend,"top_k":self.top_k,
                "export_vectors":self.export_vectors||self.preset==Preset::Vectors});
            parent = append(&mut graph, ws, "semantic_embedding", &parent, params)?;
            added.push(parent.clone());
        }
        use Preset::*;
        let steps = match self.preset {
            Map => vec![
                (
                    "semantic_clusters",
                    json!({"cluster_k":self.cluster_k,"cluster_iterations":self.cluster_iterations}),
                ),
                (
                    "semantic_topics",
                    json!({"min_topic_size":self.min_topic_size,"topic_terms":self.topic_terms}),
                ),
                (
                    "semantic_projection",
                    json!({"projection":self.projection,"projection_iterations":self.projection_iterations}),
                ),
            ],
            Search => {
                ensure!(
                    !self.hybrid || self.semantic_weight + self.lexical_weight > 0.,
                    "开启融合时，语义和 BM25 排名权重至少有一个须大于 0。"
                );
                let mut searches = Vec::new();
                for (index, query) in std::iter::once(&self.query)
                    .chain(&self.additional_queries)
                    .enumerate()
                {
                    let query = query.trim();
                    ensure!(
                        (1..=384).contains(&query.chars().count()),
                        "第 {} 个检索问题需填写 1 至 384 字",
                        index + 1
                    );
                    searches.push((
                        "semantic_search",
                        json!({
                            "query":query,"hybrid":self.hybrid,
                            "search_min_similarity":self.search_min_similarity,"search_limit":self.search_limit,
                            "bm25_k1":self.bm25_k1,"bm25_b":self.bm25_b,"rrf_constant":self.rrf_constant,
                            "semantic_weight":self.semantic_weight,"lexical_weight":self.lexical_weight
                        }),
                    ));
                }
                searches
            }
            Compare => vec![
                (
                    "semantic_neighbors",
                    json!({"min_similarity":self.min_similarity,"neighbor_limit":self.neighbor_limit}),
                ),
                (
                    "semantic_duplicates",
                    json!({"duplicate_threshold":self.duplicate_threshold,"duplicate_limit":self.duplicate_limit}),
                ),
            ],
            Phrases => vec![(
                "semantic_keywords",
                json!({
                    "keyword_method":self.keyword_method, "keyword_k":self.keyword_k,
                    "candidate_limit":self.candidate_limit, "mmr":self.mmr, "mmr_lambda":self.mmr_lambda
                }),
            )],
            Research => vec![(
                "semantic_research",
                json!({"kind_field":self.kind_field.trim(),"discipline_field":self.discipline_field.trim(),"kind_aliases":self.kind_aliases.trim(),"research_group_field":self.research_group_field.trim()}),
            )],
            Read => vec![
                (
                    "semantic_sentiment",
                    json!({"min_confidence":self.sentiment_min_confidence}),
                ),
                (
                    "semantic_ner",
                    json!({"min_confidence":self.ner_min_confidence,"entity_types":self.entity_types}),
                ),
            ],
            Classify => vec![(
                "semantic_zero_shot",
                json!({"labels":self.labels.trim(),"min_confidence":self.zero_shot_min_confidence}),
            )],
            Stance => vec![(
                "semantic_stance",
                json!({"claim":self.claim.trim(),"min_confidence":self.stance_min_confidence}),
            )],
            Vectors => vec![],
        };
        for (kind, mut config) in steps {
            if !self.preset.vectors() {
                config["backend"] = json!(self.backend);
            }
            if crate::semantic::classification_column(kind).is_some() {
                config["input_source"] = json!(self.input_source);
                config["classification_unit"] = json!(self.classification_unit);
                config["min_margin"] = json!(self.min_margin);
            }
            added.push(append(&mut graph, ws, kind, &parent, config)?);
            if kind == "semantic_search" && self.rerank {
                added.push(append(
                    &mut graph,
                    ws,
                    "semantic_rerank",
                    added.last().unwrap(),
                    json!({"rerank_limit":self.rerank_limit}),
                )?);
            }
        }
        if self.csv {
            // Place the output beyond the deepest analysis in this branch,
            // so edges never loop backwards through another card.
            let anchor = added.last().unwrap();
            let sink = append(&mut graph, ws, "save_csv", anchor, json!({}))?;
            for id in &added {
                let outputs = graph.node(id).unwrap().outputs.clone();
                for output in outputs.iter().skip(usize::from(id == anchor)) {
                    graph.connect(
                        id,
                        &output.port_id,
                        &sink,
                        "table_in",
                        &ws.port_compatibility,
                    )?;
                }
            }
        }
        if added.len() > 1 {
            let title = match self.preset {
                Map => "语义地图",
                Search => "语义检索",
                Compare => "文档比较",
                Phrases => "语义关键词",
                Research => "研究主题",
                Read => "阅读与标注",
                Classify => "分类",
                Stance => "立场判断",
                Vectors => "文档向量",
            };
            graph.group(title, &added)?;
        }
        let inspection = crate::inspect_workflow(&graph)
            .map_err(|issue| anyhow::anyhow!("{}", issue.message))?;
        Ok(SemanticEdit {
            graph,
            focus: added.pop().unwrap(),
            models: inspection.models,
        })
    }
}
