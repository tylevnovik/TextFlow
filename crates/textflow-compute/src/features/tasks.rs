//! Independent consumers of a read-only TF-IDF matrix. Both schedules return
//! the same typed results. Only the coordinator attaches rows and evidence.
use super::{Matrix, spherical::Vectors};
use crate::{
    ClusterInfo, Clusters, KeywordMethod, Similarity, Tables,
    prepare::Prepared,
    projection::{at, plan::PassNeeds},
};
use anyhow::Result;
use textflow_kernels::runtime;

pub(super) struct Readers<'a> {
    pub matrix: &'a Matrix<'a>,
    pub docs: &'a [Prepared],
    pub needs: PassNeeds<'a>,
    pub selected: Option<&'a [bool]>,
}

/// Reader output includes every typed table, dynamic summary and private
/// membership mask. Moving columns avoids a second per-row materialization.
struct Output<T> {
    rows: Tables,
    fit: T,
}
impl<T> Output<T> {
    fn collect(run: impl FnOnce(&mut Tables) -> T) -> Self {
        let mut rows = Tables::default();
        let fit = run(&mut rows);
        Self { rows, fit }
    }

    fn publish(mut self, tables: &mut Tables) -> T {
        self.rows.split_projection(tables, |_| true);
        self.fit
    }
}

pub(super) struct Outcome {
    pub parallel: bool,
    keywords: Option<Output<()>>,
    similarity: Vec<Similarity>,
    documents: Option<Output<(ClusterInfo, Option<Vectors>)>>,
    terms: Option<Output<ClusterInfo>>,
}
impl Outcome {
    pub fn publish(self, tables: &mut Tables, clusters: &mut Clusters) -> Option<Vectors> {
        if let Some(keywords) = self.keywords {
            keywords.publish(tables);
        }
        tables.similarity_table = self.similarity;
        clusters.terms = self.terms.map(|out| out.publish(tables));
        let (fit, vectors) = self.documents?.publish(tables);
        clusters.documents = Some(fit);
        vectors
    }
}

impl Readers<'_> {
    pub fn run(self, progress: &mut impl FnMut(f32, &'static str)) -> Result<Outcome> {
        let Self {
            matrix,
            docs,
            needs,
            selected,
        } = self;
        let options = needs.options;
        let tfidf = needs.keywords == Some(KeywordMethod::Tfidf);
        // A nonempty vocabulary keeps zero rows for zero-threshold searches.
        let compare = options.similarity && !matrix.terms.is_empty();
        let count = [
            tfidf,
            compare,
            needs.group_documents,
            options.keyword_clusters,
        ]
        .into_iter()
        .filter(|&enabled| enabled)
        .count();
        let parallel = count > 1
            && matrix
                .control
                .parallel_branches(matrix.indices.len(), 2_000_000)
            && runtime::threads() > 1;
        let keywords = || tfidf.then(|| Output::collect(|out| matrix.keywords(docs, options, out)));
        let similarity = || {
            if compare {
                matrix
                    .related(docs, options)
                    .map_err(at("similarity_analysis"))
            } else {
                Ok(vec![])
            }
        };
        let documents = || {
            needs
                .group_documents
                .then(|| Output::collect(|out| matrix.group_documents(docs, options, out)))
        };
        let terms = || {
            options
                .keyword_clusters
                .then(|| Output::collect(|out| matrix.group_terms(options, selected, out)))
        };
        let (keywords, similarity, documents, terms) = if parallel {
            progress(0.63, "并行计算特征、相似关系和聚类");
            matrix.control.check()?;
            let ((pairs, groups), (words, docs)) = runtime::install(|| {
                rayon::join(
                    || rayon::join(similarity, terms),
                    || rayon::join(keywords, documents),
                )
            });
            (words, pairs?, docs, groups)
        } else {
            let mut announce = |active, step, msg| {
                if active {
                    progress(step, msg);
                }
                matrix.control.check()
            };
            let words = keywords();
            announce(compare, 0.61, "检索相似文档")?;
            let pairs = similarity()?;
            announce(needs.group_documents, 0.66, "按文档聚类，汇总机构与主题")?;
            let docs = documents();
            announce(options.keyword_clusters, 0.72, "按文档分布对特征词聚类")?;
            (words, pairs, docs, terms())
        };
        matrix.control.check()?;
        Ok(Outcome {
            parallel,
            keywords,
            similarity,
            documents,
            terms,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Cache, Query, Report, RunControl,
        resources::{self, Budget, Forecast, Memory, Mode},
    };
    use anyhow::Result;
    use serde_json::json;
    use textflow_kernels::runtime;

    #[test]
    fn every_reader_keeps_rows_masks_and_audit_under_both_schedules() -> Result<()> {
        let documents = (0..192)
            .map(|i| {
                let tokens = (0..96)
                    .map(|n| format!("term{}", (n + i * 11) % 253))
                    .collect::<Vec<_>>();
                json!({"doc_id":format!("d{i:04}"), "institution":format!("org{}",i%3),
                    "year":2020+i%3, "filtered_tokens":tokens})
            })
            .collect::<Vec<_>>();
        let input = json!({
            "stage":"filtered","documents":documents,
            "options":{
                "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
                "include_tokens":true,"keywords":true,"keyword_method":"tfidf","institution_keywords":true,
                "document_clusters":true,"keyword_clusters":true,"institution_topics":true,"cluster_k":2,
                "similarity":true,"min_similarity":0.0,"similarity_top_k":50,
                "branches":{"keyword_cluster_k":3,"similarity_feature_count":22},
                "feature_term_count":31,"tuning":{"feature_ranking":"coverage"}
            }
        });
        let query = || serde_json::from_value::<Query>(input.clone());
        let q = query()?;
        let forecast = Forecast::new(resources::measure(&q), &q.options, 6);
        let decision = |space| {
            let total_bytes = 16 << 30;
            forecast.decide(Budget::system(Some(Memory {
                total_bytes,
                available_bytes: resources::reserve(total_bytes) + space,
            })))
        };
        let normal = decision(forecast.normal.bytes());
        let limited = decision(forecast.normal.bytes() - 1);
        assert_eq!(normal.mode, Mode::Normal);
        assert_eq!(limited.mode, Mode::Staggered);
        let run = |threads, gate| -> Result<Report> {
            runtime::with_threads(threads, || {
                let control = RunControl::default().scheduled(gate);
                let mut last = 0.;
                crate::run_impl(
                    query()?,
                    None,
                    &mut Cache::None,
                    None,
                    &control,
                    &mut |f, _| {
                        assert!(f >= last);
                        last = f;
                    },
                )
            })
            .map_err(anyhow::Error::msg)?
        };
        let mut sequential = run(1, &normal)?;
        let concurrent = run(6, &normal)?;
        let staggered = run(6, &limited)?;
        assert!(!sequential.parallel_branches);
        assert_eq!(concurrent.parallel_branches, concurrent.parallelism > 1);
        assert!(!staggered.parallel_branches);
        assert_eq!(sequential.tables.group_membership.len(), 192);
        assert!(!sequential.tables.extra["document_group_summary"].is_empty());
        assert!(!sequential.tables.extra["institution_group_summary"].is_empty());
        let clear_times = |r: &mut Report| {
            for step in r.operations.values_mut() {
                step.duration_ms = 0.;
            }
        };
        clear_times(&mut sequential);
        for mut other in [concurrent, staggered] {
            clear_times(&mut other);
            assert_eq!(other.input_sha256, sequential.input_sha256);
            assert_eq!(other.batches, sequential.batches);
            assert_eq!(
                other.tables.group_membership,
                sequential.tables.group_membership
            );
            assert_eq!(
                serde_json::to_vec(&other.tables)?,
                serde_json::to_vec(&sequential.tables)?
            );
            assert_eq!(json!(other.clusters), json!(sequential.clusters));
            assert_eq!(json!(other.operations), json!(sequential.operations));
        }
        Ok(())
    }
}
