//! A document is counted once in each group that it supports. The
//! institution split, fractional credit and cell threshold come afterwards.
//! Keep those denominators independent of the presence of another model.
use crate::{
    AnalysisTuning, InstitutionTopic, Tables,
    institutions::{Affiliations, Contribution},
    prepare::Prepared,
};
use indexmap::IndexMap;
use serde_json::json;
use std::sync::Arc;

#[derive(Default)]
struct Coverage {
    documents: usize,
    credited: usize,
    cells: usize,
    filtered: usize,
    assigned_credit: f64,
    published_credit: f64,
}

pub(super) struct Groups<'a> {
    cfg: &'a AnalysisTuning,
    names: Affiliations,
    coverage: Vec<Coverage>,
    membership: Vec<u32>,
    cells: IndexMap<(Arc<str>, usize, Option<i64>), Contribution>,
}

impl<'a> Groups<'a> {
    pub(super) fn new(cfg: &'a AnalysisTuning, groups: usize, docs: usize) -> anyhow::Result<Self> {
        Ok(Self {
            cfg,
            names: Affiliations::topics(cfg)?,
            coverage: (0..groups).map(|_| Coverage::default()).collect(),
            membership: vec![0; docs],
            cells: IndexMap::new(),
        })
    }
    pub(super) fn add(&mut self, doc: &Prepared, index: usize, group: usize) {
        if let Some(mask) = self.membership.get_mut(index) {
            *mask |= 1u32 << group;
        }
        let counts = &mut self.coverage[group];
        counts.documents += 1;
        let Some(org) = doc.institution.as_ref().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let year = self
            .cfg
            .institution_topic_by_year
            .then_some(doc.year)
            .flatten();
        let mut credited = false;
        self.names.credit(org, |name, share| {
            self.cells
                .entry((name, group, year))
                .or_default()
                .add(share);
            credited = true;
        });
        counts.credited += usize::from(credited);
    }
    pub(super) fn publish(
        mut self,
        tables: &mut Tables,
        basis: &'static str,
        algorithm: &'static str,
        labels: impl IntoIterator<Item = (usize, Arc<str>, Vec<Arc<str>>)>,
    ) {
        let min = self.cfg.institution_topic_min_count;
        tables.group_membership = self.membership.into();
        let labels = labels
            .into_iter()
            .map(|(id, name, terms)| (id, (name, terms)))
            .collect::<std::collections::BTreeMap<_, _>>();
        tables.institution_topic_cooccurrence = self
            .cells
            .into_iter()
            .filter_map(|((institution, topic_id, year), n)| {
                let coverage = &mut self.coverage[topic_id];
                coverage.assigned_credit += n.credit;
                if n.documents < min {
                    coverage.filtered += 1;
                    return None;
                }
                coverage.cells += 1;
                coverage.published_credit += n.credit;
                let (topic_label, terms) = &labels[&topic_id];
                Some(InstitutionTopic {
                    institution,
                    topic_id,
                    year,
                    topic_label: topic_label.clone(),
                    representative_terms: terms.iter().take(3).cloned().collect(),
                    cooccurrence_count: n.documents,
                    contribution: n.credit,
                    counting: self.cfg.institution_topic_counting,
                })
            })
            .collect();
        let rows = labels.into_iter().map(|(id,(label,terms))|{
            let c=&self.coverage[id];
            json!({
                "topic_id":id, "topic_label":label, "basis":basis, "group_algorithm":algorithm,
                "document_count":c.documents, "with_institution":c.credited,
                "without_institution":c.documents-c.credited, "counting":self.cfg.institution_topic_counting,
                "by_year":self.cfg.institution_topic_by_year, "minimum_documents":min,
                "published_cells":c.cells, "excluded_cells":c.filtered,
                "total_credit":c.assigned_credit, "published_credit":c.published_credit,
                "top_terms":terms.iter().map(AsRef::as_ref).collect::<Vec<&str>>().join(" / ")
            })
        }).collect();
        tables.extra.insert("institution_group_summary", rows);
    }
}
