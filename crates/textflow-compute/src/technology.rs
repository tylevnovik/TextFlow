//! A reproducible indicator window uses a year pinned in the saved graph.
use crate::{StageRun, Tables, TermYear};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Technology {
    pub indicator_current_year: i64,
    #[serde(default)]
    pub use_graph_metrics: bool,
    #[serde(default)]
    pub classification: Option<Thresholds>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Thresholds {
    threshold_emerging_novelty: f64,
    threshold_emerging_growth: f64,
    threshold_disruptive: f64,
    threshold_core: f64,
    threshold_declining_growth: f64,
    threshold_declining_maturity: f64,
}
impl Default for Thresholds {
    fn default() -> Self {
        Self {
            threshold_emerging_novelty: 0.65,
            threshold_emerging_growth: 1.5,
            threshold_disruptive: 0.65,
            threshold_core: 0.65,
            threshold_declining_growth: 0.75,
            threshold_declining_maturity: 0.4,
        }
    }
}

#[derive(Default)]
struct Counts {
    first: i64,
    last: i64,
    tf: usize,
    df: usize,
    recent: usize,
    baseline: usize,
}
#[derive(Serialize)]
struct Scores<'a> {
    term: &'a str,
    first_year: i64,
    last_year: i64,
    total_tf: usize,
    total_df: usize,
    recent_tf: usize,
    baseline_tf: usize,
    growth_rate: f64,
    annualized_ratio: Option<f64>,
    novelty_score: f64,
    disruption_score: f64,
    maturity_score: f64,
    betweenness: Option<f64>,
    pagerank: Option<f64>,
    graph_status: &'static str,
    network_contribution: f64,
    reference_year: i64,
}
fn round(v: f64) -> f64 {
    (v * 1e4).round_ties_even() / 1e4
}
fn compute<'a>(
    year: i64,
    rows: &'a [TermYear],
    metrics: Option<&[Value]>,
    cfg: &crate::AnalysisTuning,
) -> Vec<Scores<'a>> {
    let graph = metrics
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            Some((
                r["term"].as_str()?,
                (r["betweenness"].as_f64()?, r["pagerank"].as_f64()?),
            ))
        })
        .collect::<HashMap<_, _>>();
    let mut terms = HashMap::<&str, Counts>::new();
    for row in rows {
        let record = terms.entry(&row.term).or_insert_with(|| Counts {
            first: row.year,
            last: row.year,
            ..Default::default()
        });
        record.first = record.first.min(row.year);
        record.last = record.last.max(row.year);
        record.tf += row.tf_in_year;
        record.df += row.df_in_year;
        if (year + 1 - cfg.recent_years..=year).contains(&row.year) {
            record.recent += row.tf_in_year;
        }
        if (year + 1 - cfg.recent_years - cfg.baseline_years..year + 1 - cfg.recent_years)
            .contains(&row.year)
        {
            record.baseline += row.tf_in_year;
        }
    }
    let mut scores = terms
        .into_iter()
        .map(|(term, data)| {
            let network = graph.get(term).copied();
            let (between, pr) = network.unwrap_or_default();
            let denominator = data.tf.max(1) as f64;
            let recent = data.recent as f64;
            let baseline = data.baseline as f64;
            let growth = (recent + 1.) / (baseline + 1.);
            let age = (data.last as f64 - data.first as f64 + 1.).max(1.);
            let recency = if data.first >= year - cfg.recent_years {
                1.
            } else {
                0.3
            };
            let novelty = recency / (1. + baseline / denominator) * (1. + recent / denominator);
            let bridge = (between * 5. + pr * 2.).min(1.);
            let disruption = (growth / (1. + growth)) * 0.7 + bridge * 0.3;
            let maturity = age / 10. * 0.4 + (baseline / denominator) * 0.6;
            Scores {
                term,
                first_year: data.first,
                last_year: data.last,
                total_tf: data.tf,
                total_df: data.df,
                recent_tf: data.recent,
                baseline_tf: data.baseline,
                growth_rate: round(growth),
                annualized_ratio: (data.baseline > 0).then(|| {
                    round(
                        (recent / cfg.recent_years as f64) / (baseline / cfg.baseline_years as f64),
                    )
                }),
                novelty_score: round(novelty.min(1.)),
                disruption_score: round(disruption.min(1.)),
                maturity_score: round(maturity.min(1.)),
                betweenness: network.map(|v| v.0),
                pagerank: network.map(|v| v.1),
                graph_status: if metrics.is_none() {
                    "未接入"
                } else if network.is_none() {
                    "未匹配"
                } else {
                    "有观测"
                },
                network_contribution: round(bridge * 0.3),
                reference_year: year,
            }
        })
        .collect::<Vec<_>>();
    scores.sort_unstable_by(|a, b| {
        b.novelty_score
            .total_cmp(&a.novelty_score)
            .then_with(|| b.disruption_score.total_cmp(&a.disruption_score))
            .then_with(|| a.term.cmp(b.term))
    });
    scores
}
impl Thresholds {
    fn label(&self, row: &Scores<'_>) -> Value {
        let (n, g, d, m) = (
            row.novelty_score,
            row.growth_rate,
            row.disruption_score,
            row.maturity_score,
        );
        let (novelty, growth, disruption, core, slow, mature) = (
            self.threshold_emerging_novelty,
            self.threshold_emerging_growth,
            self.threshold_disruptive,
            self.threshold_core,
            self.threshold_declining_growth,
            self.threshold_declining_maturity,
        );
        let (class, reason, confidence) = if n >= novelty && g >= growth {
            (
                "emerging",
                format!("新颖度 {n} >= {novelty} 且总量增长倍数 {g} >= {growth}。"),
                0.5 * n / novelty + 0.5 * g / growth,
            )
        } else if d >= disruption {
            (
                "disruptive",
                format!("颠覆度 {d} >= {disruption}。"),
                d / disruption,
            )
        } else if m >= core {
            ("core", format!("成熟度 {m} >= {core}。"), m / core)
        } else if g <= slow && m >= mature {
            (
                "declining",
                format!("总量增长倍数 {g} <= {slow} 且成熟度 {m} >= {mature}。"),
                slow / g.max(0.01) * 0.5 + (m / mature) * 0.5,
            )
        } else {
            (
                "monitor",
                "指标处于中间区间，建议持续观察。".to_string(),
                0.5,
            )
        };
        json!({"term":row.term,"technology_class":class,"confidence":round(confidence.min(1.)),"primary_reason":reason,
            "novelty_score":n,"growth_rate":g,"disruption_score":d,"maturity_score":m})
    }
}
impl Technology {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=9999).contains(&self.indicator_current_year),
            "技术指标年份无效"
        );
        if let Some(v) = &self.classification {
            ensure!(
                [
                    v.threshold_emerging_novelty,
                    v.threshold_emerging_growth,
                    v.threshold_disruptive,
                    v.threshold_core,
                    v.threshold_declining_growth,
                    v.threshold_declining_maturity
                ]
                .iter()
                .all(|&f| f > 0. && f.is_finite()),
                "技术分类阈值须为正数"
            );
        }
        Ok(())
    }
    pub(crate) fn run(
        &self,
        t: &mut Tables,
        operations: &mut BTreeMap<String, StageRun>,
        cfg: &crate::AnalysisTuning,
    ) -> Result<()> {
        let start = Instant::now();
        let graph = self.use_graph_metrics.then(|| {
            t.extra
                .get("graph_metric_table")
                .map_or(&[][..], Vec::as_slice)
        });
        let scores = compute(self.indicator_current_year, &t.term_year_table, graph, cfg);
        let indicators = scores
            .iter()
            .map(serde_json::to_value)
            .collect::<serde_json::Result<_>>()?;
        t.extra.insert("technology_indicator_table", indicators);
        let mut info = StageRun::elapsed(
            start,
            "技术指标 · 窗口总量与年均次数比",
            t.term_year_table.len(),
            scores.len(),
        );
        let end = self.indicator_current_year;
        let start = end + 1 - cfg.recent_years;
        info.details = json!({
            "current_year": end, "recent_years":cfg.recent_years, "baseline_years":cfg.baseline_years,
            "recent_start":start,"recent_end":end, "baseline_start":start - cfg.baseline_years, "baseline_end":start-1,
            "use_graph_metrics":self.use_graph_metrics,
            "missing_centrality":scores.iter().filter(|s|s.betweenness.is_none()).count(),
            "network_contribution_formula":"0.3 × min(1, 5 × betweenness + 2 × pagerank), missing contribution = 0",
            "disruption_score_formula":"0.7 × growth_rate / (1 + growth_rate) + network_contribution",
            "novelty_score_formula":"min(1, recency × (1 + recent_tf / total_tf) / (1 + baseline_tf / total_tf))",
            "recency_formula":"1 if first_year >= current_year - recent_years else 0.3",
            "maturity_score_formula":"min(1, 0.04 × (last_year - first_year + 1) + 0.6 × baseline_tf / total_tf)",
            "growth_rate_formula":"(recent_tf + 1) / (baseline_tf + 1)",
            "annualized_ratio_formula":"(recent_tf / recent_years) / (baseline_tf / baseline_years)"
        });
        operations.insert("technology_indicators".into(), info);
        if let Some(params) = &self.classification {
            let start = Instant::now();
            t.extra.insert(
                "technology_classification_table",
                scores.iter().map(|s| params.label(s)).collect(),
            );
            let mut classification =
                StageRun::elapsed(start, "阈值分类与依据", scores.len(), scores.len());
            classification.details = json!({"classification_thresholds":params});
            operations.insert("technology_classification".into(), classification);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_are_inclusive_and_smoothing_uses_a_pseudocount() {
        let rows = [
            (2018, 9),
            (2019, 5),
            (2023, 1),
            (2024, 2),
            (2026, 4),
            (2027, 10),
        ]
        .map(|(y, n)| TermYear {
            term: "a".into(),
            year: y,
            tf_in_year: n,
            df_in_year: 1,
            ratio_in_year: 1.,
        });
        let out = compute(2026, &rows, None, &Default::default());
        let s = &out[0];
        assert_eq!(
            (s.recent_tf, s.baseline_tf, s.total_tf, s.total_df),
            (6, 6, 31, 6)
        );
        assert_eq!(s.growth_rate, 1.);
        assert_eq!(s.annualized_ratio, Some(1.6667));
        assert_eq!(s.disruption_score, 0.35);
        assert_eq!((s.graph_status, s.pagerank), ("未接入", None));
        let missing = compute(2026, &rows, Some(&[]), &Default::default());
        assert_eq!(
            (missing[0].graph_status, missing[0].pagerank),
            ("未匹配", None)
        );
        let observed = compute(
            2026,
            &rows,
            Some(&[json!({"term":"a","pagerank":0.0,"betweenness":0.0})]),
            &Default::default(),
        );
        assert_eq!(
            (observed[0].graph_status, observed[0].pagerank),
            ("有观测", Some(0.))
        );
        assert_eq!(
            Thresholds::default().label(s)["technology_class"],
            "monitor"
        );
        let new = compute(2026, &rows[3..5], None, &Default::default());
        assert_eq!(new[0].annualized_ratio, None);
        assert_eq!(
            Thresholds::default().label(&new[0])["technology_class"],
            "emerging"
        );
    }
}
