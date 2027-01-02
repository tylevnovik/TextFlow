//! Physical requirements of a logical pass. Admission uses estimated sizes.
//! Execution resolves Auto on retained tokens and excludes cached consumers.
//! This structure never becomes part of a request or its canonical digest.
use crate::{KeywordMethod, Options, prepare::Prepared, tuning::FeatureRanking};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum MatrixUse {
    None,
    ReadOnly,
    // The original CLI applies the selection in-place, even to TF-IDF keywords.
    Masked(usize, FeatureRanking),
}

#[derive(Copy, Clone)]
pub(crate) struct PassNeeds<'a> {
    pub options: &'a Options,
    pub keywords: Option<KeywordMethod>,
    pub matrix: MatrixUse,
    pub group_documents: bool,
}

impl Options {
    fn keyword_request(
        &self,
        documents: u64,
        tokens: impl FnOnce() -> u64,
        nonempty: impl FnOnce() -> bool,
    ) -> Option<KeywordMethod> {
        if !self.keywords && !self.institution_keywords {
            return None;
        }
        Some(match self.keyword_method {
            KeywordMethod::Auto if (documents < 2_000 && tokens() < 150_000) || !nonempty() => {
                KeywordMethod::Yake
            }
            KeywordMethod::Auto => KeywordMethod::Tfidf,
            method => method,
        })
    }

    pub(crate) fn resolved_keywords(&self, docs: &[Prepared]) -> Option<KeywordMethod> {
        self.keyword_request(
            docs.len() as u64,
            || docs.iter().map(|d| d.tokens.len() as u64).sum(),
            || {
                docs.iter()
                    .any(|d| d.tokens.iter().any(|t| !t.trim().is_empty()))
            },
        )
    }
}

impl<'a> PassNeeds<'a> {
    pub fn estimate(options: &'a Options, docs: u64, tokens: u64) -> Self {
        Self::new(
            options,
            options.keyword_request(docs, || tokens, || tokens != 0),
        )
    }

    pub fn measured(options: &'a Options, docs: &[Prepared]) -> Self {
        Self::new(options, options.resolved_keywords(docs))
    }

    fn new(options: &'a Options, keywords: Option<KeywordMethod>) -> Self {
        let matrix = if !options.needs_matrix(keywords) {
            MatrixUse::None
        } else if let (None, Some(limit)) = (&options.branches, options.feature_term_count) {
            MatrixUse::Masked(limit, options.tuning.feature_ranking)
        } else {
            MatrixUse::ReadOnly
        };
        Self {
            options,
            keywords,
            matrix,
            group_documents: options.document_clusters
                || (options.institution_topics
                    && !options.institution_keyword_members
                    && options.institution_topic_k.is_none()),
        }
    }

    /// Removing a complete cache group can disable, but never change, a method.
    pub fn remaining(self, options: &Options) -> PassNeeds<'_> {
        PassNeeds::new(
            options,
            self.keywords
                .filter(|_| options.keywords || options.institution_keywords),
        )
    }

    pub fn keyword_mask(self) -> Option<(usize, FeatureRanking)> {
        match (self.keywords, self.matrix) {
            (Some(KeywordMethod::Tfidf), MatrixUse::Masked(limit, ranking)) => {
                Some((limit, ranking))
            }
            _ => None,
        }
    }
}

/// Only immutable feature spaces can be reused. Keep the same conservative
/// choice in the memory forecast and when planning the remaining passes.
pub(crate) fn shared_readers<'a>(passes: impl Iterator<Item = PassNeeds<'a>>) -> Option<usize> {
    let mut readers = 0;
    for pass in passes {
        match pass.matrix {
            MatrixUse::None => (),
            MatrixUse::ReadOnly => readers += 1,
            MatrixUse::Masked(..) => return None,
        }
    }
    (readers >= 2).then_some(readers)
}

/// GPU inference only reads the original sources and prepared tokens.
/// Never overlap two model workers or speculate on automatic backend choice.
pub(crate) fn gpu(options: &Options) -> bool {
    options
        .semantic
        .as_ref()
        .is_some_and(|p| p.backend == crate::semantic::Backend::SpecializedGpu)
}

pub(crate) fn can_pair(first: &Options, second: &Options) -> bool {
    match (&first.semantic, &second.semantic) {
        (None, None) => true,
        (Some(_), None) => gpu(first),
        (None, Some(_)) => gpu(second),
        _ => false,
    }
}

/// Pair eligible passes greedily, preferring heterogeneous (explicit Vulkan +
/// classic CPU) overlaps across non-adjacent positions before pairing two
/// classic passes. Callers still publish results in original request order.
pub(crate) fn plan_pairs(options: &[&Options], eligible: &[bool]) -> Vec<(usize, Option<usize>)> {
    assert_eq!(options.len(), eligible.len());
    let mut used = vec![false; options.len()];
    let mut waves = Vec::with_capacity(options.len());
    for i in 0..options.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        if !eligible[i] {
            waves.push((i, None));
            continue;
        }
        let mut hetero = None;
        let mut same = None;
        for j in (i + 1)..options.len() {
            if used[j] || !eligible[j] || !can_pair(options[i], options[j]) {
                continue;
            }
            if gpu(options[i]) != gpu(options[j]) {
                hetero = Some(j);
                break;
            }
            if same.is_none() {
                same = Some(j);
            }
        }
        let partner = hetero.or(same);
        if let Some(j) = partner {
            used[j] = true;
        }
        waves.push((i, partner));
    }
    waves
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_threshold_and_legacy_mask_drive_both_estimate_and_projection() {
        let mut o = Options {
            keywords: true,
            keyword_method: KeywordMethod::Auto,
            feature_term_count: Some(7),
            ..Default::default()
        };
        for (docs, tokens) in [(1_999, 149_999), (2_000, 0)] {
            let pass = PassNeeds::estimate(&o, docs, tokens);
            assert_eq!(pass.keywords, Some(KeywordMethod::Yake));
            assert_eq!(pass.keyword_mask(), None);
        }
        for (docs, tokens) in [(2_000, 1), (1_999, 150_000)] {
            let pass = PassNeeds::estimate(&o, docs, tokens);
            assert_eq!(pass.keyword_mask(), Some((7, FeatureRanking::Tfidf)));
            assert_eq!(shared_readers([pass, pass].into_iter()), None);
        }
        o.feature_term_count = None;
        let pass = PassNeeds::estimate(&o, 2_000, 1);
        assert_eq!(shared_readers([pass, pass].into_iter()), Some(2));
    }

    #[test]
    fn plan_pairs_prefers_non_adjacent_heterogeneous_overlap() {
        let classic = Options::default();
        let make_sem = |backend| Options {
            semantic: Some(Box::new(crate::semantic::Plan {
                backend,
                ..Default::default()
            })),
            ..Default::default()
        };
        let vulkan = make_sem(crate::semantic::Backend::SpecializedGpu);
        let cpu_sem = make_sem(crate::semantic::Backend::Rten);

        assert_eq!(
            plan_pairs(&[&classic, &classic, &vulkan], &[true, true, true]),
            vec![(0, Some(2)), (1, None)]
        );
        assert_eq!(
            plan_pairs(
                &[&classic, &classic, &classic, &vulkan],
                &[true, true, true, true]
            ),
            vec![(0, Some(3)), (1, Some(2))]
        );
        assert_eq!(
            plan_pairs(&[&cpu_sem, &classic], &[true, true]),
            vec![(0, None), (1, None)]
        );
        assert_eq!(
            plan_pairs(&[&vulkan, &vulkan], &[true, true]),
            vec![(0, None), (1, None)]
        );
        assert_eq!(
            plan_pairs(&[&classic, &classic, &vulkan], &[true, false, true]),
            vec![(0, Some(2)), (1, None)]
        );
    }
}
