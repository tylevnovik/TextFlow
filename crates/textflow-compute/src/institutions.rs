//! One affiliation list per document, shared by keyword and topic projections.
//! Resolve complete names before de-duplication. The original metadata is never
//! mutated and document support remains an integer even for split credit.
use crate::{AnalysisTuning, tuning::InstitutionCounting};
use anyhow::{Context, Result, ensure};
use indexmap::IndexSet;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Contribution {
    pub documents: usize,
    pub credit: f64,
}
impl Contribution {
    pub fn add(&mut self, credit: f64) {
        self.documents += 1;
        self.credit += credit;
    }
}

pub(crate) struct Affiliations {
    mode: InstitutionCounting,
    delimiters: Vec<char>,
    names: HashMap<Arc<str>, Arc<str>>,
    cached: Option<Arc<str>>,
    unique: IndexSet<Arc<str>>,
}
impl Affiliations {
    pub fn keywords(t: &AnalysisTuning) -> Result<Self> {
        Self::new(
            t.institution_keyword_counting,
            &t.institution_keyword_delimiters,
            &t.institution_keyword_aliases,
        )
        .context("机构与关键词的机构拆分设置有误")
    }
    pub fn topics(t: &AnalysisTuning) -> Result<Self> {
        Self::new(
            t.institution_topic_counting,
            &t.institution_topic_delimiters,
            &t.institution_topic_aliases,
        )
        .context("机构与主题的机构拆分设置有误")
    }
    pub(crate) fn new(mode: InstitutionCounting, delimiters: &str, aliases: &str) -> Result<Self> {
        let mut names = HashMap::<Arc<str>, Arc<str>>::new();
        if mode != InstitutionCounting::Whole {
            ensure!(
                !delimiters.is_empty(),
                "请填写至少一个机构分隔符，或选择保留整格"
            );
            for (i, line) in aliases.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let (from, to) = line
                    .split_once('=')
                    .with_context(|| format!("机构别名第 {} 行请填写 别名=标准名", i + 1))?;
                let (from, to) = (from.trim(), to.trim());
                ensure!(
                    !from.is_empty() && !to.is_empty() && !to.contains('='),
                    "机构别名第 {} 行请填写 别名=标准名",
                    i + 1
                );
                ensure!(
                    !from.contains(|c| delimiters.contains(c)),
                    "机构别名第 {} 行含分隔符，无法按完整名称匹配",
                    i + 1
                );
                if let Some(previous) = names.insert(from.into(), to.into()) {
                    ensure!(previous.as_ref() == to, "机构别名“{from}”对应多个标准名");
                }
            }
            // Flatten chains once. Reject loops instead of silently assigning
            // different canonical names depending on document order.
            for key in names.keys().cloned().collect::<Vec<_>>() {
                let mut chain = HashSet::new();
                let mut target = key;
                while let Some(next) = names.get(&target) {
                    if next == &target {
                        break;
                    }
                    ensure!(chain.insert(target), "机构别名存在循环，请检查“{next}”");
                    target = next.clone();
                }
                for alias in chain {
                    names.insert(alias, target.clone());
                }
            }
        }
        Ok(Self {
            mode,
            delimiters: delimiters.chars().collect(),
            names,
            cached: None,
            unique: IndexSet::new(),
        })
    }

    pub fn credit(&mut self, source: &Arc<str>, mut add: impl FnMut(Arc<str>, f64)) {
        if self.mode == InstitutionCounting::Whole {
            if !source.trim().is_empty() {
                add(source.clone(), 1.);
            }
            return;
        }
        if self.cached.as_ref() != Some(source) {
            self.unique.clear();
            for name in source
                .split(&self.delimiters[..])
                .map(str::trim)
                .filter(|x| !x.is_empty())
            {
                self.unique
                    .insert(self.names.get(name).cloned().unwrap_or_else(|| name.into()));
                if self.mode == InstitutionCounting::First {
                    break;
                }
            }
            self.cached = Some(source.clone());
        }
        if self.unique.is_empty() {
            return;
        }
        let weight = if self.mode == InstitutionCounting::Fractional {
            1. / self.unique.len() as f64
        } else {
            1.
        };
        for name in &self.unique {
            add(name.clone(), weight);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze;
    use serde_json::json;

    #[test]
    fn fixed_term_memberships_count_docs_once_per_group_without_fitting_documents() -> Result<()> {
        let input = json!({"stage":"filtered","documents":[
           {"doc_id":"a","year":2025,"institution":"甲;乙","filtered_tokens":["solar","solar","battery","wind","water"]},
           {"doc_id":"b","year":2024,"institution":"丙","filtered_tokens":["wind","water"]},
           {"doc_id":"c","year":2025,"filtered_tokens":["solar","battery"]}
        ],"options":{"institution_topics":true,"keyword_clusters":true,"cluster_k":2,
            "institution_keyword_members":true,"tuning":{"institution_topic_counting":"fractional"}}});
        let run = analyze(serde_json::from_value(input.clone())?)?;
        let op = &run.operations["institution_topic_analysis"];
        assert_eq!(op.details["basis"], "keyword_members");
        assert_eq!(op.details["refitted"], false);
        assert!(
            run.tables.clustering_result.is_empty() && run.tables.topic_summary_table.is_empty()
        );
        let rows = &run.tables.institution_topic_cooccurrence;
        let terms = &run.tables.keyword_cluster_result;
        let groups = terms.iter().map(|m| m.cluster_id).collect::<HashSet<_>>();
        assert_eq!(groups.len(), 2);
        for name in ["甲", "乙"] {
            let coverage = rows
                .iter()
                .filter(|r| r.institution.as_ref() == name)
                .collect::<Vec<_>>();
            assert_eq!(coverage.len(), 2);
            for r in coverage {
                assert_eq!(
                    (r.year, r.cooccurrence_count, r.contribution),
                    (Some(2025), 1, 0.5)
                );
                assert!(
                    terms
                        .iter()
                        .any(|m| m.cluster_id == r.topic_id && m.topic_label == r.topic_label)
                );
            }
        }
        let mut conflict = input;
        conflict["options"]["institution_topic_k"] = json!(2);
        assert!(analyze(serde_json::from_value(conflict)?).is_err());
        Ok(())
    }

    #[test]
    fn names_resolve_before_credit_and_original_metadata_survives() -> Result<()> {
        for (counting, expected) in [
            ("whole", vec![(" 甲大; 甲大学 | 乙集团；甲大、  ", 1.)]),
            ("first", vec![("甲大学", 1.)]),
            ("full", vec![("甲大学", 1.), ("乙集团", 1.)]),
            ("fractional", vec![("甲大学", 0.5), ("乙集团", 0.5)]),
        ] {
            let input = json!({"stage":"filtered","documents":[
                {"doc_id":"a","year":2025,"institution":" 甲大; 甲大学 | 乙集团；甲大、  ","filtered_tokens":["solar","solar","battery"]},
                {"doc_id":"b","year":2025,"filtered_tokens":["wind","wind","battery"]}
            ],"options":{"keywords":true,"institution_keywords":true,"institution_topics":true,"keyword_clusters":true,"institution_topic_k":2,
                "tuning":{"institution_keyword_counting":counting,"institution_topic_counting":counting,
                    "institution_keyword_aliases":"甲大=甲校\n甲校=甲大学","institution_topic_aliases":"甲大=甲大学"}}});
            let run = analyze(serde_json::from_value(input)?)?;
            let credit = run
                .tables
                .institution_keyword_cooccurrence
                .iter()
                .filter(|r| r.keyword.as_ref() == "solar")
                .map(|r| {
                    assert_eq!(r.cooccurrence_count, 1);
                    (r.institution.as_ref(), r.contribution)
                })
                .collect::<Vec<_>>();
            assert_eq!(credit, expected);
            let topics = run
                .tables
                .institution_topic_cooccurrence
                .iter()
                .map(|r| (r.institution.as_ref(), r.contribution))
                .collect::<Vec<_>>();
            assert_eq!(topics, expected);
            assert_eq!(
                run.operations["institution_topic_analysis"].details["institution_topic_counting"],
                counting
            );
            assert_eq!(
                run.operations["keyword_extraction"].details["institution_keyword_counting"],
                counting
            );
        }
        Ok(())
    }

    #[test]
    fn ambiguous_aliases_are_actionable_errors() {
        for invalid in ["A=B\nB=A", "A=B\nA=C", "A=", "A", "A;B=C"] {
            assert!(Affiliations::new(InstitutionCounting::Full, ";", invalid).is_err());
        }
    }
}
