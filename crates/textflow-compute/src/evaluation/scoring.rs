use super::{AnalysisTuning, Point, RunControl, geometry, sample_size, six, valid_partition};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use textflow_kernels::runtime;

#[derive(Clone, Copy)]
struct Observation<'a> {
    id: &'a str,
    value: f64,
    near: Option<usize>,
}
#[derive(Default)]
struct Scores<'a> {
    n: usize,
    sum: f64,
    weakest: Option<Observation<'a>>,
}
impl<'a> Scores<'a> {
    fn add(&mut self, s: Observation<'a>) {
        self.n += 1;
        self.sum += s.value;
        if self.weakest.is_none_or(|v| s.value < v.value) {
            self.weakest = Some(s);
        }
    }
    fn write(&self, row: &mut Value) {
        row["sample_count"] = self.n.into();
        row["silhouette_score"] = json!((self.n > 0).then(|| six(self.sum / self.n as f64)));
        if let Some(w) = self.weakest {
            row["weakest_doc_id"] = json!(w.id);
            row["weakest_silhouette"] = json!(six(w.value));
            row["nearest_cluster_id"] = json!(w.near);
        }
    }
}

pub(super) fn evaluate(
    points: &[Point<'_>],
    docs: &[&str],
    assignments: &[usize],
    cfg: &AnalysisTuning,
    control: &RunControl,
    breakdown: bool,
) -> Result<Vec<Value>> {
    ensure!(
        points.len() == assignments.len() && docs.len() == points.len(),
        "聚类评估的向量与文档未一一对应"
    );
    if points.is_empty() {
        return Ok(Vec::new());
    }
    let mut sums = BTreeMap::<usize, geometry::Sum>::new();
    for (i, (&label, &p)) in assignments.iter().zip(points).enumerate() {
        if i % 1024 == 0 {
            control.check()?;
        }
        sums.entry(label).or_default().add(p);
    }
    let keys = sums.keys().copied().collect::<Vec<_>>();
    let centers = sums
        .into_values()
        .map(geometry::Sum::finish)
        .collect::<Vec<_>>();
    let (n, k) = (points.len(), centers.len());
    ensure!(k <= 32, "文档聚类最多支持 32 组");
    let group = assignments
        .iter()
        .map(|id| keys.binary_search(id).expect("existing group"))
        .collect::<Vec<_>>();
    let metric = cfg.evaluation_distance;
    let is_vector = matches!(points[0], Point::Vector(..));
    let max_dim = if is_vector {
        centers
            .iter()
            .filter_map(|c| c.row().last().map(|&(col, _)| col + 1))
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    let use_cosine_fast = is_vector
        && metric == crate::tuning::EvaluationDistance::Cosine
        && max_dim > 0
        && max_dim <= 262_144
        && points.iter().all(|p| match p {
            Point::Vector(_, norm) => (*norm - 1.0).abs() <= 1e-12,
            Point::Plane(..) => false,
        });
    let dense_centers: Vec<Vec<f64>> = if use_cosine_fast {
        centers
            .iter()
            .map(|c| {
                let mut d = vec![0.0f64; max_dim];
                for &(col, val) in c.row() {
                    d[col] = val;
                }
                d
            })
            .collect()
    } else {
        Vec::new()
    };
    let spread = if use_cosine_fast && n >= 512 && runtime::threads() > 1 {
        let partials: Vec<Vec<f64>> = runtime::install(|| {
            points
                .par_chunks(512)
                .zip(group.par_chunks(512))
                .map(|(p_chunk, g_chunk)| {
                    let mut acc = vec![0.0f64; k];
                    for (&p, &label) in p_chunk.iter().zip(g_chunk) {
                        let c = &centers[label];
                        let dist = if let Point::Vector(row, norm) = p {
                            let cn = c.norm();
                            if norm == 0. || cn == 0. {
                                if norm == cn { 0. } else { 1. }
                            } else {
                                let dc = &dense_centers[label];
                                let dot: f64 = row.iter().map(|&(col, v)| v * dc[col]).sum();
                                1. - (dot / (norm * cn)).clamp(-1., 1.)
                            }
                        } else {
                            p.distance(c.point(), metric)
                        };
                        acc[label] += dist / c.count as f64;
                    }
                    acc
                })
                .collect()
        });
        let mut s = vec![0.; k];
        for part in partials {
            for (dst, src) in s.iter_mut().zip(part) {
                *dst += src;
            }
        }
        s
    } else {
        let mut s = vec![0.; k];
        for (i, (&label, &p)) in group.iter().zip(points).enumerate() {
            if i % 512 == 0 {
                control.check()?;
            }
            let c = &centers[label];
            let dist = if use_cosine_fast && let Point::Vector(row, norm) = p {
                let cn = c.norm();
                if norm == 0. || cn == 0. {
                    if norm == cn { 0. } else { 1. }
                } else {
                    let dc = &dense_centers[label];
                    let dot: f64 = row.iter().map(|&(col, v)| v * dc[col]).sum();
                    1. - (dot / (norm * cn)).clamp(-1., 1.)
                }
            } else {
                p.distance(c.point(), metric)
            };
            s[label] += dist / c.count as f64;
        }
        s
    };
    // Scores need both within-group and between-group comparisons. Zero is
    // a legitimate DB score for compact, separated clusters. It must never
    // stand in for a missing comparison in a threshold gate.
    let valid = valid_partition(n, k);
    let mut db = vec![valid.then_some(0f64); k];
    if valid {
        for (i, a) in centers.iter().enumerate() {
            for (j, b) in centers.iter().enumerate().filter(|(j, _)| *j != i) {
                let len = a.point().distance(b.point(), metric);
                let width = spread[i] + spread[j];
                if len <= f64::EPSILON {
                    // Even 0/0 is undefined. Distinct clusters can coincide
                    // after projection, or point in the same direction.
                    db[i] = None;
                    break;
                } else if let Some(worst) = &mut db[i] {
                    *worst = worst.max(width / len);
                }
            }
        }
    }
    // Sample indices only once. Every score still uses all other eligible rows.
    // Keep each worker's scratch bounded by the number of clusters, not n.
    let samples = if valid {
        sample_size(n, cfg.silhouette_samples)
    } else {
        0
    };
    let score = |s: usize| {
        let i = ((2 * s as u128 + 1) * n as u128 / (2 * samples as u128)) as usize;
        let own = group[i];
        let mut result = Observation {
            id: docs[i],
            value: 0.,
            near: None,
        };
        if k < 2 || centers[own].count <= 1 || control.should_abort_work() {
            return (own, result);
        }
        let mut totals = [0.; 32];
        let p = points[i];
        if use_cosine_fast && let Point::Vector(row, _) = p {
            // For L2-normalized vectors: sum_{j in c} (1 - p·q_j) = |c| - p · (|c| * center_c)
            // Note: exclude self-dot (p·p = 1, so dist(p, p) = 0) which contributes 0 anyway.
            for (c_idx, c) in centers.iter().enumerate() {
                let dc = &dense_centers[c_idx];
                let dot: f64 = row.iter().map(|&(col, v)| v * dc[col]).sum();
                let count_f = c.count as f64;
                totals[c_idx] = (count_f * (1. - dot)).max(0.);
            }
        } else {
            for (j, &q) in points.iter().enumerate() {
                if j % 1024 == 0 && control.should_abort_work() {
                    return (own, result);
                }
                if i != j {
                    totals[group[j]] += p.distance(q, metric);
                }
            }
        }
        let a = totals[own] / (centers[own].count - 1) as f64;
        let (id, b) = centers
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != own)
            .map(|(j, c)| (j, totals[j] / c.count as f64))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("another cluster");
        result.near = Some(keys[id]);
        if a.max(b) > 0. {
            result.value = (b - a) / a.max(b);
        }
        (own, result)
    };
    let mut overall = Scores::default();
    let mut groups = (0..k).map(|_| Scores::default()).collect::<Vec<_>>();
    for start in (0..samples).step_by(2048) {
        control.check()?;
        let range = start..(start + 2048).min(samples);
        let block = if n >= 384 && range.len() > 1 && runtime::threads() > 1 {
            runtime::install(|| range.into_par_iter().map(score).collect::<Vec<_>>())
        } else {
            range.map(score).collect()
        };
        for (i, value) in block {
            overall.add(value);
            groups[i].add(value);
        }
    }
    control.check()?;
    let covered = groups.iter().filter(|g| g.n > 0).count();
    let mut note = if k == 1 {
        "只有一组，无法比较组间差异。轮廓系数、DB 和稳定性留空，请检查词项或增加不同文档".to_owned()
    } else if k == n {
        "所有组均为单篇，轮廓系数、DB 和稳定性留空。请减小 K 或增加文档".to_owned()
    } else if covered < k {
        format!("只抽到 {covered}/{k} 组，整体轮廓值可能偏倚。请增加抽样篇数或改为全量")
    } else if samples < n {
        "按输入顺序等距抽样，每篇样本与全体有效文档比较".to_owned()
    } else {
        "全体有效向量参与比较，单篇组轮廓系数按 0 计".to_owned()
    };
    let db_score = db
        .iter()
        .copied()
        .sum::<Option<f64>>()
        .map(|sum| six(sum / k as f64));
    if valid && db_score.is_none() {
        note.insert_str(0, "有组中心在所选距离下重合，DB 留空。");
    }
    let mut summary = json!({"row_type":"overall","cluster_id":null,"cluster_count":k,"cluster_size":n,
        "davies_bouldin_score":db_score,"sampled_clusters":covered,
        "evaluation_note":note});
    overall.write(&mut summary);
    let mut rows = vec![summary];
    if breakdown {
        for (i, &id) in keys.iter().enumerate() {
            let c = &centers[i];
            let mut row = json!({"row_type":"cluster","cluster_id":id,"cluster_count":k,"cluster_size":c.count,
                "cluster_share":six(c.count as f64/n as f64),"db_component":db[i].map(six),
                "within_cluster_spread":six(spread[i])});
            if let Point::Plane(x, y) = c.point() {
                row["centroid_x"] = six(x).into();
                row["centroid_y"] = six(y).into();
            }
            groups[i].write(&mut row);
            if !valid {
                row["evaluation_note"] = rows[0]["evaluation_note"].clone();
            } else if groups[i].n == 0 {
                row["evaluation_note"] = json!("这组未抽到样本，请调高抽样篇数或改为全量");
            } else if c.count == 1 {
                row["evaluation_note"] = json!("单篇组，轮廓系数按 0 计");
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cosine_fast_path_matches_bruteforce_and_is_deterministic() {
        let n = 600usize;
        let dim = 24usize;
        let owned: Vec<Vec<(usize, f64)>> = (0..n)
            .map(|i| {
                let c = i % 4;
                let mut v = vec![
                    (c * 6, 1.0 + ((i % 7) as f64) * 0.1),
                    (c * 6 + 1, 0.5 + ((i % 5) as f64) * 0.1),
                    ((c * 6 + 2) % dim, 0.25 + ((i % 3) as f64) * 0.05),
                ];
                v.sort_unstable_by_key(|&(col, _)| col);
                let norm = v.iter().map(|&(_, x)| x * x).sum::<f64>().sqrt();
                for (_, x) in &mut v {
                    *x /= norm;
                }
                v
            })
            .collect();
        let pts: Vec<Point<'_>> = owned.iter().map(|r| Point::Vector(r, 1.0)).collect();
        let ids: Vec<String> = (0..n).map(|i| format!("d{i}")).collect();
        let doc_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let labels: Vec<usize> = (0..n).map(|i| i % 4).collect();
        let cfg = AnalysisTuning {
            evaluation_distance: crate::tuning::EvaluationDistance::Cosine,
            silhouette_samples: 600,
            ..Default::default()
        };
        let r1 = runtime::with_threads(1, || {
            evaluate(&pts, &doc_refs, &labels, &cfg, &RunControl::default(), true)
        })
        .unwrap()
        .unwrap();
        let r6 = runtime::with_threads(6, || {
            evaluate(&pts, &doc_refs, &labels, &cfg, &RunControl::default(), true)
        })
        .unwrap()
        .unwrap();
        assert_eq!(r1, r6);
        let fast_sil = r1[0]["silhouette_score"].as_f64().unwrap();
        let fast_db = r1[0]["davies_bouldin_score"].as_f64().unwrap();
        // Verify against unnormalized norm-slightly-off fallback (forces brute force path).
        let eps = 1.0 + 1e-10;
        let pts_bf: Vec<Point<'_>> = owned.iter().map(|r| Point::Vector(r, eps)).collect();
        let r_bf = evaluate(
            &pts_bf,
            &doc_refs,
            &labels,
            &cfg,
            &RunControl::default(),
            true,
        )
        .unwrap();
        let bf_sil = r_bf[0]["silhouette_score"].as_f64().unwrap();
        let bf_db = r_bf[0]["davies_bouldin_score"].as_f64().unwrap();
        assert!(
            (fast_sil - bf_sil).abs() < 1e-5,
            "fast={fast_sil} bf={bf_sil}"
        );
        assert!((fast_db - bf_db).abs() < 1e-5, "fast={fast_db} bf={bf_db}");
    }
}
