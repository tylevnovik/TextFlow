//! The document and term axes represent different questions. Cluster each
//! on its own vectors. Institution counts can reuse either set of memberships.
use super::{
    Matrix, decimal,
    spherical::{Row, Vectors},
};
use crate::institutions::{Affiliations, Contribution};
use crate::{
    ClusterInfo, DocumentCluster, InstitutionTopic, KeywordCluster, Options, Tables, Topic,
    prepare::Prepared, tuning::VectorWeight,
};
use indexmap::IndexMap;
use std::sync::Arc;

impl Matrix<'_> {
    fn vectors(
        &self,
        transpose: bool,
        feature_limit: Option<usize>,
        selected: Option<&[bool]>,
        mode: VectorWeight,
    ) -> Vectors {
        let docs = self.offsets.len() - 1;
        let terms = self.terms.len();
        let (height, width) = if transpose {
            (terms, docs)
        } else {
            (docs, terms)
        };
        let mut result = Vectors {
            control: self.control.clone(),
            rows: vec![Row::new(); height],
            width,
        };
        for (i, pair) in self.offsets.windows(2).enumerate() {
            if !transpose {
                result.rows[i].reserve_exact(pair[1] - pair[0]);
            }
        }
        if transpose {
            let mut col_counts = vec![0usize; terms];
            for (p, &term) in self.indices.iter().enumerate() {
                if self.values[p] <= 0. {
                    continue;
                }
                if selected.map_or_else(
                    || feature_limit.is_some_and(|k| self.ranks[term] >= k),
                    |mask| !mask[term],
                ) {
                    continue;
                }
                col_counts[term] += 1;
            }
            for (row, count) in result.rows.iter_mut().zip(col_counts) {
                if count > 0 {
                    row.reserve_exact(count);
                }
            }
        }
        for (i, pair) in self.offsets.windows(2).enumerate() {
            for p in pair[0]..pair[1] {
                let weight = self.values[p];
                if weight <= 0. {
                    continue;
                }
                let weight = match mode {
                    VectorWeight::Tfidf => weight,
                    VectorWeight::Sqrt => weight.sqrt(),
                    VectorWeight::Binary => 1.,
                };
                let term = self.indices[p];
                if transpose {
                    if selected.map_or_else(
                        || feature_limit.is_some_and(|k| self.ranks[term] >= k),
                        |mask| !mask[term],
                    ) {
                        continue;
                    }
                    result.rows[term].push((i, weight));
                } else {
                    result.rows[i].push((term, weight));
                }
            }
        }
        result.normalize();
        result
    }

    pub(super) fn group_documents(
        &self,
        docs: &[Prepared],
        options: &Options,
        tables: &mut Tables,
    ) -> (ClusterInfo, Option<Vectors>) {
        let cfg = &options.tuning;
        let data = self.vectors(false, None, None, cfg.document_weight);
        let fit = || data.fit(options.cluster_k, cfg.document_iterations);
        let project = || options.document_clusters.then(|| data.coordinates());
        // The scatter uses the input vectors independently of the assignments.
        // Only the outer reductions run concurrently; each row keeps its order.
        let (mut groups, xy) = if options.document_clusters
            && self.indices.len() >= 65_536
            && textflow_kernels::runtime::threads() > 1
        {
            textflow_kernels::runtime::install(|| rayon::join(fit, project))
        } else {
            (fit(), project())
        };
        let mut terms: Vec<Vec<Arc<str>>> = Vec::new();
        let mut labels: Vec<Arc<str>> = Vec::new();
        for center in &mut groups.centers {
            let order = |&(i, a): &(usize, f64), &(j, b): &(usize, f64)| {
                b.total_cmp(&a)
                    .then_with(|| self.terms[i].cmp(self.terms[j]))
            };
            let take_n = 6.max(cfg.document_label_terms);
            if center.len() > take_n {
                center.select_nth_unstable_by(take_n, order);
                center.truncate(take_n);
            }
            center.sort_unstable_by(order);
            let best = center
                .iter()
                .take(take_n)
                .map(|&(i, _)| Arc::from(self.terms[i]))
                .collect::<Vec<Arc<str>>>();
            labels.push(label(&best, cfg.document_label_terms));
            terms.push(best);
        }
        let mut totals = vec![(0usize, 0.); groups.centers.len()];
        let mut relations = IndexMap::<(Arc<str>, usize, Option<i64>), Contribution>::new();
        let mut affiliations = Affiliations::topics(cfg).expect("validated affiliation settings");
        for (i, doc) in docs.iter().enumerate() {
            let Some(id) = groups.labels[i] else {
                continue;
            };
            totals[id].0 += 1;
            totals[id].1 += groups.cosine[i];
            if let Some(points) = &xy {
                let (x, y) = points[i];
                tables.clustering_result.push(DocumentCluster {
                    doc_id: doc.id.clone(),
                    cluster_id: id,
                    x: decimal(x, 1e9),
                    y: decimal(y, 1e9),
                    title: doc.title.clone(),
                    year: doc.year,
                    source: doc.source.clone(),
                    institution: doc.institution.clone(),
                    topic_label: labels[id].clone(),
                    distance_to_centroid: decimal(1. - groups.cosine[i], 1e6),
                });
            }
            if options.institution_topics
                && !options.institution_keyword_members
                && options.institution_topic_k.is_none()
                && let Some(name) = doc.institution.as_ref().filter(|s| !s.trim().is_empty())
            {
                let year = if cfg.institution_topic_by_year {
                    doc.year
                } else {
                    None
                };
                affiliations.credit(name, |org, credit| {
                    relations.entry((org, id, year)).or_default().add(credit);
                });
            }
        }
        tables.institution_topic_cooccurrence = relations
            .into_iter()
            .filter(|(_, count)| count.documents >= cfg.institution_topic_min_count)
            .map(|((institution, id, year), count)| InstitutionTopic {
                institution,
                topic_id: id,
                topic_label: labels[id].clone(),
                cooccurrence_count: count.documents,
                contribution: count.credit,
                counting: cfg.institution_topic_counting,
                representative_terms: terms[id].iter().take(3).cloned().collect(),
                year,
            })
            .collect();
        tables.topic_summary_table = totals
            .into_iter()
            .enumerate()
            .map(|(id, (count, total))| Topic {
                topic_id: id,
                topic_label: labels[id].clone(),
                topic_algorithm: groups.info.method,
                document_count: count,
                average_topic_score: decimal(total / count as f64, 1e6),
                diagnostics: None,
                top_terms: terms[id]
                    .iter()
                    .map(AsRef::as_ref)
                    .collect::<Vec<&str>>()
                    .join(" / "),
            })
            .collect();
        (groups.info, options.cluster_evaluation.then_some(data))
    }

    pub(super) fn group_terms(
        &self,
        options: &Options,
        selected: Option<&[bool]>,
        tables: &mut Tables,
    ) -> ClusterInfo {
        let (k, limit) = options
            .branches
            .as_ref()
            .map_or((options.cluster_k, None), |axes| {
                (axes.keyword_cluster_k, options.feature_term_count)
            });
        let cfg = &options.tuning;
        let data = self.vectors(
            true,
            limit.filter(|_| !self.ranks.is_empty()),
            selected,
            cfg.keyword_weight,
        );
        let groups = data.fit(k, cfg.keyword_iterations);
        let mut members = vec![Vec::new(); groups.centers.len()];
        for (i, &id) in groups.labels.iter().enumerate() {
            if let Some(id) = id {
                members[id].push(i);
            }
        }
        for (id, mut terms) in members.into_iter().enumerate() {
            terms.sort_unstable_by(|&i, &j| {
                groups.cosine[j]
                    .total_cmp(&groups.cosine[i])
                    .then_with(|| self.terms[i].cmp(self.terms[j]))
            });
            let selected = terms
                .iter()
                .take(cfg.keyword_label_terms)
                .map(|&i| Arc::from(self.terms[i]))
                .collect::<Vec<Arc<str>>>();
            let title = label(&selected, cfg.keyword_label_terms);
            tables
                .keyword_cluster_result
                .extend(
                    terms
                        .into_iter()
                        .enumerate()
                        .map(|(rank, i)| KeywordCluster {
                            term: self.terms[i].to_owned(),
                            cluster_id: id,
                            distance_to_centroid: decimal(1. - groups.cosine[i], 1e6),
                            is_label_term: rank < cfg.keyword_label_terms,
                            topic_label: title.clone(),
                        }),
                );
        }
        groups.info
    }
}

fn label(terms: &[Arc<str>], limit: usize) -> Arc<str> {
    terms
        .iter()
        .take(limit)
        .map(AsRef::as_ref)
        .collect::<Vec<&str>>()
        .join(" / ")
        .into()
}

impl Matrix<'_> {
    /// Reuse the published assignment, including any feature mask. No vector
    /// rebuild, projection, hidden document clustering or topic fit.
    pub(super) fn count_keyword_groups(
        &self,
        docs: &[Prepared],
        options: &Options,
        tables: &mut Tables,
    ) -> anyhow::Result<()> {
        let cfg = &options.tuning;
        let mut names = Affiliations::topics(cfg)?;
        let mut relations = IndexMap::<(Arc<str>, usize, Option<i64>), Contribution>::new();
        let mut groups = IndexMap::<usize, (Arc<str>, Vec<Arc<str>>)>::new();
        let index = tables
            .keyword_cluster_result
            .iter()
            .map(|member| {
                let (_, examples) = groups
                    .entry(member.cluster_id)
                    .or_insert_with(|| (member.topic_label.clone(), Vec::new()));
                if examples.len() < 3 {
                    examples.push(Arc::from(member.term.as_str()));
                }
                (member.term.as_str(), member.cluster_id)
            })
            .collect::<std::collections::HashMap<_, _>>();
        let columns = self
            .terms
            .iter()
            .map(|t| index.get(t).copied())
            .collect::<Vec<_>>();
        // Sparse document rows contain a term only once. Several terms may
        // be in one cluster, so stamp by document before distributing credit.
        let mut seen = vec![usize::MAX; groups.keys().max().map_or(0, |n| n + 1)];
        for (row, doc) in docs.iter().enumerate() {
            if row % 1024 == 0 {
                self.control.check()?;
            }
            let Some(raw) = doc.institution.as_ref().filter(|n| !n.trim().is_empty()) else {
                continue;
            };
            let year = cfg.institution_topic_by_year.then_some(doc.year).flatten();
            for &column in &self.indices[self.offsets[row]..self.offsets[row + 1]] {
                let Some(id) = columns[column] else { continue };
                if seen[id] == row {
                    continue;
                }
                seen[id] = row;
                names.credit(raw, |org, credit| {
                    relations.entry((org, id, year)).or_default().add(credit);
                });
            }
        }
        tables.institution_topic_cooccurrence = relations
            .into_iter()
            .filter(|(_, c)| c.documents >= cfg.institution_topic_min_count)
            .map(|((institution, topic_id, year), count)| {
                let (topic_label, representative_terms) = groups[&topic_id].clone();
                InstitutionTopic {
                    institution,
                    topic_id,
                    year,
                    topic_label,
                    representative_terms,
                    counting: cfg.institution_topic_counting,
                    cooccurrence_count: count.documents,
                    contribution: count.credit,
                }
            })
            .collect();
        Ok(())
    }
}
