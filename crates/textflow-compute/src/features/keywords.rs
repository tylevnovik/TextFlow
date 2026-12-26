//! Shared publication for TF-IDF and per-document keyword scores.
use super::{Matrix, candidate, decimal};
use crate::{InstitutionKeyword, Keyword, Options, Tables, prepare::Prepared};
use indexmap::IndexMap;
use std::{collections::HashSet, sync::Arc};

impl Matrix<'_> {
    pub(super) fn keywords(&self, docs: &[Prepared], options: &Options, tables: &mut Tables) {
        let names = self.terms.iter().map(|t| candidate(t)).collect::<Vec<_>>();
        let mut output = Publication::default();
        let mut ranked = Vec::new();
        let mut seen = HashSet::new();
        for (doc, range) in docs.iter().zip(self.offsets.windows(2)) {
            ranked.clear();
            seen.clear();
            ranked.extend((range[0]..range[1]).filter(|&p| self.values[p] > 0.));
            ranked.sort_unstable_by(|&i, &j| {
                self.values[j]
                    .total_cmp(&self.values[i])
                    .then_with(|| self.terms[self.indices[i]].cmp(self.terms[self.indices[j]]))
            });
            for &offset in &ranked {
                let Some(term) = &names[self.indices[offset]] else {
                    continue;
                };
                if !seen.insert(term) {
                    continue;
                }
                output.push(
                    doc,
                    options,
                    tables,
                    term,
                    decimal(self.values[offset], 1_000_000.),
                    seen.len(),
                );
                if seen.len() >= options.top_k_per_doc {
                    break;
                }
            }
        }

        output.finish(options, tables, false);
    }
}

type RelationKey = (Arc<str>, Arc<str>, Option<i64>);

#[derive(Default)]
pub(super) struct Publication {
    totals: IndexMap<Arc<str>, KeywordTotal>,
    relations: IndexMap<RelationKey, usize>,
}
impl Publication {
    pub(super) fn push(
        &mut self,
        doc: &Prepared,
        options: &Options,
        tables: &mut Tables,
        term: &Arc<str>,
        score: f64,
        rank: usize,
    ) {
        if options.keywords {
            tables.keyword_result.push(Keyword {
                scope: "doc",
                doc_id: Some(doc.id.clone()),
                keyword: term.clone(),
                score,
                rank,
            });
            let total = self.totals.entry(term.clone()).or_default();
            total.score += score;
            total.best = total.best.max(score);
            total.documents += 1;
        }
        if options.institution_keywords
            && let Some(name) = doc.institution.as_ref().filter(|s| !s.trim().is_empty())
        {
            *self
                .relations
                .entry((name.clone(), term.clone(), doc.year))
                .or_insert(0usize) += 1;
        }
    }
    pub(super) fn finish(self, options: &Options, tables: &mut Tables, first_seen: bool) {
        let Self {
            mut totals,
            relations,
        } = self;
        for total in totals.values_mut() {
            total.score =
                (total.score / total.documents as f64) * (1. + (total.documents as f64).ln_1p());
        }
        totals.sort_by(|ka, a, kb, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.documents.cmp(&a.documents))
                .then_with(|| b.best.total_cmp(&a.best))
                .then_with(|| {
                    if first_seen {
                        std::cmp::Ordering::Equal
                    } else {
                        ka.cmp(kb)
                    }
                })
        });
        tables.keyword_result.extend(
            totals
                .into_iter()
                .take(options.top_k_project)
                .enumerate()
                .map(|(i, (keyword, total))| Keyword {
                    scope: "project",
                    doc_id: None,
                    keyword,
                    score: decimal(total.score, 1_000_000.),
                    rank: i + 1,
                }),
        );
        tables.institution_keyword_cooccurrence = relations
            .into_iter()
            .map(|((institution, keyword, year), count)| InstitutionKeyword {
                institution,
                keyword,
                year,
                cooccurrence_count: count,
                score: decimal((count as f64).ln_1p(), 10_000.),
            })
            .collect();
    }
}

#[derive(Default)]
struct KeywordTotal {
    score: f64,
    documents: usize,
    best: f64,
}
