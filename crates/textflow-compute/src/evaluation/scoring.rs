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
    let mut spread = vec![0.; k];
    for (i, (&label, &p)) in group.iter().zip(points).enumerate() {
        if i % 512 == 0 {
            control.check()?;
        }
        let c = &centers[label];
        spread[label] += p.distance(c.point(), metric) / c.count as f64;
    }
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
        for (j, &q) in points.iter().enumerate() {
            if j % 1024 == 0 && control.should_abort_work() {
                return (own, result);
            }
            if i != j {
                totals[group[j]] += p.distance(q, metric);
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
