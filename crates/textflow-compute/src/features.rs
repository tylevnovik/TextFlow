//! One sparse TF-IDF matrix for feature ranking, keyword extraction and
//! exact related-document search. Terms borrow the prepared token strings.
mod affiliations;
mod groups;
mod keywords;
mod rankers;
pub(crate) use rankers::align_keywords;
pub(crate) mod spherical;
pub(crate) mod topics;
pub(crate) mod yake;
use crate::projection::at;
use crate::{
    Clusters, FeatureTerm, KeywordMethod, Options, Similarity, SimilarityMethod, Tables,
    prepare::Prepared, tuning::FeatureRanking,
};
use anyhow::Result;
use indexmap::IndexMap;
use std::sync::Arc;
use textflow_kernels::similarity::{Metric, Search};

/// Exported method notes must include secondary passes and text routes.
pub(crate) fn merge_methods(to: &mut Vec<&'static str>, from: &[&'static str]) {
    for &method in from {
        if (method == "tfidf" || method.ends_with("_keywords") || method.starts_with("sparse_"))
            && !to.contains(&method)
        {
            to.push(method);
        }
    }
}

impl Options {
    pub(crate) fn uses_rankers(&self) -> bool {
        self.keep_original_order
            && std::iter::once(self)
                .chain(self.analysis_passes.iter().map(|pass| &pass.options))
                .any(|o| {
                    (o.keywords || o.institution_keywords)
                        && o.keyword_method != KeywordMethod::Tfidf
                })
    }
    pub(crate) fn uses_vectors(&self) -> bool {
        self.keywords || self.institution_keywords || self.needs_matrix(None)
    }
    pub(crate) fn needs_matrix(&self, keywords: Option<KeywordMethod>) -> bool {
        self.similarity
            || self.feature_terms
            || keywords == Some(KeywordMethod::Tfidf)
            || self.uses_clustering()
            || self.topic_model.is_some()
    }
    pub(super) fn similarity_feature_limit(&self) -> Option<usize> {
        self.branches
            .as_ref()
            .map_or(self.feature_term_count, |b| b.similarity_feature_count)
    }
    pub(crate) fn resolved_keywords(&self, docs: &[Prepared]) -> Option<KeywordMethod> {
        if !self.keywords && !self.institution_keywords {
            return None;
        }
        Some(match self.keyword_method {
            KeywordMethod::Auto => {
                let small = docs.len() < 2000
                    && docs.iter().map(|d| d.tokens.len()).sum::<usize>() < 150_000;
                if small
                    || !docs
                        .iter()
                        .any(|d| d.tokens.iter().any(|s| !s.trim().is_empty()))
                {
                    KeywordMethod::Yake
                } else {
                    KeywordMethod::Tfidf
                }
            }
            method => method,
        })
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
    fn order(&self, mode: FeatureRanking) -> Ranking {
        let mut scores = vec![0.; self.terms.len()];
        // There is exactly one nonzero per document/column in this CSR.
        let mut df = (mode == FeatureRanking::Mean).then(|| vec![0usize; scores.len()]);
        for (&index, &value) in self.indices.iter().zip(&self.values) {
            scores[index] += if mode == FeatureRanking::Coverage {
                1.
            } else {
                value
            };
            if let Some(counts) = df.as_mut() {
                counts[index] += 1;
            }
        }
        if let Some(df) = df {
            for (score, n) in scores.iter_mut().zip(df) {
                *score /= n.max(1) as f64;
            }
        }
        let mut ranked: Vec<_> = (0..self.terms.len()).collect();
        ranked.sort_unstable_by(|&i, &j| {
            scores[j]
                .total_cmp(&scores[i])
                .then_with(|| self.terms[i].cmp(self.terms[j]))
        });

        Ranking { scores, ranked }
    }

    fn ranking(&mut self, index: bool, mode: FeatureRanking) -> Ranking {
        let order = self.order(mode);
        if index {
            self.ranks.resize(self.terms.len(), 0);
            for (i, &col) in order.ranked.iter().enumerate() {
                self.ranks[col] = i;
            }
        }
        order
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
    // The original CLI mask projects every document analysis onto the top
    // terms. Workflow feature selectors belong to independent branches.
    fn document_dimensions(&self, options: &Options) -> usize {
        options
            .feature_term_count
            .filter(|&n| options.branches.is_none() && n < self.terms.len())
            .unwrap_or(self.terms.len())
    }
    fn rank(&mut self, options: &Options) -> Option<Ranking> {
        if !self.needs_ranking(options) {
            return None;
        }
        // Workflow similarity has an independent TF-IDF cap. The original CLI
        // mask applies to all vector analyses by design.
        let mode = if options.branches.is_some() {
            FeatureRanking::Tfidf
        } else {
            options.tuning.feature_ranking
        };
        let ordered = self.ranking(options.branches.is_some(), mode);
        let cap = self.document_dimensions(options);
        if cap < self.terms.len() {
            let ranked = &ordered.ranked;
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
        Some(ordered)
    }

    fn related(&self, docs: &[Prepared], options: &Options) -> Result<Vec<Similarity>> {
        let (method, metric) = match options.similarity_method {
            SimilarityMethod::Cosine => ("cosine", Metric::Cosine),
            SimilarityMethod::Jaccard => ("jaccard", Metric::Jaccard),
            SimilarityMethod::Dice => ("dice", Metric::Dice),
        };
        let mut subset;
        let cap = options.similarity_feature_limit();
        let values = if let Some(n) = cap.filter(|n| *n < self.terms.len()) {
            subset = self.values.clone();
            if options.branches.is_some() {
                for (&col, v) in self.indices.iter().zip(&mut subset) {
                    if self.ranks[col] >= n {
                        *v = 0.;
                    }
                }
            }
            if metric == Metric::Cosine {
                for range in self.offsets.windows(2) {
                    normalize(&mut subset[range[0]..range[1]]);
                }
            }
            &subset
        } else {
            &self.values
        };
        let ids = docs.iter().map(|d| d.id.to_string()).collect::<Vec<_>>();
        let pairs = textflow_kernels::similarity::top_pairs_by(
            &ids,
            &self.offsets,
            &self.indices,
            values,
            Search {
                metric,
                minimum: options.min_similarity,
                limit: options.similarity_top_k,
            },
            || self.control.should_abort_work(),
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
                    similarity_method: method,
                }
            })
            .collect())
    }
}

fn decimal(value: f64, scale: f64) -> f64 {
    (value * scale).round_ties_even() / scale
}

fn candidate(text: &str) -> Option<Arc<str>> {
    let mut name = String::with_capacity(text.len());
    let mut pending_space = false;
    let mut has_cjk = false;
    let mut all_numeric = true;
    let mut char_count = 0usize;
    let mut start_trimmed = true;
    let mut trailing_buf = String::new();
    for c in text.chars() {
        let keep = c.is_alphanumeric() || matches!(c, '-' | '/');
        if !keep {
            if !start_trimmed {
                pending_space = true;
            }
            continue;
        }
        if start_trimmed && matches!(c, '-' | '/') {
            continue;
        }
        start_trimmed = false;
        if pending_space {
            trailing_buf.clear();
            name.push(' ');
            char_count += 1;
            pending_space = false;
            all_numeric = false;
        }
        let is_han = ('一'..='鿿').contains(&c);
        if is_han {
            has_cjk = true;
            all_numeric = false;
            trailing_buf.clear();
            name.push(c);
            char_count += 1;
        } else {
            for lc in c.to_lowercase() {
                if !lc.is_numeric() {
                    all_numeric = false;
                }
                if matches!(lc, '-' | '/') {
                    trailing_buf.push(lc);
                } else {
                    trailing_buf.clear();
                }
                name.push(lc);
                char_count += 1;
            }
        }
    }
    let trimmed = name.trim_end_matches([' ', '-', '/']);
    let trim_chars = name.len() - trimmed.len();
    if trim_chars > 0 {
        let drop_cnt = name[trimmed.len()..].chars().count();
        name.truncate(trimmed.len());
        char_count = char_count.saturating_sub(drop_cnt);
    }
    if name.is_empty() || all_numeric || (!has_cjk && char_count < 2) {
        return None;
    }
    // Re-check all_numeric only when there was trailing trim? Any '-'/'/' trimmed
    // might have flipped all_numeric to false! Keep exact parity:
    if name.chars().all(char::is_numeric) {
        return None;
    }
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
            .filter(|o| o.needs_matrix(o.resolved_keywords(docs)))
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
            .then(|| matrix.ranking(true, FeatureRanking::Tfidf));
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
    let keywords = options.resolved_keywords(docs);
    if let Some(method) = keywords.filter(|&m| m != KeywordMethod::Tfidf) {
        progress(0.57, "按文档提取关键词与术语");
        let run = if method == KeywordMethod::Yake {
            yake::extract(docs, options, tables, control).map_err(at("keyword_extraction"))?
        } else {
            rankers::extract(docs, options, tables, control).map_err(at("keyword_extraction"))?
        };
        operations.insert("keyword_extraction".into(), run);
        if !options.needs_matrix(keywords) {
            return Ok(());
        }
    }
    let mut local;
    let base;
    let (matrix, default_order) = if let Some(shared) = shared {
        (&shared.matrix, shared.rank.as_ref())
    } else {
        local = Matrix::from_docs(docs, control);
        control.check()?;
        base = local.rank(options);
        (&local, base.as_ref())
    };
    // A custom feature order is local to this pass. Never mutate the
    // shared inverse ranks used by sibling similarity projections.
    let custom = ((options.branches.is_some() || shared.is_some())
        && options.tuning.feature_ranking != FeatureRanking::Tfidf
        && (options.feature_terms
            || (options.keyword_clusters && options.feature_term_count.is_some())))
    .then(|| matrix.order(options.tuning.feature_ranking));
    if let Some(ranking) = custom.as_ref().or(default_order) {
        matrix.publish_features(ranking, options, tables);
    }
    let mask = custom.as_ref().and_then(|order| {
        let n = options
            .feature_term_count
            .filter(|&n| options.keyword_clusters && n < matrix.terms.len())?;
        let mut selected = vec![false; matrix.terms.len()];
        for &col in &order.ranked[..n] {
            selected[col] = true;
        }
        Some(selected)
    });
    drop(custom);
    if matrix.terms.is_empty() && !options.uses_clustering() && options.topic_model.is_none() {
        return Ok(());
    }
    let evaluation = projections(
        (matrix, mask.as_deref()),
        docs,
        options,
        tables,
        clusters,
        progress,
        keywords == Some(KeywordMethod::Tfidf),
    )?;
    control.check()?;
    if options.institution_keyword_members {
        progress(0.72, "沿用已有词簇，按机构统计覆盖文档");
        matrix
            .count_keyword_groups(docs, options, tables)
            .map_err(at("institution_topic_analysis"))?;
    }
    if let Some(data) = evaluation {
        progress(0.73, "评估聚类分离度与稳定性");
        crate::evaluation::run(
            tables,
            operations,
            options,
            &data,
            clusters
                .documents
                .as_ref()
                .expect("document fit for evaluation"),
            matrix.document_dimensions(options),
        )
        .map_err(at("cluster_evaluation"))?;
        control.check()?;
    }
    if options.topic_model.is_some() || options.institution_topic_k.is_some() {
        progress(0.74, "拟合主题模型与机构分布");
        matrix.control.check()?;
        topics::analyze(matrix, docs, options, tables, operations)?;
    }
    Ok(())
}

fn projections(
    (matrix, selected): (&Matrix<'_>, Option<&[bool]>),
    docs: &[Prepared],
    options: &Options,
    tables: &mut Tables,
    clusters: &mut Clusters,
    progress: &mut impl FnMut(f32, &'static str),
    tfidf_keywords: bool,
) -> Result<Option<spherical::Vectors>> {
    let mut evaluation = None;
    let need_docs = options.document_clusters
        || (options.institution_topics
            && !options.institution_keyword_members
            && options.institution_topic_k.is_none());
    // No vocabulary means no comparison. In a nonempty vocabulary keep
    // zero rows: the kernel admits their zero-score pairs at threshold zero.
    let need_similarity = options.similarity && !matrix.terms.is_empty();
    // All four readers share one immutable matrix. Isolate only the output
    // vectors and preserve accumulation order within each branch.
    let readers = tfidf_keywords as usize
        + need_similarity as usize
        + (need_docs) as usize
        + options.keyword_clusters as usize;
    if readers > 1
        && matrix
            .control
            .parallel_branches(matrix.indices.len(), 2_000_000)
        && textflow_kernels::runtime::threads() > 1
    {
        progress(0.63, "并行计算特征、相似关系和聚类");
        matrix.control.check()?;
        let ((similarity, terms), documents) = textflow_kernels::runtime::install(|| {
            rayon::join(
                || {
                    rayon::join(
                        || {
                            if need_similarity {
                                matrix.related(docs, options)
                            } else {
                                Ok(vec![])
                            }
                        },
                        || {
                            let mut out = Tables::default();
                            let info = options
                                .keyword_clusters
                                .then(|| matrix.group_terms(options, selected, &mut out));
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
        tables.similarity_table = similarity.map_err(at("similarity_analysis"))?;
        (clusters.terms, tables.keyword_cluster_result) = terms;
        if let Some((info, vectors)) = documents.0 {
            clusters.documents = Some(info);
            evaluation = vectors;
        }
        tables.clustering_result = documents.1.clustering_result;
        // The isolated document branch produces its own named summaries.
        tables.extra.extend(documents.1.extra);
        tables.group_membership = documents.1.group_membership;
        tables.institution_topic_cooccurrence = documents.1.institution_topic_cooccurrence;
        return Ok(evaluation);
    }
    if tfidf_keywords {
        matrix.keywords(docs, options, tables);
    }
    if need_similarity {
        progress(0.61, "检索相似文档");
        matrix.control.check()?;
        tables.similarity_table = matrix
            .related(docs, options)
            .map_err(at("similarity_analysis"))?;
    }
    if need_docs {
        progress(0.66, "按文档聚类，汇总机构与主题");
        matrix.control.check()?;
        let (info, vectors) = matrix.group_documents(docs, options, tables);
        clusters.documents = Some(info);
        evaluation = vectors;
    }
    if options.keyword_clusters {
        progress(0.72, "按文档分布对特征词聚类");
        matrix.control.check()?;
        clusters.terms = Some(matrix.group_terms(options, selected, tables));
    }
    Ok(evaluation)
}
