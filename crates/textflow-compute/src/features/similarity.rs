//! One definition ties a kernel metric to its public row and audit names.
use super::{Matrix, normalize};
use crate::{Options, Similarity, SimilarityMethod, prepare::Prepared};
use anyhow::Result;
use textflow_kernels::similarity::{Metric, Search, top_pairs_by};

struct Method {
    metric: Metric,
    name: &'static str,
    batch: &'static str,
    label: &'static str,
}
impl SimilarityMethod {
    fn descriptor(self) -> Method {
        match self {
            Self::Cosine => Method {
                metric: Metric::Cosine,
                name: "cosine",
                batch: "sparse_cosine_top_k",
                label: "稀疏余弦相似度 · 全局 Top K",
            },
            Self::Jaccard => Method {
                metric: Metric::Jaccard,
                name: "jaccard",
                batch: "sparse_jaccard_top_k",
                label: "Jaccard 词项集合相似度 · 全局 Top K",
            },
            Self::Dice => Method {
                metric: Metric::Dice,
                name: "dice",
                batch: "sparse_dice_top_k",
                label: "Sørensen–Dice 词项集合相似度 · 全局 Top K",
            },
        }
    }

    pub(crate) fn audit(self) -> (&'static str, &'static str) {
        let method = self.descriptor();
        (method.batch, method.label)
    }
}

impl Matrix<'_> {
    pub(super) fn related(&self, docs: &[Prepared], options: &Options) -> Result<Vec<Similarity>> {
        let Method { name, metric, .. } = options.similarity_method.descriptor();
        let mut subset;
        // A legacy set projection is already masked in-place. Only cosine
        // needs a private, re-normalized copy in that case.
        let cap = options
            .similarity_feature_limit()
            .filter(|_| options.branches.is_some() || metric == Metric::Cosine);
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
        let pairs = top_pairs_by(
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
                    similarity_method: name,
                }
            })
            .collect())
    }
}
