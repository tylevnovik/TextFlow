//! Shared publication for TF-IDF and per-document keyword scores.
use super::{Matrix, candidate, decimal};
use crate::institutions::{Affiliations, Contribution};
use crate::{
    InstitutionKeyword, Keyword, Options, Tables, prepare::Prepared, tuning::ProjectScoring,
};
use foldhash::{HashSet, HashSetExt, fast::RandomState};
use indexmap::IndexMap;
use std::sync::Arc;

type FIndexMap<K, V> = IndexMap<K, V, RandomState>;

impl Matrix<'_> {
    pub(super) fn keywords(&self, docs: &[Prepared], options: &Options, tables: &mut Tables) {
        let names = self
            .terms
            .iter()
            .map(|t| candidate(t).filter(|word| options.tuning.keep_keyword(word)))
            .collect::<Vec<_>>();
        let mut output = Publication::default();
        let mut ranked = Vec::new();
        let mut seen = HashSet::new();
        let cmp = |&i: &usize, &j: &usize| {
            self.values[j]
                .total_cmp(&self.values[i])
                .then_with(|| self.terms[self.indices[i]].cmp(self.terms[self.indices[j]]))
        };
        let top_k = options.top_k_per_doc;
        for (doc, range) in docs.iter().zip(self.offsets.windows(2)) {
            ranked.clear();
            seen.clear();
            ranked.extend((range[0]..range[1]).filter(|&p| self.values[p] > 0.));
            let target = top_k.saturating_mul(4).max(32);
            if target < ranked.len() {
                // Only sort the top slice unless filtering exhausts it.
                let mut offset = 0usize;
                let mut batch = target;
                while offset < ranked.len() && seen.len() < top_k {
                    let rest = &mut ranked[offset..];
                    let take = batch.min(rest.len());
                    if take < rest.len() {
                        rest.select_nth_unstable_by(take, cmp);
                    }
                    let head = &mut rest[..take];
                    head.sort_unstable_by(cmp);
                    for &pos in head.iter() {
                        let Some(term) = &names[self.indices[pos]] else {
                            continue;
                        };
                        if !seen.insert(term) {
                            continue;
                        }
                        output.push(
                            doc,
                            options,
                            tables,
                            (term, KeywordFields::BODY),
                            decimal(self.values[pos], 1_000_000.),
                            seen.len(),
                        );
                        if seen.len() >= top_k {
                            break;
                        }
                    }
                    offset += take;
                    batch = batch.saturating_mul(2);
                }
            } else {
                ranked.sort_unstable_by(cmp);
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
                        (term, KeywordFields::BODY),
                        decimal(self.values[offset], 1_000_000.),
                        seen.len(),
                    );
                    if seen.len() >= top_k {
                        break;
                    }
                }
            }
        }

        output.finish(options, tables, false);
    }
}

type RelationKey = (Arc<str>, Arc<str>, Option<i64>);

#[derive(Clone, Copy, Default)]
pub(super) struct KeywordFields(u8);

impl KeywordFields {
    pub const TITLE: Self = Self(1);
    pub const BODY: Self = Self(2);
    pub const KEYWORDS: Self = Self(4);

    pub fn include(&mut self, source: Self) {
        self.0 |= source.0;
    }

    fn label(self) -> &'static str {
        match self.0 {
            1 => "title",
            2 => "filtered_tokens",
            3 => "title+filtered_tokens",
            4 => "keyword_field",
            5 => "title+keyword_field",
            6 => "filtered_tokens+keyword_field",
            7 => "title+filtered_tokens+keyword_field",
            _ => unreachable!("every ranked keyword has a source"),
        }
    }
}

#[derive(Default)]
pub(super) struct Publication {
    totals: FIndexMap<Arc<str>, KeywordTotal>,
    relations: FIndexMap<RelationKey, Contribution>,
    affiliations: Option<Affiliations>,
    corpus_ranked: bool,
}
impl Publication {
    /// C-Value and NC-Value fit the complete corpus before applying the
    /// project cutoff. A term outside every document top-k can still win.
    pub(super) fn for_corpus(corpus_ranked: bool) -> Self {
        Self {
            corpus_ranked,
            ..Self::default()
        }
    }
    pub(super) fn push(
        &mut self,
        doc: &Prepared,
        options: &Options,
        tables: &mut Tables,
        (term, sources): (&Arc<str>, KeywordFields),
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
                source_fields: sources.label(),
                document_count: None,
            });
            if !self.corpus_ranked {
                let total = if let Some(existing) = self.totals.get_mut(term.as_ref()) {
                    existing
                } else {
                    self.totals.entry(term.clone()).or_default()
                };
                total.score += score;
                total.best = total.best.max(score);
                total.documents += 1;
                total.sources.include(sources);
            }
        }
        if options.institution_keywords
            && let Some(name) = &doc.institution
        {
            let affiliations = self.affiliations.get_or_insert_with(|| {
                Affiliations::keywords(&options.tuning).expect("validated affiliation settings")
            });
            let year = if options.tuning.institution_keyword_by_year {
                doc.year
            } else {
                None
            };
            affiliations.credit(name, |org, credit| {
                self.relations
                    .entry((org, term.clone(), year))
                    .or_default()
                    .add(credit);
            });
        }
    }
    pub(super) fn finish(self, options: &Options, tables: &mut Tables, first_seen: bool) {
        let Self {
            mut totals,
            relations,
            ..
        } = self;
        let cfg = &options.tuning;
        totals.retain(|_, total| total.documents >= cfg.project_min_docs);
        for total in totals.values_mut() {
            let documents = total.documents as f64;
            total.score = match cfg.project_scoring {
                ProjectScoring::Coverage => (total.score / documents) * (1. + documents.ln_1p()),
                ProjectScoring::Mean => total.score / documents,
                ProjectScoring::Maximum => total.best,
                ProjectScoring::Documents => documents,
            };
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
                    source_fields: total.sources.label(),
                    document_count: Some(total.documents),
                }),
        );
        tables.institution_keyword_cooccurrence = relations
            .into_iter()
            .filter(|(_, count)| count.documents >= cfg.institution_keyword_min_count)
            .map(|((institution, keyword, year), count)| InstitutionKeyword {
                institution,
                keyword,
                year,
                cooccurrence_count: count.documents,
                contribution: count.credit,
                counting: cfg.institution_keyword_counting,
                score: decimal(count.credit.ln_1p(), 10_000.),
            })
            .collect();
    }
}

impl ProjectScoring {
    pub(crate) fn audit_name(self) -> &'static str {
        match self {
            Self::Coverage => "document_mean_times_log_coverage",
            Self::Mean => "mean",
            Self::Maximum => "maximum",
            Self::Documents => "documents",
        }
    }
}

#[derive(Default)]
struct KeywordTotal {
    score: f64,
    documents: usize,
    best: f64,
    sources: KeywordFields,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze, exchange};
    use anyhow::Result;
    use serde_json::json;

    #[test]
    fn project_scores_use_document_hits_and_institution_years_are_independent() -> Result<()> {
        let input = json!({
            "stage":"filtered",
            "documents":[
                {"doc_id":"a","year":2024,"institution":"实验室","filtered_tokens":["reactor","reactor","alpha"]},
                {"doc_id":"b","year":2025,"institution":"实验室","filtered_tokens":["reactor","battery","battery","battery"]}
            ],
            "options":{"keywords":true,"institution_keywords":true,"top_k_project":1,
                "tuning":{"project_min_docs":2,"institution_keyword_by_year":false,"institution_keyword_min_count":2}}
        });
        for scoring in ["coverage", "mean", "maximum", "documents"] {
            let mut query = input.clone();
            query["options"]["tuning"]["project_scoring"] = json!(scoring);
            let report = analyze(serde_json::from_value(query)?)?;
            let rows = &report.tables.keyword_result;
            assert_eq!(rows.len(), 5);
            let mut scores = rows
                .iter()
                .filter(|row| row.scope == "doc" && &*row.keyword == "reactor")
                .map(|row| row.score);
            let (a, b) = (scores.next().unwrap(), scores.next().unwrap());
            assert_ne!(a, b);
            let expected = match scoring {
                "coverage" => (a + b) / 2. * (1. + 2f64.ln_1p()),
                "mean" => (a + b) / 2.,
                "maximum" => a.max(b),
                _ => 2.,
            };
            assert_eq!(rows[4].scope, "project");
            assert_eq!(&*rows[4].keyword, "reactor");
            assert_eq!(rows[4].score, decimal(expected, 1_000_000.));
            let relations = &report.tables.institution_keyword_cooccurrence;
            assert_eq!(relations.len(), 1);
            assert_eq!(&*relations[0].keyword, "reactor");
            assert_eq!(relations[0].cooccurrence_count, 2);
            assert_eq!(relations[0].year, None);
            let audit = &report.operations["keyword_extraction"].details;
            assert_eq!(audit["institution_keyword_by_year"], false);
            assert_eq!(audit["project_min_docs"], 2);
            assert_eq!(
                audit["project_scoring"],
                report.options.tuning.project_scoring.audit_name()
            );
        }
        let mut by_year = input;
        by_year["options"]["tuning"]["institution_keyword_by_year"] = json!(true);
        let report = analyze(serde_json::from_value(by_year)?)?;
        assert!(report.tables.institution_keyword_cooccurrence.is_empty());
        let note = exchange::analysis_report(&report, "结果")?.notes.join(" ");
        assert!(note.contains("机构关键词分年统计") && note.contains("至少关联 2 篇文档"));
        Ok(())
    }

    #[test]
    fn minimum_length_precedes_document_and_project_cutoffs_for_all_rankers() -> Result<()> {
        for method in [
            "tfidf",
            "yake",
            "rake",
            "textrank",
            "positionrank",
            "topicrank",
            "multipartiterank",
            "c_value",
            "nc_value",
        ] {
            let mut input = json!({
                "stage":"filtered",
                "documents":[{"doc_id":"x","filtered_tokens":["稀土","。","稀土","。","稀土","。","晶体管结构"]}],
                "options":{"keywords":true,"keyword_method":method,"top_k_per_doc":1,"top_k_project":1,
                    "tuning":{"keyword_min_chars":4}}
            });
            let report = analyze(serde_json::from_value(input.clone())?)?;
            let rows = &report.tables.keyword_result;
            assert_eq!(rows.len(), 2, "{method}");
            assert!(
                rows.iter()
                    .all(|row| &*row.keyword == "晶体管结构" && row.rank == 1),
                "{method}"
            );
            assert_eq!(
                report.operations["keyword_extraction"].details["keyword_min_chars"],
                4
            );
            input["options"]["tuning"]["keyword_min_chars"] = json!(8);
            let report = analyze(serde_json::from_value(input)?)?;
            assert!(report.tables.keyword_result.is_empty(), "{method}");
        }
        Ok(())
    }
}
