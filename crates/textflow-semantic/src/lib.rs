//! Deterministic semantic analysis of already embedded documents.
//! No model, filesystem, network, desktop or inference runtime dependencies.
#![forbid(unsafe_code)]

mod budget;
pub use budget::{Budget, Reservation};
mod cluster;
mod index;
mod keywords;
mod matrix;
mod project;
mod rank;
pub mod research;
mod topics;

use anyhow::{Result, ensure};
use matrix::Unit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub use keywords::candidates;
pub use matrix::cosine;

/// The caller owns raw embeddings and the exact token stream used for lexical
/// scoring, topic labels and phrase extraction. Vectors need not be unit length.
#[derive(Clone, Copy, Debug)]
pub struct Document<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub vector: &'a [f32],
    pub tokens: &'a [String],
}

#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub text: &'a str,
    pub vector: &'a [f32],
    pub tokens: &'a [String],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexKind {
    #[default]
    Auto,
    Exact,
    Hnsw,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    #[default]
    None,
    Pca,
    Umap,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub neighbors: bool,
    pub duplicates: bool,
    pub search: bool,
    pub hybrid: bool,
    pub clusters: bool,
    pub projection: Projection,
    pub topics: bool,
    pub keywords: bool,
    pub top_k: usize,
    pub min_similarity: f32,
    pub duplicate_threshold: f32,
    pub cluster_k: usize,
    pub min_topic_size: usize,
    pub keyword_k: usize,
    pub candidate_limit: usize,
    pub index: IndexKind,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            neighbors: false,
            duplicates: false,
            search: false,
            hybrid: false,
            clusters: false,
            projection: Projection::None,
            topics: false,
            keywords: false,
            top_k: 10,
            min_similarity: 0.5,
            duplicate_threshold: 0.94,
            cluster_k: 5,
            min_topic_size: 3,
            keyword_k: 5,
            candidate_limit: 16,
            index: IndexKind::Auto,
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=256).contains(&self.top_k),
            "语义近邻和检索数量须在 1 至 256 之间"
        );
        ensure!(
            (-1.0..=1.0).contains(&self.min_similarity)
                && (-1.0..=1.0).contains(&self.duplicate_threshold),
            "语义相似度和重复阈值须在 -1 至 1 之间"
        );
        ensure!(
            (1..=128).contains(&self.cluster_k),
            "语义聚类数须在 1 至 128 之间"
        );
        ensure!(
            (2..=4096).contains(&self.min_topic_size),
            "最小主题规模须在 2 至 4096 之间"
        );
        ensure!(
            (1..=64).contains(&self.keyword_k) && (1..=256).contains(&self.candidate_limit),
            "语义关键词数量须在 1 至 64 之间，每篇候选上限为 1 至 256"
        );
        Ok(())
    }

    pub fn enabled(&self) -> bool {
        self.neighbors
            || self.duplicates
            || self.search
            || self.clusters
            || self.projection != Projection::None
            || self.topics
            || self.keywords
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub tables: BTreeMap<String, Vec<Value>>,
    pub details: Value,
}

pub type Check<'a> = dyn Fn() -> Result<()> + Sync + 'a;
pub type Progress<'a> = dyn FnMut(f32, &'static str) + 'a;

/// One run shares the normalized vector views and a single neighbourhood graph.
/// Checks receive no held locks. Only the caller's thread emits progress.
pub fn analyze(
    docs: &[Document<'_>],
    options: &Options,
    query: Option<Query<'_>>,
    phrases: &BTreeMap<String, Vec<f32>>,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<Output> {
    check()?;
    options.validate()?;
    progress(0., "检查文档向量");
    let budget = budget::Budget::new()?;
    let mut ids = HashSet::with_capacity(docs.len());
    let dim = docs.first().map_or(0, |doc| doc.vector.len());
    let mut matrix = Vec::with_capacity(docs.len());
    for (i, doc) in docs.iter().enumerate() {
        if i % 256 == 0 {
            check()?;
        }
        ensure!(
            !doc.id.trim().is_empty() && ids.insert(doc.id),
            "第 {} 行文档编号缺失或重复",
            i + 1
        );
        ensure!(
            doc.vector.len() == dim,
            "文档 {} 的向量维数与语料不一致",
            doc.id
        );
        matrix.push(Unit::new(doc.vector, doc.id)?);
    }
    drop(ids);
    let mut tables = BTreeMap::new();
    if options.keywords {
        for (term, v) in phrases {
            budget.charge("候选短语向量", keywords::vector_cost(term, v.len()))?;
        }
    }
    let mut details = json!({"documents":docs.len(), "dimensions":dim, "metric":"cosine"});
    if options.search {
        check()?;
        progress(0.03, "计算语义检索和词项相关性");
        let q = query.ok_or_else(|| anyhow::anyhow!("请提供检索文本和检索向量"))?;
        let (rows, audit) = rank::search(docs, &matrix, options, q, check)?;
        for row in &rows {
            budget.row("语义检索", row)?;
        }
        tables.insert("semantic_search".to_owned(), rows);
        details["search"] = audit;
    }
    // A query is a single exact pass. Build the KNN graph only for tasks
    // involving comparisons between many document vectors.
    let graph_k = (if options.neighbors || options.duplicates {
        options.top_k
    } else {
        0
    })
    .max(
        if options.projection == Projection::Umap || options.topics {
            15
        } else {
            0
        },
    )
    .min(docs.len().saturating_sub(1));
    let graph_space = budget.reserve("语义近邻图", index::storage(docs.len(), graph_k))?;
    let graph = if graph_k > 0 {
        let (graph, audit) = index::build(
            &matrix,
            graph_k,
            options.index,
            &budget,
            check,
            &mut |fraction, msg| progress(0.08 + 0.37 * fraction, msg),
        )?;
        details["neighbors"] = audit;
        graph
    } else {
        vec![Vec::new(); docs.len()]
    };
    if options.neighbors || options.duplicates {
        progress(0.46, "核对近邻和疑似重复文档");
        rank::edges(docs, &graph, options, &mut tables, &budget, check)?;
    }
    let mut clusters = None;
    if options.clusters {
        check()?;
        progress(0.5, "聚合语义相近的文档");
        let partition = cluster::fit(&matrix, options.cluster_k, check)?;
        details["clusters"] = partition.audit();
        tables.insert(
            "semantic_clusters".to_owned(),
            partition.rows(docs, &budget, check)?,
        );
        clusters = Some(partition.labels());
    }
    let mut topics = None;
    if options.topics {
        check()?;
        progress(0.62, "计算密度主题和主题特征词");
        let result = topics::fit(docs, &matrix, &graph, options, &budget, check)?;
        details["topics"] = result.audit;
        tables.insert("semantic_topics".to_owned(), result.documents);
        tables.insert("semantic_topic_terms".to_owned(), result.terms);
        topics = Some(result.labels);
    }
    if options.projection != Projection::None {
        check()?;
        progress(0.72, "投影文档向量");
        let (xy, audit) = project::embed(
            &matrix,
            &graph,
            options.projection,
            &budget,
            check,
            &mut |fraction, msg| progress(0.72 + 0.19 * fraction, msg),
        )?;
        let mut rows = Vec::with_capacity(docs.len());
        for (i, (doc, [x, y])) in docs.iter().zip(xy).enumerate() {
            if i % 512 == 0 {
                check()?;
            }
            ensure!(
                x.is_finite() && y.is_finite(),
                "投影坐标溢出，请检查嵌入向量"
            );
            let mut row =
                json!({"doc_id":doc.id, "title":doc.title,"x":x, "y":y,"method":audit["method"]});
            if let Some(labels) = &clusters {
                row["cluster_id"] = json!(labels[i]);
            }
            if let Some(labels) = &topics {
                row["topic_id"] = json!(labels[i]);
            }
            budget.push("语义地图", &mut rows, row)?;
        }
        details["projection"] = audit;
        tables.insert("semantic_projection".to_owned(), rows);
    }
    drop(graph);
    drop(graph_space);
    if options.keywords {
        check()?;
        progress(0.92, "按文档和短语的语义相似度提取关键词");
        let (rows, audit) = keywords::rank(docs, &matrix, options, phrases, &budget, check)?;
        tables.insert("semantic_keywords".to_owned(), rows);
        details["keywords"] = audit;
    }
    check()?;
    details["memory"] = budget.audit();
    progress(1., "语义分析已完成");
    Ok(Output { tables, details })
}
