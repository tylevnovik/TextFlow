//! Topic outputs keep the vocabulary and document axes together. NMF and LDA
//! never attach labels from an unrelated clustering by numeric cluster ID.
mod lda;
mod nmf;
mod quality;
mod sparse;
pub(crate) use quality::validate_labels;
#[cfg(test)]
mod tests;

use super::Matrix;
use crate::institutions::{Affiliations, Contribution};
use crate::{
    AnalysisTuning, InstitutionTopic, Options, StageRun, Tables, Topic, prepare::Prepared,
};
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
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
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

/// Only effective fitting controls participate in model identity. Changing
/// the LDA budget, for example, cannot change an NMF fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Training {
    seed: u32,
    iterations: usize,
}

impl Training {
    fn new(algorithm: Algorithm, tuning: &AnalysisTuning) -> Self {
        Self {
            seed: tuning.topic_seed,
            iterations: match algorithm {
                Algorithm::Nmf => tuning.nmf_iterations,
                Algorithm::Lda => tuning.lda_iterations,
            },
        }
    }
}

struct Fit {
    w: Vec<f64>,
    h: Vec<f64>,
    k: usize,
    iterations: usize,
    converged: Option<bool>,
}
#[derive(Clone, Copy)]
struct Assignment {
    id: usize,
    score: f64,
    share: f64,
    second: Option<usize>,
    margin: Option<f64>,
}
struct Model {
    spec: TopicModel,
    training: Training,
    terms: Vec<Vec<(Arc<str>, f64)>>,
    labels: Vec<Arc<str>>,
    assignment: Vec<Option<Assignment>>,
    ranked: Vec<Vec<usize>>,
    details: serde_json::Value,
}
fn round(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}

impl Model {
    fn fit(
        matrix: &Matrix<'_>,
        spec: TopicModel,
        training: Training,
        selected: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let (x, terms) = Csr::project(matrix, selected);
        Self::fit_csr(&x, &terms, spec, training, &matrix.control)
    }
    fn fit_csr(
        x: &Csr,
        terms: &[&str],
        spec: TopicModel,
        training: Training,
        control: &crate::RunControl,
    ) -> Result<Self> {
        let k = spec.topic_model_k.min(x.len()).min(x.width);
        let mut model = Model {
            spec,
            training,
            terms: vec![],
            labels: vec![],
            ranked: vec![],
            assignment: vec![None; x.len()],
            details: json!({
                "groups":k,"features":x.width,"requested":spec.topic_model_k,
                "seed":training.seed,"iteration_limit":training.iterations,
                "iterations":0,"matrix":"tfidf","algorithm":spec.topic_algorithm.name()
            }),
        };
        if k == 0 || x.values.is_empty() {
            return Ok(model);
        }
        ensure!(
            k.saturating_mul(x.width.saturating_add(x.len())) <= 16_777_216,
            "主题矩阵过大，请降低主题数量或减少语料范围"
        );
        let fit = match spec.topic_algorithm {
            Algorithm::Nmf => nmf::fit(x, k, training, control)?,
            Algorithm::Lda => lda::fit(x, k, training, control)?,
        };
        ensure!(
            fit.w
                .iter()
                .chain(&fit.h)
                .all(|v| v.is_finite() && *v >= 0.),
            "主题模型出现异常权重"
        );
        model.details["iterations"] = fit.iterations.into();
        model.details["converged"] = json!(fit.converged);
        // Single row-major pass over H to gather per-topic non-negligible entries.
        let mut by_topic = vec![Vec::<(usize, f64)>::new(); fit.k];
        for (term_idx, row) in fit.h.chunks_exact(fit.k).enumerate() {
            for (t, &score) in row.iter().enumerate() {
                if score > 1e-12 {
                    by_topic[t].push((term_idx, score));
                }
            }
        }
        for (t, mut scores) in by_topic.into_iter().enumerate() {
            let order = |a: &(usize, f64), b: &(usize, f64)| {
                b.1.total_cmp(&a.1).then_with(|| terms[a.0].cmp(terms[b.0]))
            };
            let limit = spec.top_terms_per_topic.max(3);
            if limit < scores.len() {
                scores.select_nth_unstable_by(limit, order);
                scores.truncate(limit);
            }
            scores.sort_unstable_by(order);
            // Keep the original column IDs. A displayed space may stand for a
            // protected phrase separator, and cannot identify a matrix column.
            model
                .ranked
                .push(scores.iter().take(32).map(|&(i, _)| i).collect());
            let top = scores
                .into_iter()
                .map(|(i, weight)| {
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
                let sum = slots.iter().sum::<f64>();
                let second = (0..k)
                    .filter(|&i| i != best && !model.terms[i].is_empty())
                    .max_by(|&i, &j| slots[i].total_cmp(&slots[j]).then_with(|| j.cmp(&i)));
                *row = Some(Assignment {
                    id: best,
                    score: slots[best],
                    share: slots[best] / sum,
                    second,
                    margin: second.map(|i| (slots[best] - slots[i]) / sum),
                })
            }
        }
        Ok(model)
    }
    fn summary(&self) -> Vec<Topic> {
        let mut counts = vec![(0usize, 0.); self.labels.len()];
        for row in self.assignment.iter().flatten() {
            counts[row.id].0 += 1;
            counts[row.id].1 += row.score;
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
                diagnostics: None,
                top_terms: self.terms[t]
                    .iter()
                    .take(self.spec.top_terms_per_topic)
                    .map(|(s, _)| s.as_ref())
                    .collect::<Vec<_>>()
                    .join(" / "),
            })
            .collect()
    }
    fn institutions(
        &self,
        docs: &[Prepared],
        cfg: &AnalysisTuning,
        mut affiliations: Affiliations,
    ) -> Vec<InstitutionTopic> {
        let mut totals = IndexMap::<(Arc<str>, usize, Option<i64>), Contribution>::new();
        for (doc, &assignment) in docs.iter().zip(&self.assignment) {
            if let (Some(org), Some(Assignment { id, .. })) = (&doc.institution, assignment)
                && !org.trim().is_empty()
            {
                let year = if cfg.institution_topic_by_year {
                    doc.year
                } else {
                    None
                };
                affiliations.credit(org, |name, credit| {
                    totals.entry((name, id, year)).or_default().add(credit);
                });
            }
        }
        totals
            .into_iter()
            .filter(|(_, count)| count.documents >= cfg.institution_topic_min_count)
            .map(|((institution, id, year), n)| InstitutionTopic {
                institution,
                topic_id: id,
                topic_label: self.labels[id].clone(),
                cooccurrence_count: n.documents,
                contribution: n.credit,
                counting: cfg.institution_topic_counting,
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
        let training = Training::new(spec.topic_algorithm, &options.tuning);
        let model =
            Model::fit(matrix, spec, training, None).map_err(super::at("topic_modeling"))?;
        let quality = model
            .publish(matrix, docs, &options.tuning, t)
            .map_err(super::at("topic_modeling"))?;
        let mut info = StageRun::elapsed(
            start,
            spec.topic_algorithm.method(),
            docs.len(),
            model.labels.len(),
        );
        info.details = model.details.clone();
        info.details["topic_quality"] = quality;
        ops.insert("topic_modeling".into(), info);
        fitted = Some(model);
    }
    if options.institution_topics
        && let Some(k) = options.institution_topic_k
    {
        let start = Instant::now();
        // An early token input is an independent full-vocabulary branch.
        // Never use an unrelated keyword table just because it is present
        // in this pass. An empty connected table still means zero terms.
        let from_tokens = options.institution_topic_from_tokens();
        let selected = (!from_tokens).then(|| {
            t.keyword_cluster_result
                .iter()
                .map(|row| row.term.as_str())
                .collect::<HashSet<_>>()
        });
        // This node has its own algorithm and k, but does not inherit the
        // neighbouring topic node's seed or iteration budget. Keep the matrix
        // identical whether that sibling was requested or not: projecting
        // all terms through Some(...) would normalize them a second time.
        let spec = TopicModel {
            topic_algorithm: options.tuning.institution_topic_algorithm,
            topic_model_k: k,
            ..Default::default()
        };
        let training = Training::new(spec.topic_algorithm, &AnalysisTuning::default());
        let full = selected.as_ref().is_none_or(|terms| {
            terms.len() == matrix.terms.len()
                && matrix.terms.iter().all(|&term| terms.contains(term))
        });
        let shared = full
            && fitted
                .as_ref()
                .is_some_and(|model| model.spec == spec && model.training == training);
        if !shared {
            fitted = Some(
                Model::fit(matrix, spec, training, selected.as_ref().filter(|_| !full))
                    .map_err(super::at("institution_topic_analysis"))?,
            );
        }
        let model = fitted.as_ref().unwrap();
        if options.topic_model.is_none() {
            t.topic_summary_table = model.summary();
        }
        let by_year = options.tuning.institution_topic_by_year;
        let min_count = options.tuning.institution_topic_min_count;
        t.institution_topic_cooccurrence = model.institutions(
            docs,
            &options.tuning,
            Affiliations::topics(&options.tuning)?,
        );
        let mut info = StageRun::elapsed(
            start,
            match (spec.topic_algorithm, by_year) {
                (Algorithm::Nmf, true) => "NMF · 机构与年份汇总",
                (Algorithm::Nmf, false) => "NMF · 机构跨年汇总",
                (Algorithm::Lda, true) => "LDA · 机构与年份汇总",
                (Algorithm::Lda, false) => "LDA · 机构跨年汇总",
            },
            docs.len(),
            t.institution_topic_cooccurrence.len(),
        );
        info.details = model.details.clone();
        info.details["input_port"] = if from_tokens {
            "token_corpus_in"
        } else {
            "keyword_cluster_table_in"
        }
        .into();
        info.details["reused"] = shared.into();
        info.details["full_vocabulary"] = full.into();
        info.details["institution_topic_counting"] =
            json!(options.tuning.institution_topic_counting);
        info.details["institution_topic_delimiters"] =
            json!(options.tuning.institution_topic_delimiters);
        info.details["institution_topic_aliases"] = json!(options.tuning.institution_topic_aliases);
        info.details["institution_topic_by_year"] = by_year.into();
        info.details["institution_topic_min_count"] = min_count.into();
        ops.insert("institution_topic_analysis".into(), info);
    }
    Ok(())
}
