//! Topic outputs keep the vocabulary and document axes together. NMF and LDA
//! never attach labels from an unrelated clustering by numeric cluster ID.
mod lda;
mod nmf;
mod sparse;

use super::Matrix;
use crate::{InstitutionTopic, Options, StageRun, Tables, Topic, prepare::Prepared};
use anyhow::{Result, ensure};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sparse::Csr;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    #[default]
    Nmf,
    Lda,
}
impl Algorithm {
    fn name(self) -> &'static str {
        match self {
            Self::Nmf => "nmf",
            Self::Lda => "lda",
        }
    }
    fn method(self) -> &'static str {
        match self {
            Self::Nmf => "稀疏 NMF · 非负坐标下降",
            Self::Lda => "稀疏 LDA · 批量变分推断",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TopicModel {
    pub topic_algorithm: Algorithm,
    pub topic_model_k: usize,
    pub top_terms_per_topic: usize,
}
impl Default for TopicModel {
    fn default() -> Self {
        Self {
            topic_algorithm: Algorithm::Nmf,
            topic_model_k: 4,
            top_terms_per_topic: 5,
        }
    }
}
impl TopicModel {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=32).contains(&self.topic_model_k),
            "主题数须在 1 至 32 之间"
        );
        ensure!(self.top_terms_per_topic > 0, "主题代表词数量必须为正数");
        Ok(())
    }
}

struct Fit {
    w: Vec<f64>,
    h: Vec<f64>,
    k: usize,
    iterations: usize,
    converged: Option<bool>,
}
struct Model {
    spec: TopicModel,
    terms: Vec<Vec<(Arc<str>, f64)>>,
    labels: Vec<Arc<str>>,
    assignment: Vec<Option<(usize, f64)>>,
    details: serde_json::Value,
}
fn round(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}

impl Model {
    fn fit(
        matrix: &Matrix<'_>,
        spec: TopicModel,
        selected: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let (x, terms) = Csr::project(matrix, selected);
        let k = spec.topic_model_k.min(x.len()).min(x.width);
        let mut model = Model {
            spec,
            terms: vec![],
            labels: vec![],
            assignment: vec![None; x.len()],
            details: json!({"groups":k,"features":x.width}),
        };
        if k == 0 || x.values.is_empty() {
            return Ok(model);
        }
        ensure!(
            k.saturating_mul(x.width.saturating_add(x.len())) <= 16_777_216,
            "主题矩阵过大，请降低主题数量或减少语料范围"
        );
        let fit = match spec.topic_algorithm {
            Algorithm::Nmf => nmf::fit(&x, k, &matrix.control)?,
            Algorithm::Lda => lda::fit(&x, k, &matrix.control)?,
        };
        ensure!(
            fit.w
                .iter()
                .chain(&fit.h)
                .all(|v| v.is_finite() && *v >= 0.),
            "主题模型出现异常权重"
        );
        model.details = json!({"groups":fit.k,"features":x.width,"iterations":fit.iterations,"converged":fit.converged,
            "seed":42,"matrix":"tfidf","algorithm":spec.topic_algorithm.name(),"requested":spec.topic_model_k});
        for t in 0..fit.k {
            let mut scores = fit
                .h
                .iter()
                .skip(t)
                .step_by(k)
                .enumerate()
                .filter(|&(_, s)| *s > 1e-12)
                .collect::<Vec<_>>();
            let order = |a: &(usize, &f64), b: &(usize, &f64)| {
                b.1.total_cmp(a.1).then_with(|| terms[a.0].cmp(terms[b.0]))
            };
            let limit = spec.top_terms_per_topic.max(3);
            if limit < scores.len() {
                scores.select_nth_unstable_by(limit, order);
                scores.truncate(limit);
            }
            scores.sort_unstable_by(order);
            let top = scores
                .into_iter()
                .map(|(i, &weight)| {
                    let name = terms[i]
                        .replace('_', " ")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    (Arc::<str>::from(name), weight)
                })
                .collect::<Vec<_>>();
            let label = top
                .iter()
                .take(3)
                .map(|(s, _)| s.as_ref())
                .collect::<Vec<_>>()
                .join(" / ");
            model.labels.push(
                if label.is_empty() {
                    format!("主题 {}", t + 1)
                } else {
                    label
                }
                .into(),
            );
            model.terms.push(top);
        }
        for (row, slots) in model.assignment.iter_mut().zip(fit.w.chunks_exact(k)) {
            let mut best = 0;
            for a in 1..k {
                if slots[a] > slots[best] {
                    best = a;
                }
            }
            if slots[best] > 0. && !model.terms[best].is_empty() {
                *row = Some((best, slots[best]))
            }
        }
        Ok(model)
    }
    fn summary(&self) -> Vec<Topic> {
        let mut counts = vec![(0usize, 0.); self.labels.len()];
        for &(t, v) in self.assignment.iter().flatten() {
            counts[t].0 += 1;
            counts[t].1 += v;
        }
        counts
            .into_iter()
            .enumerate()
            .map(|(t, (n, total))| Topic {
                topic_id: t,
                topic_label: self.labels[t].clone(),
                topic_algorithm: self.spec.topic_algorithm.name(),
                document_count: n,
                average_topic_score: round(total / n.max(1) as f64),
                top_terms: self.terms[t]
                    .iter()
                    .take(self.spec.top_terms_per_topic)
                    .map(|(s, _)| s.as_ref())
                    .collect::<Vec<_>>()
                    .join(" / "),
            })
            .collect()
    }
    fn publish(&self, docs: &[Prepared], t: &mut Tables) {
        let name = self.spec.topic_algorithm.name();
        let mut terms = vec![];
        for (id, rows) in self.terms.iter().enumerate() {
            for (rank, (term, weight)) in
                rows.iter().take(self.spec.top_terms_per_topic).enumerate()
            {
                terms.push(json!({"topic_id":id,"topic_label":self.labels[id],"term":term,"weight":round(*weight),"rank":rank+1,"topic_algorithm":name}));
            }
        }
        let documents=docs.iter().zip(&self.assignment).filter_map(|(d,assignment)|{
            let (id,score)=(*assignment)?;
            Some(json!({"doc_id":d.id,"title":d.title,"year":d.year,"source":d.source,"institution":d.institution,
             "topic_id":id,"topic_label":self.labels[id],"topic_score":round(score),"topic_algorithm":name}))
        }).collect();
        t.extra.insert("topic_term_table", terms);
        t.extra.insert("document_topic_table", documents);
        t.topic_summary_table = self.summary();
    }
    fn institutions(&self, docs: &[Prepared]) -> Vec<InstitutionTopic> {
        let mut totals = IndexMap::<(Arc<str>, usize, Option<i64>), usize>::new();
        for (doc, &assignment) in docs.iter().zip(&self.assignment) {
            if let (Some(org), Some((id, _))) = (&doc.institution, assignment)
                && !org.trim().is_empty()
            {
                *totals.entry((org.clone(), id, doc.year)).or_default() += 1;
            }
        }
        totals
            .into_iter()
            .map(|((institution, id, year), n)| InstitutionTopic {
                institution,
                topic_id: id,
                topic_label: self.labels[id].clone(),
                cooccurrence_count: n,
                year,
                representative_terms: self.terms[id]
                    .iter()
                    .take(3)
                    .map(|(s, _)| s.clone())
                    .collect(),
            })
            .collect()
    }
}

pub(super) fn analyze(
    matrix: &Matrix<'_>,
    docs: &[Prepared],
    options: &Options,
    t: &mut Tables,
    ops: &mut BTreeMap<String, StageRun>,
) -> Result<()> {
    let mut fitted = None;
    if let Some(spec) = options.topic_model {
        let start = Instant::now();
        let model = Model::fit(matrix, spec, None)?;
        model.publish(docs, t);
        let mut info = StageRun::elapsed(
            start,
            spec.topic_algorithm.method(),
            docs.len(),
            model.labels.len(),
        );
        info.details = model.details.clone();
        ops.insert("topic_modeling".into(), info);
        fitted = Some(model);
    }
    if options.institution_topics
        && let Some(k) = options.institution_topic_k
    {
        let start = Instant::now();
        let selected = t
            .keyword_cluster_result
            .iter()
            .map(|row| row.term.as_str())
            .collect::<HashSet<_>>();
        let shared = selected.len() == matrix.terms.len()
            && fitted.as_ref().is_some_and(|v| {
                v.spec.topic_algorithm == Algorithm::Nmf && v.spec.topic_model_k == k
            });
        if !shared {
            fitted = Some(Model::fit(
                matrix,
                TopicModel {
                    topic_model_k: k,
                    ..Default::default()
                },
                Some(&selected),
            )?);
        }
        let model = fitted.as_ref().unwrap();
        if options.topic_model.is_none() {
            t.topic_summary_table = model.summary();
        }
        t.institution_topic_cooccurrence = model.institutions(docs);
        let mut info = StageRun::elapsed(
            start,
            if shared {
                "复用同一 NMF 模型 · 机构与年份汇总"
            } else {
                "特征词子集 NMF · 机构与年份汇总"
            },
            docs.len(),
            t.institution_topic_cooccurrence.len(),
        );
        info.details = model.details.clone();
        info.details["reused"] = shared.into();
        ops.insert("institution_topic_analysis".into(), info);
    }
    Ok(())
}
