//! Cluster diagnostics use the two plotted coordinates, as in the original
//! analysis. Never materialize the n by n distance matrix. Independent rows
//! may be scored in parallel; add results in document order.
use crate::{AnalysisTuning, StageRun, Tables, tuning::EvaluationDistance};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
use textflow_kernels::runtime;

#[derive(Clone, Copy, Default)]
struct Point(f64, f64);
impl Point {
    fn distance(self, other: Self, metric: EvaluationDistance) -> f64 {
        let (x, y) = (self.0 - other.0, self.1 - other.1);
        match metric {
            EvaluationDistance::Euclidean => (x * x + y * y).sqrt(),
            EvaluationDistance::Manhattan => x.abs() + y.abs(),
        }
    }
}

#[derive(Default)]
struct Center {
    count: usize,
    mean: Point,
    spread: f64,
}

fn six(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}

#[cfg(test)]
fn evaluate(points: &[(usize, Point)]) -> Vec<Value> {
    evaluate_with(points, &Default::default(), &Default::default())
}

fn evaluate_with(
    points: &[(usize, Point)],
    control: &crate::RunControl,
    cfg: &AnalysisTuning,
) -> Vec<Value> {
    if points.is_empty() {
        return vec![];
    }
    let mut groups = BTreeMap::<usize, Center>::new();
    for &(id, p) in points {
        let center = groups.entry(id).or_default();
        center.count += 1;
        center.mean.0 += p.0;
        center.mean.1 += p.1;
    }
    for c in groups.values_mut() {
        c.mean.0 /= c.count as f64;
        c.mean.1 /= c.count as f64;
    }
    let labels = groups
        .keys()
        .copied()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect::<BTreeMap<_, _>>();
    let mut centers = groups.into_values().collect::<Vec<_>>();
    let rows = points
        .iter()
        .map(|&(id, p)| {
            let k = labels[&id];
            let c = &mut centers[k];
            c.spread += p.distance(c.mean, cfg.evaluation_distance) / c.count as f64;
            (k, p)
        })
        .collect::<Vec<_>>();
    let (n, k) = (rows.len(), centers.len());
    let mut silhouette = 0.;
    let mut davies = 0.;
    if k >= 2 && n > k {
        let score = |&(own, p): &(usize, Point)| {
            if control.should_abort_work() {
                return 0.;
            }
            if centers[own].count <= 1 {
                return 0.;
            }
            let mut distances = [0.; 32]; // validated upper bound of the clustering operator
            for &(j, q) in &rows {
                distances[j] += p.distance(q, cfg.evaluation_distance);
            }
            let a = distances[own] / (centers[own].count - 1) as f64;
            let b = centers
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != own)
                .map(|(i, c)| distances[i] / c.count as f64)
                .fold(f64::INFINITY, f64::min);
            if a.max(b) == 0. {
                0.
            } else {
                (b - a) / a.max(b)
            }
        };
        let samples = sample_size(n, cfg.silhouette_samples);
        let at = |i: usize| {
            score(&rows[((2 * i as u128 + 1) * n as u128 / (2 * samples as u128)) as usize])
        };
        silhouette = if n >= 384 && runtime::threads() > 1 {
            runtime::install(|| (0..samples).into_par_iter().map(at).collect::<Vec<_>>())
                .into_iter()
                .sum::<f64>()
        } else {
            (0..samples).map(at).sum::<f64>()
        } / samples as f64;
        if centers.iter().any(|a| a.spread > 1e-8) {
            for a in &centers {
                let worst = centers
                    .iter()
                    .map(|b| {
                        let distance = a.mean.distance(b.mean, cfg.evaluation_distance);
                        if distance == 0. {
                            0.
                        } else {
                            (a.spread + b.spread) / distance
                        }
                    })
                    .fold(0., f64::max);
                davies += worst / k as f64;
            }
        }
    }
    let mut rows = vec![
        json!({"row_type":"overall","cluster_id":null,"cluster_count":k,"cluster_size":n,
        "silhouette_score":six(silhouette),"davies_bouldin_score":six(davies)}),
    ];
    if !cfg.cluster_breakdown {
        return rows;
    }
    for (id, i) in labels {
        let c = &centers[i];
        rows.push(json!({"row_type":"cluster","cluster_id":id,"cluster_size":c.count,"cluster_share":six(c.count as f64/n as f64),
            "centroid_x":six(c.mean.0),"centroid_y":six(c.mean.1),
            "silhouette_score":six(silhouette),"davies_bouldin_score":six(davies)}));
    }
    rows
}

fn sample_size(n: usize, limit: usize) -> usize {
    if limit == 0 { n } else { n.min(limit) }
}
pub(crate) fn run(
    t: &mut Tables,
    ops: &mut BTreeMap<String, StageRun>,
    preview: bool,
    cfg: &AnalysisTuning,
    control: &crate::RunControl,
) {
    let start = Instant::now();
    let points = t
        .clustering_result
        .iter()
        .map(|r| (r.cluster_id, Point(r.x, r.y)))
        .collect::<Vec<_>>();
    let rows = evaluate_with(&points, control, cfg);
    let mut op = StageRun::elapsed(
        start,
        "二维轮廓系数与 Davies–Bouldin 指数",
        points.len(),
        rows.len(),
    );
    op.details = json!({"dimensions":["x","y"],"metric":cfg.evaluation_distance, "silhouette_samples":sample_size(points.len(),cfg.silhouette_samples), "cluster_breakdown":cfg.cluster_breakdown,"pair_matrix":false});
    if preview {
        op.samples = rows.iter().take(5).cloned().collect();
    }
    ops.insert("cluster_evaluation".into(), op);
    t.extra.insert("cluster_evaluation_table", rows);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_two_group_scores_and_singletons() {
        let points = [
            (2, Point(0., 0.)),
            (2, Point(2., 0.)),
            (7, Point(10., 0.)),
            (7, Point(12., 0.)),
        ];
        let r = evaluate(&points);
        assert_eq!(r[0]["silhouette_score"], six(1. - 1. / 11. - 1. / 9.));
        assert_eq!(r[0]["davies_bouldin_score"], 0.2);
        assert_eq!(r[1]["centroid_x"], 1.);
        assert_eq!(r[2]["cluster_id"], 7);
        assert_eq!(evaluate(&points[..2])[0]["silhouette_score"], 0.);
        assert_eq!(
            evaluate(&points[..3])[0]["silhouette_score"],
            six((0.8 + 0.75) / 3.)
        );
        assert!(evaluate(&[]).is_empty());
    }
}
