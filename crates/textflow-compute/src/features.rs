//! One sparse TF-IDF matrix for feature ranking, keyword extraction and
//! exact related-document search. Terms borrow the prepared token strings.
mod groups;
mod keywords;
mod spherical;
pub(crate) mod topics;
mod yake;
use crate::{Clusters, FeatureTerm, KeywordMethod, Options, Similarity, Tables, prepare::Prepared};
use anyhow::Result;
use indexmap::IndexMap;
use std::sync::Arc;

/// Exported method notes must include secondary passes and text routes.
pub(crate) fn merge_methods(to: &mut Vec<&'static str>, from: &[&'static str]) {
    for method in ["tfidf", "tfidf_keywords", "yake_keywords"] {
        if from.contains(&method) && !to.contains(&method) {
            to.push(method);
        }
    }
}

impl Options {
    pub(crate) fn uses_vectors(&self) -> bool {
        self.needs_matrix(false)
    }
    pub(crate) fn needs_matrix(&self, yake: bool) -> bool {
        self.similarity
            || self.feature_terms
            || (!yake && (self.keywords || self.institution_keywords))
            || self.uses_clustering()
            || self.topic_model.is_some()
    }
    pub(crate) fn uses_yake(&self, docs: &[Prepared]) -> bool {
        if !self.keywords && !self.institution_keywords {
            return false;
        }
        match self.keyword_method {
            KeywordMethod::Tfidf => false,
            KeywordMethod::Yake => true,
            KeywordMethod::Auto => {
                let small = docs.len() < 2000
                    && docs.iter().map(|d| d.tokens.len()).sum::<usize>() < 150_000;
                small
                    || !docs
                        .iter()
                        .any(|d| d.tokens.iter().any(|s| !s.trim().is_empty()))
            }
        }
    }

    pub(crate) fn uses_clustering(&self) -> bool {
        self.document_clusters || self.institution_topics || self.keyword_clusters
    }
    pub(crate) fn uses_counts(&self) -> bool {
        self.frequency || self.term_document || self.term_year || self.cooccurrence
    }
}

struct Matrix<'a> {
    control: crate::RunControl,
    terms: Vec<&'a str>,
    offsets: Vec<usize>,
    indices: Vec<usize>,
    values: Vec<f64>,
    ranks: Vec<usize>,
}

fn normalize(values: &mut [f64]) {
    let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length > 0. {
        for v in values {
            *v /= length;
        }
    }
}

impl<'a> Matrix<'a> {
    fn from_docs(docs: &'a [Prepared], control: &crate::RunControl) -> Self {
        let mut vocabulary = IndexMap::<&str, usize, foldhash::fast::RandomState>::default();
        let mut offsets = Vec::with_capacity(docs.len() + 1);
        let mut indices = Vec::new();
        let mut values = Vec::new();
        offsets.push(0);
        let mut counts = Vec::<usize>::new();
        for doc in docs {
            let start = indices.len();
            for term in doc.tokens.iter().flat_map(|t| t.split_whitespace()) {
                let entry = vocabulary.entry(term);
                let index = entry.index();
                let df = entry.or_insert(0);
                if index == counts.len() {
                    counts.push(0);
                }
                if counts[index] == 0 {
                    *df += 1;
                    indices.push(index);
                }
                counts[index] += 1;
            }
            // CSR columns keep first-encounter IDs. Sort and reset only this
            // row's nonzero slots, never scan the entire vocabulary per row.
            indices[start..].sort_unstable();
            for &index in &indices[start..] {
                values.push(std::mem::take(&mut counts[index]) as f64);
            }
            offsets.push(indices.len());
        }
        drop(counts);
        let idf = vocabulary
            .values()
            .map(|df| ((1. + docs.len() as f64) / (1. + *df as f64)).ln() + 1.)
            .collect::<Vec<_>>();
        let terms = vocabulary.into_keys().collect();
        for (&index, value) in indices.iter().zip(&mut values) {
            *value *= idf[index];
        }
        for range in offsets.windows(2) {
            normalize(&mut values[range[0]..range[1]]);
        }
        Self {
            control: control.clone(),
            terms,
            offsets,
            indices,
            values,
            ranks: Vec::new(),
        }
    }

    fn needs_ranking(&self, options: &Options) -> bool {
        let n = self.terms.len();
        options.feature_terms
            || options.feature_term_count.is_some_and(|k| k < n)
            || options
                .branches
                .as_ref()
                .and_then(|b| b.similarity_feature_count)
                .is_some_and(|k| k < n)
    }
    fn ranking(&mut self, index: bool) -> Ranking {
        let mut scores = vec![0.; self.terms.len()];
        for (&index, &value) in self.indices.iter().zip(&self.values) {
            scores[index] += value;
        }
        let mut ranked: Vec<_> = (0..self.terms.len()).collect();
        ranked.sort_unstable_by(|&i, &j| {
            scores[j]
                .total_cmp(&scores[i])
                .then_with(|| self.terms[i].cmp(self.terms[j]))
        });

        if index {
            self.ranks.resize(self.terms.len(), 0);
            for (i, &col) in ranked.iter().enumerate() {
                self.ranks[col] = i;
            }
        }
        Ranking { scores, ranked }
    }
    fn publish_features(&self, ranking: &Ranking, options: &Options, tables: &mut Tables) {
        let Ranking { scores, ranked } = ranking;
        let cap = options.feature_term_count.unwrap_or(self.terms.len());
        if options.feature_terms {
            tables.selected_feature_terms = ranked
                .iter()
                .enumerate()
                .map(|(i, &column)| FeatureTerm {
                    term: self.terms[column].to_owned(),
                    score: scores[column],
                    selected: i < cap,
                    source: "auto",
                    rank: i + 1,
                })
                .collect();
        }
    }
    fn rank(&mut self, options: &Options, tables: &mut Tables) {
        if !self.needs_ranking(options) {
            return;
        }
        let ordered = self.ranking(options.branches.is_some());
        self.publish_features(&ordered, options, tables);
        let cap = options.feature_term_count.unwrap_or(self.terms.len());
        if options.branches.is_none() && cap < self.terms.len() {
            let ranked = ordered.ranked;
            // Keep full-space weights for keyword ranking. Cosines are computed
            // in the selected subspace, so normalize the projected rows again.
            let mut keep = vec![false; self.terms.len()];
            for &c in &ranked[..cap] {
                keep[c] = true;
            }
            for (&c, value) in self.indices.iter().zip(&mut self.values) {
                if !keep[c] {
                    *value = 0.;
                }
            }
        }
    }

    fn related(&self, docs: &[Prepared], options: &Options) -> Result<Vec<Similarity>> {
        let mut subset;
        let cap = options
            .branches
            .as_ref()
            .map_or(options.feature_term_count, |b| b.similarity_feature_count);
        let values = if let Some(n) = cap.filter(|n| *n < self.terms.len()) {
            subset = self.values.clone();
            if options.branches.is_some() {
                for (&col, v) in self.indices.iter().zip(&mut subset) {
                    if self.ranks[col] >= n {
                        *v = 0.;
                    }
                }
            }
            for range in self.offsets.windows(2) {
                normalize(&mut subset[range[0]..range[1]]);
            }
            &subset
        } else {
            &self.values
        };
        let ids = docs.iter().map(|d| d.id.to_string()).collect::<Vec<_>>();
        let pairs = textflow_kernels::similarity::top_pairs_until(
            &ids,
            &self.offsets,
            &self.indices,
            values,
            options.min_similarity,
            options.similarity_top_k,
            || self.control.is_stopping(),
        );
        self.control.check()?;
        let pairs = pairs.map_err(anyhow::Error::msg)?;
        Ok(pairs
            .into_iter()
            .map(|(left, right, score)| {
                let (a, b) = (&docs[left], &docs[right]);
                Similarity {
                    doc_id_a: a.id.clone(),
                    doc_id_b: b.id.clone(),
                    title_a: a.title.clone(),
                    title_b: b.title.clone(),
                    year_a: a.year,
                    year_b: b.year,
                    institution_a: a.institution.clone(),
                    institution_b: b.institution.clone(),
                    similarity: score,
                    similarity_method: "cosine",
                }
            })
            .collect())
    }
}

fn decimal(value: f64, scale: f64) -> f64 {
    (value * scale).round_ties_even() / scale
}

fn candidate(text: &str) -> Option<Arc<str>> {
    let clean = text.replace(
        |c: char| !(c.is_alphanumeric() || matches!(c, '-' | '/')),
        " ",
    );
    let clean = clean.trim_matches([' ', '-', '/']);
    let cjk = |s: &str| s.chars().any(|c| ('一'..='鿿').contains(&c));
    if clean.is_empty()
        || clean.chars().all(char::is_numeric)
        || (!cjk(clean) && clean.chars().count() < 2)
    {
        return None;
    }
    let name = clean
        .split_whitespace()
        .map(|s| {
            if cjk(s) {
                s.to_owned()
            } else {
                s.to_lowercase()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(name.into())
}

struct Ranking {
    scores: Vec<f64>,
    ranked: Vec<usize>,
}

/// The sparse matrix and optional total-weight order have no mutable
/// per-analysis state. Only projections (cutoffs, axes, models) differ.
pub(super) struct Shared<'a> {
    matrix: Matrix<'a>,
    rank: Option<Ranking>,
}
impl<'a> Shared<'a> {
    pub(super) fn compile(
        docs: &'a [Prepared],
        root: &Options,
        control: &crate::RunControl,
    ) -> Result<Option<Self>> {
        let readers = std::iter::once(root)
            .chain(root.analysis_passes.iter().map(|p| &p.options))
            .filter(|o| o.needs_matrix(o.uses_yake(docs)))
            .collect::<Vec<_>>();
        if readers.len() < 2
            || readers
                .iter()
                .any(|o| o.branches.is_none() && o.feature_term_count.is_some())
        {
            // The original CLI supports destructive feature masks. Keep that
            // isolated so a cap can never alter a sibling's vocabulary.
            return Ok(None);
        }
        let mut matrix = Matrix::from_docs(docs, control);
        control.check()?;
        let rank = readers
            .iter()
            .any(|o| matrix.needs_ranking(o))
            .then(|| matrix.ranking(true));
        Ok(Some(Self { matrix, rank }))
    }
}

pub(crate) fn project(
    context: (&[Prepared], Option<&Shared<'_>>, &crate::RunControl),
    options: &Options,
    tables: &mut Tables,
    clusters: &mut Clusters,
    operations: &mut std::collections::BTreeMap<String, crate::StageRun>,
    progress: &mut impl FnMut(f32, &'static str),
) -> Result<()> {
    let (docs, shared, control) = context;
    let use_yake = options.uses_yake(docs);
    if use_yake {
        progress(0.57, "按文档提取 YAKE 关键词");
        let run = yake::extract(docs, options, tables, control)?;
        operations.insert("keyword_extraction".into(), run);
        if !options.needs_matrix(true) {
            return Ok(());
        }
    }
    let mut local;
    let matrix = if let Some(shared) = shared {
        if let Some(ranking) = &shared.rank {
            shared.matrix.publish_features(ranking, options, tables);
        }
        &shared.matrix
    } else {
        local = Matrix::from_docs(docs, control);
        control.check()?;
        local.rank(options, tables);
        &local
    };
    if matrix.terms.is_empty() && !options.uses_clustering() && options.topic_model.is_none() {
        return Ok(());
    }
    projections(
        matrix,
        docs,
        options,
        tables,
        clusters,
        progress,
        !use_yake && (options.keywords || options.institution_keywords),
    )?;
    control.check()?;
    if options.topic_model.is_some() || options.institution_topic_k.is_some() {
        progress(0.74, "拟合主题模型与机构分布");
        matrix.control.check()?;
        topics::analyze(matrix, docs, options, tables, operations)?;
    }
    Ok(())
}

fn projections(
    matrix: &Matrix<'_>,
    docs: &[Prepared],
    options: &Options,
    tables: &mut Tables,
    clusters: &mut Clusters,
    progress: &mut impl FnMut(f32, &'static str),
    tfidf_keywords: bool,
) -> Result<()> {
    let need_docs = options.document_clusters
        || (options.institution_topics && options.institution_topic_k.is_none());
    // All four readers share one immutable matrix. Isolate only the output
    // vectors and preserve accumulation order within each branch.
    let readers = tfidf_keywords as usize
        + options.similarity as usize
        + (need_docs) as usize
        + options.keyword_clusters as usize;
    if readers > 1
        && (16384..=2_000_000).contains(&matrix.indices.len())
        && textflow_kernels::runtime::threads() > 1
    {
        progress(0.63, "并行计算特征、相似关系和聚类");
        matrix.control.check()?;
        let ((similarity, terms), documents) = textflow_kernels::runtime::install(|| {
            rayon::join(
                || {
                    rayon::join(
                        || {
                            if options.similarity && !matrix.terms.is_empty() {
                                matrix.related(docs, options)
                            } else {
                                Ok(vec![])
                            }
                        },
                        || {
                            let mut out = Tables::default();
                            let info = options
                                .keyword_clusters
                                .then(|| matrix.group_terms(options, &mut out));
                            (info, out.keyword_cluster_result)
                        },
                    )
                },
                || {
                    let mut out = Tables::default();
                    let info = rayon::join(
                        || {
                            if tfidf_keywords {
                                matrix.keywords(docs, options, tables);
                            }
                        },
                        || (need_docs).then(|| matrix.group_documents(docs, options, &mut out)),
                    )
                    .1;
                    (info, out)
                },
            )
        });
        tables.similarity_table = similarity?;
        (clusters.terms, tables.keyword_cluster_result) = terms;
        clusters.documents = documents.0;
        tables.clustering_result = documents.1.clustering_result;
        tables.topic_summary_table = documents.1.topic_summary_table;
        tables.institution_topic_cooccurrence = documents.1.institution_topic_cooccurrence;
        return Ok(());
    }
    if tfidf_keywords {
        matrix.keywords(docs, options, tables);
    }
    if options.similarity && !matrix.terms.is_empty() {
        progress(0.61, "检索相似文档");
        matrix.control.check()?;
        tables.similarity_table = matrix.related(docs, options)?;
    }
    if need_docs {
        progress(0.66, "按文档聚类，汇总机构与主题");
        matrix.control.check()?;
        clusters.documents = Some(matrix.group_documents(docs, options, tables));
    }
    if options.keyword_clusters {
        progress(0.72, "按文档分布对特征词聚类");
        matrix.control.check()?;
        clusters.terms = Some(matrix.group_terms(options, tables));
    }
    Ok(())
}
