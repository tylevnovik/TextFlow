//! Compare the plotted and original feature spaces without changing the
//! document clustering. Candidate K fits and randomized starts are opt-in.
mod geometry;
mod scoring;
use crate::{
    AnalysisTuning, ClusterInfo, Options, RunControl, StageRun, Tables,
    features::spherical::{CenterRule, Vectors},
    stability::adjusted_rand,
    tuning::EvaluationSpace,
};
use anyhow::{Result, ensure};
use geometry::Point;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

fn six(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}
fn sample_size(n: usize, limit: usize) -> usize {
    if limit == 0 { n } else { n.min(limit) }
}
fn valid_partition(n: usize, groups: usize) -> bool {
    groups >= 2 && groups < n
}

/// Shared metrics for an already aligned partition. No model is fitted here.
/// Both sparse and dense sources provide normalized rows in the same space.
pub(crate) fn evaluate_membership(
    data: &Vectors,
    indices: &[usize],
    ids: &[&str],
    labels: &[usize],
    cfg: &AnalysisTuning,
) -> Result<Vec<Value>> {
    let points = indices
        .iter()
        .map(|&i| {
            let row = &data.rows[i];
            let norm = row.iter().map(|&(_, v)| v * v).sum::<f64>().sqrt();
            Point::Vector(row, norm)
        })
        .collect::<Vec<_>>();
    scoring::evaluate(
        &points,
        ids,
        labels,
        cfg,
        &data.control,
        cfg.cluster_breakdown,
    )
}

/// Compare each replicate to the supplied partition with the same rule
/// and requested K. Empty rows never contribute to either partition.
pub(crate) fn stability(
    summary: &mut Value,
    data: &Vectors,
    labels: &[usize],
    reference: &ClusterInfo,
    cfg: &AnalysisTuning,
) -> Result<Vec<Value>> {
    let mut diagnostics = Vec::new();
    let requested = reference.requested;
    summary["converged"] = json!(reference.converged);
    summary["iterations"] = json!(reference.iterations);
    if !valid_partition(labels.len(), reference.groups) {
        // Two equally trivial partitions agree perfectly by convention.
        // That is not evidence for a stable, usable clustering.
        summary["stability_runs"] = json!(0);
        if cfg.stability_runs > 0 {
            summary["stability_ari"] = Value::Null;
            summary["stability_min_ari"] = Value::Null;
        }
        return Ok(diagnostics);
    }
    let (mut minimum, mut sum) = (1f64, 0.);
    for run in 0..cfg.stability_runs {
        data.control.check()?;
        let seed = cfg.evaluation_seed.wrapping_add(run as u32);
        let rule = CenterRule::named(reference.method)
            .ok_or_else(|| anyhow::anyhow!("该分组方法未定义如何重启"))?;
        let fit = data.partition(requested, cfg.document_iterations, Some(seed), rule);
        data.control.check()?;
        let other = fit.labels.into_iter().flatten().collect::<Vec<_>>();
        ensure!(other.len() == labels.len(), "稳定性复算未覆盖相同的文档");
        let ari = adjusted_rand(labels, &other);
        minimum = minimum.min(ari);
        sum += ari;
        diagnostics.push(
            json!({"requested_k":requested,"seed":seed,"first_row":fit.initial.map(|i|i+1),"cluster_count":fit.info.groups,
            "converged":fit.info.converged,"iterations":fit.info.iterations,"ari":six(ari)}),
        );
    }
    summary["stability_runs"] = json!(diagnostics.len());
    if !diagnostics.is_empty() {
        summary["stability_ari"] = json!(six(sum / diagnostics.len() as f64));
        summary["stability_min_ari"] = json!(six(minimum));
        summary["evaluation_seed"] = json!(cfg.evaluation_seed);
    }
    Ok(diagnostics)
}

pub(crate) fn run(
    t: &mut Tables,
    ops: &mut BTreeMap<String, StageRun>,
    options: &Options,
    data: &Vectors,
    reference: &ClusterInfo,
    active_features: usize,
) -> Result<()> {
    let start = Instant::now();
    let cfg = &options.tuning;
    let control = &data.control;
    let docs = t
        .clustering_result
        .iter()
        .map(|d| d.doc_id.as_ref())
        .collect::<Vec<_>>();
    let labels = t
        .clustering_result
        .iter()
        .map(|d| d.cluster_id)
        .collect::<Vec<_>>();
    let n = docs.len();
    // group_documents iterates in original document order, excluding zero
    // rows. Never reconstruct the feature space from displayed labels.
    let points = match cfg.evaluation_space {
        EvaluationSpace::Projection => t
            .clustering_result
            .iter()
            .map(|d| Point::Plane(d.x, d.y))
            .collect::<Vec<_>>(),
        EvaluationSpace::Tfidf => data
            .rows
            .iter()
            .filter(|r| !r.is_empty())
            .map(|row| {
                let norm = row.iter().map(|&(_, v)| v * v).sum::<f64>().sqrt();
                Point::Vector(row, norm)
            })
            .collect::<Vec<_>>(),
    };
    let mut rows = scoring::evaluate(&points, &docs, &labels, cfg, control, cfg.cluster_breakdown)?;
    let mut trials = Vec::new();
    let candidates = cfg.candidate_ks()?;
    let dimensions = match cfg.evaluation_space {
        EvaluationSpace::Projection => 2,
        EvaluationSpace::Tfidf => active_features,
    };
    for row in &mut rows {
        row["requested_k"] = json!(options.cluster_k);
    }
    if let Some(total) = rows.first_mut() {
        trials = stability(total, data, &labels, reference, cfg)?;
        for &k in candidates.iter().filter(|&&k| k != options.cluster_k) {
            control.check()?;
            let fit = data.fit(k, cfg.document_iterations);
            control.check()?;
            let alternate = fit.labels.into_iter().flatten().collect::<Vec<_>>();
            let mut row = scoring::evaluate(&points, &docs, &alternate, cfg, control, false)?
                .pop()
                .expect("nonempty clustering");
            row["row_type"] = json!("candidate");
            row["requested_k"] = json!(k);
            trials.extend(stability(&mut row, data, &alternate, &fit.info, cfg)?);
            rows.push(row);
        }
    }
    for row in &mut rows {
        row["evaluation_space"] = json!(cfg.evaluation_space);
        row["evaluation_distance"] = json!(cfg.evaluation_distance);
        row["document_weight"] = json!(cfg.document_weight);
        row["evaluation_dimensions"] = json!(dimensions);
        if row["row_type"] != "cluster" && row["requested_k"] != row["cluster_count"] {
            row["evaluation_note"] = json!(format!(
                "请求 {} 组，实际只分出 {} 组。{}",
                row["requested_k"],
                row["cluster_count"],
                row["evaluation_note"].as_str().unwrap_or_default()
            ));
        }
    }
    let method = match cfg.evaluation_space {
        EvaluationSpace::Projection => "二维投影轮廓系数与 Davies–Bouldin 指数",
        EvaluationSpace::Tfidf => "原聚类向量轮廓系数与 Davies–Bouldin 指数",
    };
    let mut op = StageRun::elapsed(start, method, n, rows.len());
    let primary = rows.first().unwrap_or(&Value::Null);
    let samples = primary["sample_count"].as_u64().unwrap_or(0);
    let runs = primary["stability_runs"].as_u64().unwrap_or(0);
    let evaluated_ks = rows
        .iter()
        .filter(|row| row["row_type"] == "candidate")
        .map(|row| &row["requested_k"])
        .collect::<Vec<_>>();
    op.details = json!({
        "space":cfg.evaluation_space,
        "dimensions":if cfg.evaluation_space==EvaluationSpace::Projection {json!(["x","y"])} else {json!(dimensions)},
        "document_weight":cfg.document_weight,"active_features":active_features,"matrix_width":data.width,
        "metric":cfg.evaluation_distance, "sample_count":samples,"sampled_clusters":primary["sampled_clusters"],
        "silhouette_samples":samples,"requested_samples":cfg.silhouette_samples,
        "population":n,"excluded_empty":reference.zero_rows,
        "cluster_breakdown":cfg.cluster_breakdown,"pair_matrix":false,"requested_k":reference.requested,
        "cluster_count":reference.groups,"evaluation_note":primary["evaluation_note"],
        "db_defined":primary["davies_bouldin_score"].is_number(),
        "candidate_ks":candidates,"evaluated_ks":evaluated_ks,
        "stability_runs":runs,"requested_stability_runs":cfg.stability_runs,
        "stability_total_runs":trials.len(),"evaluation_seed":cfg.evaluation_seed,
        "stability_reference":"deterministic_richest_then_farthest","stability_trials":trials
    });
    if options.preview_stages {
        op.samples = rows.iter().take(5).cloned().collect();
    }
    ops.insert("cluster_evaluation".into(), op);
    t.extra.insert("cluster_evaluation_table", rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_two_group_scores_and_singletons() -> Result<()> {
        let p = [0., 2., 10., 12.].map(|x| Point::Plane(x, 0.));
        let evaluate = |n: usize| {
            scoring::evaluate(
                &p[..n],
                &["a", "b", "c", "d"][..n],
                &[2, 2, 7, 7][..n],
                &Default::default(),
                &Default::default(),
                true,
            )
        };
        let r = evaluate(4)?;
        assert_eq!(r[0]["silhouette_score"], six(1. - 1. / 11. - 1. / 9.));
        assert_eq!(r[0]["davies_bouldin_score"], 0.2);
        assert_eq!(r[1]["centroid_x"], 1.);
        assert_eq!(r[2]["cluster_id"], 7);
        assert!(evaluate(2)?[0]["silhouette_score"].is_null());
        assert_eq!(evaluate(3)?[0]["silhouette_score"], six((0.8 + 0.75) / 3.));
        assert_eq!(evaluate(3)?[1]["silhouette_score"], 0.775);
        assert_eq!(evaluate(3)?[2]["silhouette_score"], 0.);
        assert_eq!(r[1]["weakest_doc_id"], "b");
        assert_eq!(r[1]["nearest_cluster_id"], 7);
        assert_eq!(r[2]["db_component"], 0.2);
        assert!(r[2]["davies_bouldin_score"].is_null());
        assert!(evaluate(0)?.is_empty());
        Ok(())
    }

    #[test]
    fn identical_centers_are_undefined_even_if_both_groups_are_compact() -> Result<()> {
        for xy in [[1., 1., 1., 1.], [0., 2., 1., 1.]] {
            let points = xy.map(|x| Point::Plane(x, 0.));
            let rows = scoring::evaluate(
                &points,
                &["a", "b", "c", "d"],
                &[1, 1, 2, 2],
                &Default::default(),
                &Default::default(),
                true,
            )?;
            assert!(rows[0]["davies_bouldin_score"].is_null());
            assert!(rows[0]["silhouette_score"].is_number());
            assert!(
                rows[0]["evaluation_note"]
                    .as_str()
                    .unwrap()
                    .contains("重合")
            );
            assert!(rows[1]["db_component"].is_null());
            assert!(rows[2]["db_component"].is_null());
        }
        Ok(())
    }

    #[test]
    fn unobserved_cluster_is_unknown_and_ordered_ks_are_unique() -> Result<()> {
        let p = [0., 2., 10., 12.].map(|x| Point::Plane(x, 0.));
        let cfg = AnalysisTuning {
            silhouette_samples: 1,
            evaluation_k_values: "4,3-5，2".into(),
            ..Default::default()
        };
        assert_eq!(cfg.candidate_ks()?, [4, 3, 5, 2]);
        let r = scoring::evaluate(
            &p,
            &["a", "b", "c", "d"],
            &[2, 2, 7, 7],
            &cfg,
            &Default::default(),
            true,
        )?;
        assert_eq!(r[0]["sampled_clusters"], 1);
        assert!(
            r[0]["evaluation_note"]
                .as_str()
                .unwrap()
                .contains("只抽到 1/2 组")
        );
        assert_eq!(r[1]["sample_count"], 0);
        assert!(r[1]["silhouette_score"].is_null());
        assert_eq!(r[2]["sample_count"], 1);
        for invalid in ["0", "33", "abc", "5-2", "1-1000000000", ","] {
            assert!(
                AnalysisTuning {
                    evaluation_k_values: invalid.into(),
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        Ok(())
    }
}
