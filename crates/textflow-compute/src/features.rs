//! One sparse TF-IDF matrix for feature ranking, keyword extraction and
//! exact related-document search. Terms borrow the prepared token strings.
mod affiliations;
mod groups;
mod keywords;
mod rankers;
pub(crate) use rankers::align_keywords;
mod similarity;
pub(crate) mod spherical;
mod tasks;
pub(crate) mod topics;
pub(crate) mod yake;
use crate::projection::{
    at,
    plan::{MatrixUse, PassNeeds, shared_readers},
};
use crate::{
    Clusters, FeatureTerm, KeywordMethod, Options, Tables, prepare::Prepared,
    tuning::FeatureRanking,
};
use anyhow::Result;
use indexmap::IndexMap;
use std::sync::Arc;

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
    fn from_docs(docs: &'a [Prepared], control: &crate::RunControl) -> Result<Self> {
        let mut vocabulary = IndexMap::<&str, usize, foldhash::fast::RandomState>::default();
        let mut offsets = Vec::with_capacity(docs.len() + 1);
        let mut indices = Vec::new();
        let mut values = Vec::new();
        offsets.push(0);
        let mut counts = Vec::<usize>::new();
        for (row, doc) in docs.iter().enumerate() {
            if row.is_multiple_of(128) {
                control.check()?;
            }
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
        control.check()?;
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
        Ok(Self {
            control: control.clone(),
            terms,
            offsets,
            indices,
            values,
            ranks: Vec::new(),
        })
    }

    fn needs_ranking(&self, options: &Options) -> bool {
        let n = self.terms.len();
        options.feature_terms
            || ((options.branches.is_none() || options.keyword_clusters)
                && options.feature_term_count.is_some_and(|k| k < n))
            || (options.similarity && options.similarity_feature_limit().is_some_and(|k| k < n))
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
    pub(super) readers: usize,
}
impl<'a> Shared<'a> {
    pub(super) fn compile<'p>(
        docs: &'a [Prepared],
        pending: impl Iterator<Item = PassNeeds<'p>> + Clone,
        control: &crate::RunControl,
    ) -> Result<Option<Self>> {
        let Some(readers) = shared_readers(pending.clone()) else {
            return Ok(None);
        };
        control.check()?;
        let mut matrix = Matrix::from_docs(docs, control)?;
        control.check()?;
        let rank = pending
            .filter(|p| p.matrix == MatrixUse::ReadOnly)
            .any(|p| matrix.needs_ranking(p.options))
            .then(|| matrix.ranking(true, FeatureRanking::Tfidf));
        Ok(Some(Self {
            matrix,
            rank,
            readers,
        }))
    }
}

pub(crate) fn project(
    context: (&[Prepared], Option<&Shared<'_>>, &crate::RunControl),
    needs: PassNeeds<'_>,
    tables: &mut Tables,
    clusters: &mut Clusters,
    operations: &mut std::collections::BTreeMap<String, crate::StageRun>,
    progress: &mut impl FnMut(f32, &'static str),
) -> Result<bool> {
    let (docs, shared, control) = context;
    let options = needs.options;
    let keywords = needs.keywords;
    if let Some(method) = keywords.filter(|&m| m != KeywordMethod::Tfidf) {
        progress(0.57, "按文档提取关键词与术语");
        let run = if method == KeywordMethod::Yake {
            yake::extract(docs, options, tables, control).map_err(at("keyword_extraction"))?
        } else {
            rankers::extract(docs, options, tables, control).map_err(at("keyword_extraction"))?
        };
        operations.insert("keyword_extraction".into(), run);
        if needs.matrix == MatrixUse::None {
            return Ok(false);
        }
    }
    let mut local;
    let base;
    let (matrix, default_order) = if let Some(shared) = shared {
        (&shared.matrix, shared.rank.as_ref())
    } else {
        local = Matrix::from_docs(docs, control)?;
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
        return Ok(false);
    }
    let readers = tasks::Readers {
        matrix,
        docs,
        needs,
        selected: mask.as_deref(),
    };
    let outcome = readers.run(progress)?;
    let parallel = outcome.parallel;
    let evaluation = outcome.publish(tables, clusters);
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
    Ok(parallel)
}
