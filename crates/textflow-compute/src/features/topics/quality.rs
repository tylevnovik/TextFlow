//! Diagnostics for a single NMF/LDA branch. The model can still be shared by
//! an institutional analysis; renaming and stability trials must not mutate it.
mod labels;
mod measure;
pub(crate) use labels::validate_labels;

use super::{AnalysisTuning, Assignment, Matrix, Model, Prepared, Tables, round};
use crate::TopicDiagnostics;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
struct Samples {
    representative: Option<(usize, Assignment)>,
    boundary: Option<(usize, f64)>,
    years: BTreeMap<Option<i64>, usize>,
}

impl Samples {
    fn record(&mut self, i: usize, row: Assignment, year: Option<i64>) {
        *self.years.entry(year).or_default() += 1;
        if self
            .representative
            .is_none_or(|(_, r)| (row.share, row.score) > (r.share, r.score))
        {
            self.representative = Some((i, row));
        }
        if let Some(margin) = row.margin
            && self.boundary.is_none_or(|(_, m)| margin <= m)
        {
            self.boundary = Some((i, margin));
        }
    }
    fn role(&self, index: usize) -> &'static str {
        match (
            self.representative.is_some_and(|(i, _)| index == i),
            self.boundary.is_some_and(|(i, _)| index == i),
        ) {
            (true, true) => "representative_boundary",
            (true, false) => "representative",
            (false, true) => "boundary",
            _ => "",
        }
    }

    fn counts(&self) -> String {
        self.years
            .iter()
            .map(|(y, n)| {
                format!(
                    "{}={n}",
                    y.map_or_else(|| "无年份".into(), |v| v.to_string())
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

impl Model {
    pub(super) fn publish(
        &self,
        matrix: &Matrix<'_>,
        docs: &[Prepared],
        cfg: &AnalysisTuning,
        t: &mut Tables,
    ) -> Result<Value> {
        let name = self.spec.topic_algorithm.name();
        let limit = self.spec.top_terms_per_topic.min(cfg.topic_quality_terms);
        let mut samples = self
            .labels
            .iter()
            .map(|_| Samples::default())
            .collect::<Vec<_>>();
        let mut annual = BTreeMap::new();
        for (i, (doc, assigned)) in docs.iter().zip(&self.assignment).enumerate() {
            if let Some(row) = *assigned {
                samples[row.id].record(i, row, doc.year);
                *annual.entry(doc.year).or_insert(0usize) += 1;
            }
        }
        let mut diagnostics = self
            .labels
            .iter()
            .enumerate()
            .map(|(id, label)| TopicDiagnostics {
                topic_term_count: self.ranked[id].len().min(limit),
                label_source: "automatic",
                original_topic_label: label.clone(),
                topic_year_counts: samples[id].counts(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let eligible = measure::coherence(matrix, self, &mut diagnostics)?;
        let labels = labels::apply(self, &cfg.topic_label_rules, &mut diagnostics)?;
        let trials = measure::stability(
            matrix,
            self,
            &mut diagnostics,
            limit,
            cfg.topic_stability_runs,
        )?;
        let mut terms = vec![];
        for (id, rows) in self.terms.iter().enumerate() {
            for (rank, (term, weight)) in
                rows.iter().take(self.spec.top_terms_per_topic).enumerate()
            {
                terms.push(json!({
                    "topic_id":id,"topic_label":labels.names[id],"term":term,
                    "weight":round(*weight),"rank":rank+1,"topic_algorithm":name,
                    "label_locked":diagnostics[id].label_locked, "in_topic_quality":rank<limit
                }));
            }
        }
        let mut documents = vec![];
        for (i, (doc, assigned)) in docs.iter().zip(&self.assignment).enumerate() {
            if i % 256 == 0 {
                matrix.control.check()?
            }
            let Some(row) = *assigned else { continue };
            let id = row.id;
            let n = samples[id].years[&doc.year];
            let all = annual[&doc.year];
            documents.push(json!({
                "doc_id":doc.id,"title":doc.title,"year":doc.year,"source":doc.source,"institution":doc.institution,
                "topic_id":id,"topic_label":labels.names[id],"topic_score":round(row.score),"topic_algorithm":name,
                "topic_score_share":round(row.share),"topic_margin":row.margin.map(round),
                "second_topic_id":row.second,"second_topic_label":row.second.map(|j|&labels.names[j]),
                "example_role":samples[id].role(i),"label_locked":diagnostics[id].label_locked,
                "topic_year_count":n, "year_assigned_documents":all,"topic_year_share":round(n as f64/all as f64)
            }));
        }
        let details = json!({
            "measure":"document_npmi","nonempty_documents":eligible,"assigned_documents":documents.len(),
            "reported_terms":self.spec.top_terms_per_topic,"quality_terms":limit,
            "topic_diversity":diagnostics.first().and_then(|d|d.topic_diversity),
            "stability_matching":"one_to_one_jaccard","requested_runs":cfg.topic_stability_runs,
            "completed_runs":trials.len(),"trials":trials,"unmatched_labels":labels.unmatched,
            "label_locks":diagnostics.iter().filter(|d|d.label_locked).count(),
            "renamed_labels":diagnostics.iter().filter(|d|d.label_source=="renamed").count()
        });
        t.extra.insert("topic_term_table", terms);
        t.extra.insert("document_topic_table", documents);
        let mut summary = self.summary();
        for (row, diagnosis) in summary.iter_mut().zip(diagnostics) {
            row.topic_label = labels.names[row.topic_id].clone();
            row.diagnostics = Some(diagnosis);
        }
        t.topic_summary_table = summary;
        Ok(details)
    }
}
