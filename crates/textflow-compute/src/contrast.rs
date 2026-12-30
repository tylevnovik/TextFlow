//! Group comparisons and log-likelihood keyness. Both projections use the
//! same sparse index when they read the same metadata field and token stream.
use crate::{Document, Options, StageRun, Tables, corpus, prepare::Prepared};
use anyhow::{Result, ensure};
use foldhash::HashMap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
use textflow_kernels::runtime;

mod keyness;
use keyness::Test;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountUnit {
    #[default]
    Token,
    Document,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Smoothing {
    #[default]
    None,
    Jeffreys,
    Laplace,
}

impl Smoothing {
    fn alpha(self) -> Option<f64> {
        match self {
            Self::None => None,
            Self::Jeffreys => Some(0.5),
            Self::Laplace => Some(1.),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PAdjustment {
    #[default]
    Bh,
    Bonferroni,
    None,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    value == &T::default()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Comparison {
    pub group_field: String,
    pub baseline_group: String,
    pub comparison_group: String,
    pub comparison_groups: Vec<String>,
    pub comparison_groups_text: String,
    pub min_frequency: Option<usize>,
    pub focused: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub count_unit: CountUnit,
    #[serde(skip_serializing_if = "is_default")]
    pub smoothing: Smoothing,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_documents: Option<usize>,
    #[serde(skip_serializing_if = "is_default")]
    pub min_rate_difference: f64,
    #[serde(skip_serializing_if = "is_default")]
    pub p_adjustment: PAdjustment,
    #[serde(skip_serializing_if = "is_default")]
    pub significance_level: f64,
}
impl Comparison {
    fn field(&self) -> &str {
        match self.group_field.trim() {
            "" => "institution",
            s => s,
        }
    }
    pub(crate) fn selected(&self, keyness: bool) -> BTreeSet<&str> {
        if keyness {
            return BTreeSet::from([self.comparison_group.trim()]);
        }
        let mut active = self
            .comparison_groups
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>();
        if active.is_empty() {
            active.extend(
                self.comparison_groups_text
                    .split([',', '，', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            );
        }
        active
    }
    fn minimum(&self, keyness: bool) -> usize {
        self.min_frequency.unwrap_or(if keyness { 2 } else { 1 })
    }
}

pub(super) fn validate(o: &Options) -> Result<()> {
    if let Some(cfg) = &o.group_compare {
        ensure!(
            cfg.significance_level == 0. && cfg.p_adjustment == PAdjustment::default(),
            "分组比较不进行显著性检验，请在关键性分析中设置校正方式与显著性水平"
        );
    }
    for cfg in [&o.group_compare, &o.keyness].into_iter().flatten() {
        ensure!(cfg.min_documents != Some(0), "最少覆盖篇数必须为正数");
        ensure!(
            (0.0..=10_000.0).contains(&cfg.min_rate_difference),
            "每万单位的最小绝对差须在 0 至 10000 之间"
        );
        ensure!(
            (0.0..=1.0).contains(&cfg.significance_level),
            "显著性水平须在 0 至 1 之间，填 0 不筛选"
        );
        ensure!(cfg.min_frequency != Some(0), "分组最低词频必须为正数");
        ensure!(
            !cfg.focused || o.focus.is_some(),
            "聚焦分组比较缺少候选词输入"
        );
    }
    Ok(())
}

fn six(v: f64) -> f64 {
    let rounded = (v * 1e6).round_ties_even() / 1e6;
    // Very small negative differences must not disable packed result tables.
    if rounded == 0. { 0. } else { rounded }
}

#[derive(Clone, Copy, Default)]
struct Count {
    tf: usize,
    df: usize,
    last_document: usize,
}

#[derive(Default)]
struct Group<'a> {
    documents: usize,
    total: usize,
    terms: HashMap<&'a str, Count>,
}
impl Group<'_> {
    fn count(&self, k: &str) -> Count {
        self.terms.get(k).copied().unwrap_or_default()
    }
    fn cells(&self, c: Count, unit: CountUnit) -> (usize, usize) {
        match unit {
            CountUnit::Token => (c.tf, self.total),
            CountUnit::Document => (c.df, self.documents),
        }
    }
}
type Index<'a> = BTreeMap<&'a str, Group<'a>>;

fn build_index<'a>(
    labels: &'a [String],
    docs: &'a [Prepared],
    tokens: Option<&[Vec<&'a str>]>,
) -> Index<'a> {
    let mut groups = BTreeMap::new();
    for (idx, (label, row)) in labels.iter().zip(docs).enumerate() {
        if label.is_empty() {
            continue;
        }
        let group = groups.entry(label.as_str()).or_insert_with(Group::default);
        group.documents += 1;
        let mut visit = |token: &'a str| {
            let s = token.trim();
            if s.is_empty() {
                return;
            }
            let c = group.terms.entry(s).or_insert_with(Count::default);
            group.total += 1;
            c.tf += 1;
            if c.last_document != idx + 1 {
                c.df += 1;
                c.last_document = idx + 1;
            }
        };
        if let Some(kept) = tokens {
            for token in &kept[idx] {
                visit(token);
            }
        } else {
            for token in &row.tokens {
                visit(token);
            }
        }
    }
    groups
}

#[derive(Default)]
struct Projection {
    rows: Vec<Value>,
    tests: usize,
    sparse: usize,
    candidates: usize,
    missing: Vec<String>,
    empty: Vec<String>,
}

struct Estimate<'a> {
    term: &'a str,
    x: Count,
    y: Count,
    p: f64,
    q: Option<f64>,
    ratio: Option<f64>,
    difference: Option<f64>,
    smoothed: Option<f64>,
    test: Option<Test>,
}

/// An absent denominator is different from a term with zero occurrences.
/// Preserve raw counts and use a null result for an undefined quantity.
fn base_status(name: &str, base: &Group<'_>) -> (&'static str, &'static str) {
    if name.is_empty() {
        ("baseline_unspecified", "无基准数据（未指定基准组）")
    } else if base.documents == 0 {
        ("baseline_missing", "无基准数据（找不到基准组）")
    } else if base.total == 0 {
        ("baseline_empty", "无基准数据（基准组没有可用词项）")
    } else {
        ("available", "基准组有可用词项")
    }
}

fn project<'a>(index: &Index<'a>, cfg: &Comparison, keyness: bool) -> Projection {
    let name = cfg.baseline_group.trim();
    let empty = Group::default();
    let base = index.get(name).unwrap_or(&empty);
    let mut out = Projection::default();
    let mut chosen = cfg.selected(keyness);
    // Never broaden an explicit selection when a group was filtered out.
    if chosen.is_empty() {
        chosen.extend(index.keys().copied());
    } else if !keyness && base.total > 0 {
        chosen.insert(name);
    }
    // Both tables preserve their legacy keys, with the same adjacent
    // order of counts, denominators and rates in CSV, XLSX and HTML.
    let (group_key, tf_key, df_key, tokens_key, documents_key, rate_key, ratio_key) = if keyness {
        (
            "comparison_group",
            "comparison_term_count",
            "comparison_document_count",
            "comparison_total_terms",
            "comparison_total_documents",
            "comparison_normalized_frequency",
            "relative_ratio",
        )
    } else {
        (
            "group_value",
            "term_count",
            "document_count",
            "total_terms",
            "group_total_documents",
            "normalized_frequency",
            "ratio_vs_baseline",
        )
    };
    let chosen_vec: Vec<&str> = chosen.into_iter().collect();
    let work_size: usize = chosen_vec
        .iter()
        .filter_map(|label| index.get(label).map(|g| g.terms.len()))
        .sum();
    let process_label = |label: &str| -> (
        Option<String>,
        Option<String>,
        Vec<Value>,
        usize,
        usize,
        usize,
    ) {
        let Some(group) = index.get(label) else {
            return (Some(label.to_string()), None, Vec::new(), 0, 0, 0);
        };
        if group.total == 0 {
            return (None, Some(label.to_string()), Vec::new(), 0, 0, 0);
        }
        let self_row = name == label;
        let comparable = base.total > 0 && !(keyness && self_row);
        let mut estimates =
            Vec::with_capacity(group.terms.len() + if self_row { 0 } else { base.terms.len() / 2 });
        let mut eval_term = |term: &'a str, x: Count, y: Count| {
            // Count each document and occurrence only once on self rows.
            let extra = if self_row { Count::default() } else { y };
            if x.tf + extra.tf < cfg.minimum(keyness)
                || x.df + extra.df < cfg.min_documents.unwrap_or(1)
            {
                return;
            }
            let (a, n) = group.cells(x, cfg.count_unit);
            let (b, m) = base.cells(y, cfg.count_unit);
            let p = a as f64 / n as f64;
            let q = if comparable {
                Some(b as f64 / m as f64)
            } else {
                None
            };
            let ratio = q.filter(|&q| q > 0.).map(|q| p / q);
            // Use the common denominator so an exactly-on-threshold rate
            // difference is not lost when subtracting similar fractions.
            let difference = q.map(|_| {
                let (a, n, b, m) = (a as f64, n as f64, b as f64, m as f64);
                (a * m - b * n) * 10_000. / (n * m)
            });
            let smoothed = cfg.smoothing.alpha().filter(|_| comparable).map(|alpha| {
                let rate =
                    |hits: usize, total: usize| (hits as f64 + alpha) / (total as f64 + 2. * alpha);
                rate(a, n) / rate(b, m)
            });
            let test = (keyness && comparable).then(|| Test::new(a, n, b, m));
            estimates.push(Estimate {
                term,
                x,
                y,
                p,
                q,
                ratio,
                difference,
                smoothed,
                test,
            });
        };
        for (&term, &x) in &group.terms {
            let y = if self_row { x } else { base.count(term) };
            eval_term(term, x, y);
        }
        if !self_row {
            for (&term, &y) in &base.terms {
                if !group.terms.contains_key(term) {
                    eval_term(term, Count::default(), y);
                }
            }
        }
        let candidates = estimates.len();
        let mut tests = 0usize;
        let mut sparse = 0usize;
        if keyness {
            tests = keyness::adjust(
                estimates.iter_mut().filter_map(|e| e.test.as_mut()),
                cfg.p_adjustment,
            );
            sparse = estimates
                .iter()
                .filter(|e| {
                    e.test
                        .as_ref()
                        .is_some_and(|t| t.p.is_some() && t.expected_min < 5.)
                })
                .count();
        }
        estimates.retain(|e| {
            (cfg.min_rate_difference == 0.
                || e.difference
                    .is_some_and(|d| d.abs() >= cfg.min_rate_difference))
                && (cfg.significance_level == 0.
                    || e.test
                        .as_ref()
                        .and_then(|t| t.adjusted)
                        .is_some_and(|p| p <= cfg.significance_level))
        });
        if keyness && comparable {
            estimates.sort_unstable_by(|a, b| {
                let score = |e: &Estimate<'_>| e.test.as_ref().map_or(0., |t| six(t.g2));
                score(b)
                    .total_cmp(&score(a))
                    .then_with(|| {
                        b.difference
                            .unwrap_or_default()
                            .abs()
                            .total_cmp(&a.difference.unwrap_or_default().abs())
                    })
                    .then_with(|| a.term.cmp(b.term))
            });
        } else {
            estimates.sort_unstable_by(|a, b| b.p.total_cmp(&a.p).then_with(|| a.term.cmp(b.term)));
        }
        let mut rows = Vec::with_capacity(estimates.len());
        for e in estimates {
            let (x, y) = (e.x, e.y);
            let (status, reason) = if base.total == 0 {
                base_status(name, base)
            } else if keyness && self_row {
                ("same_group", "比较组与基准组相同，无法检验")
            } else if self_row {
                ("baseline_self", "基准组自身")
            } else if y.tf == 0 {
                ("comparison_only", "仅比较组出现")
            } else if x.tf == 0 {
                ("baseline_only", "仅基准组出现")
            } else {
                ("both", "两组均出现")
            };
            let mut row = json!({
                "term":e.term, (group_key):label, "baseline_group":name,
                "comparison_reason":reason, (ratio_key):e.ratio.map(six),
                "difference_per_10000":e.difference.map(six),
                "comparison_per_10000":six(e.p*10_000.), "baseline_per_10000":e.q.map(|q|six(q*10_000.)),
                (tf_key):x.tf, (tokens_key):group.total,
                "baseline_term_count":(base.total>0).then_some(y.tf), "baseline_total_terms":base.total,
                (df_key):x.df, (documents_key):group.documents,
                "baseline_document_count":(base.total>0).then_some(y.df), "baseline_total_documents":base.documents,
                (rate_key):six(e.p), "baseline_normalized_frequency":e.q.map(six),
                "group_field":cfg.field(), "count_unit":cfg.count_unit,
                "ratio_status":status, "smoothing":cfg.smoothing,
            });
            if let Some(alpha) = cfg.smoothing.alpha() {
                row["smoothing_alpha"] = alpha.into();
                row["smoothed_ratio"] = json!(e.smoothed.map(six));
            }
            if keyness {
                let test = e.test.as_ref();
                row["llr"] = json!(test.map(|t| six(t.g2)));
                row["p_value"] = json!(test.and_then(|t| t.p));
                row["adjusted_p_value"] = json!(test.and_then(|t| t.adjusted));
                row["p_adjustment"] = json!(cfg.p_adjustment);
                row["test_count"] = tests.into();
                row["expected_min"] = json!(test.map(|t| six(t.expected_min)));
                row["test_note"] = test.map_or("未检验", Test::note).into();
            }
            rows.push(row);
        }
        (None, None, rows, tests, sparse, candidates)
    };
    let results: Vec<_> =
        if !keyness && chosen_vec.len() >= 2 && work_size >= 16_384 && runtime::threads() > 1 {
            runtime::install(|| chosen_vec.par_iter().map(|&l| process_label(l)).collect())
        } else {
            chosen_vec.into_iter().map(process_label).collect()
        };
    for (miss, emp, rows, tests, sparse, candidates) in results {
        if let Some(m) = miss {
            out.missing.push(m);
        }
        if let Some(e) = emp {
            out.empty.push(e);
        }
        out.tests += tests;
        out.sparse += sparse;
        out.candidates += candidates;
        out.rows.extend(rows);
    }
    out
}

impl Projection {
    fn details(
        &self,
        index: &Index<'_>,
        cfg: &Comparison,
        keyness: bool,
        documents: usize,
    ) -> Value {
        let name = cfg.baseline_group.trim();
        let empty = Group::default();
        let base = index.get(name).unwrap_or(&empty);
        let (status, reason) = base_status(name, base);
        let mut data = json!({
            "node_type": if keyness {"keyness_analysis"} else {"group_compare"},
            "field":cfg.field(), "groups":index.values().filter(|g|g.total>0).count(),
            "missing_group_documents":documents.saturating_sub(index.values().map(|g|g.documents).sum()),
            "baseline_group":name,"baseline_status":status,"baseline_reason":reason,
            "baseline_total_terms":base.total, "baseline_total_documents":base.documents,
            "comparison_groups":cfg.selected(keyness), "missing_groups":self.missing, "empty_groups":self.empty,
            "min_frequency":cfg.minimum(keyness), "min_documents":cfg.min_documents.unwrap_or(1),
            "count_unit":cfg.count_unit, "smoothing":cfg.smoothing, "smoothing_alpha":cfg.smoothing.alpha(),
            "min_rate_difference":cfg.min_rate_difference, "candidate_count":self.candidates,
            "retained_count":self.rows.len(), "focused":cfg.focused,
        });
        if keyness {
            let target = cfg.comparison_group.trim();
            let comparison = index.get(target).unwrap_or(&empty);
            data["comparison_group"] = target.into();
            data["comparison_total_terms"] = comparison.total.into();
            data["comparison_total_documents"] = comparison.documents.into();
            data["p_adjustment"] = json!(cfg.p_adjustment);
            data["significance_level"] = cfg.significance_level.into();
            data["test_count"] = self.tests.into();
            data["sparse_count"] = self.sparse.into();
        }
        data
    }
}

/// Only copy the requested metadata before raw documents move into the
/// preprocessing pool. Cached token rows never retain prior group labels.
pub(crate) struct Labels(BTreeMap<(String, bool), Vec<String>>);
impl Labels {
    pub(crate) fn read(documents: &[Document], o: &Options) -> Self {
        let mut fields = BTreeMap::new();
        for cfg in std::iter::once(o)
            .chain(o.analysis_passes.iter().map(|p| &p.options))
            .flat_map(|o| [&o.group_compare, &o.keyness])
            .flatten()
        {
            fields
                .entry((cfg.field().to_string(), cfg.focused))
                .or_insert_with(|| {
                    documents
                        .iter()
                        .map(|d| {
                            textflow_files::value_text(&corpus::lookup(d, cfg.field()))
                                .trim()
                                .to_string()
                        })
                        .collect()
                });
        }
        Self(fields)
    }
    pub(crate) fn run(
        &self,
        docs: &[Prepared],
        tokens: Option<&[Vec<&str>]>,
        o: &Options,
        t: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
    ) {
        for ((field, focused), labels) in &self.0 {
            if *focused != tokens.is_some() {
                continue;
            }
            let projections = [
                (
                    "group_compare",
                    "group_compare_table",
                    "分组词频与基准比值",
                    &o.group_compare,
                ),
                (
                    "keyness_analysis",
                    "keyness_table",
                    "对数似然比 · G²",
                    &o.keyness,
                ),
            ];
            let readers = projections
                .into_iter()
                .filter(|(_, _, _, cfg)| {
                    cfg.as_ref()
                        .is_some_and(|c| c.field() == field && c.focused == *focused)
                })
                .collect::<Vec<_>>();
            if readers.is_empty() {
                continue;
            }
            let timer = Instant::now();
            let idx = build_index(labels, docs, tokens);
            let scan_ms = timer.elapsed().as_secs_f64() * 1000.;
            let shared = readers.len() > 1;
            for (i, (key, table, method, cfg)) in readers.into_iter().enumerate() {
                let start = Instant::now();
                let cfg = cfg.as_ref().unwrap();
                let keyness = key == "keyness_analysis";
                let projection = project(&idx, cfg, keyness);
                let details = projection.details(&idx, cfg, keyness, docs.len());
                let rows = projection.rows;
                let mut op = StageRun::elapsed(start, method, docs.len(), rows.len());
                if i == 0 {
                    op.duration_ms += scan_ms;
                }
                op.details = details;
                op.details["shared_group_index"] = shared.into();
                op.details["scan_ms"] = scan_ms.into();
                if o.preview_stages {
                    op.samples = rows.iter().take(5).cloned().collect();
                }
                ops.insert(key.into(), op);
                t.extra.insert(table, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Options, Query, analyze, validate_options};
    use serde_json::json;

    #[test]
    fn only_unspecified_comparison_groups_expand_to_all_groups() {
        let mut q = json!({"stage":"filtered","documents":[
            {"doc_id":"1","filtered_tokens":["term"],"institution":"A"},
            {"doc_id":"2","filtered_tokens":["term"],"institution":"B"},
            {"doc_id":"3","filtered_tokens":[],"institution":"C"}
        ],"options":{}});
        for (config, expected) in [
            (json!({}), vec!["A", "B"]),
            (json!({"baseline_group":"A"}), vec!["A", "B"]),
            (
                json!({"baseline_group":"A","comparison_groups_text":" ， "}),
                vec!["A", "B"],
            ),
            (
                json!({"baseline_group":"A","comparison_groups":["A"]}),
                vec!["A"],
            ),
            (
                json!({"baseline_group":"A","comparison_groups_text":"C,D"}),
                vec!["A"],
            ),
            (
                json!({"baseline_group":"C","comparison_groups":[" B ","D"]}),
                vec!["B"],
            ),
            (
                json!({"baseline_group":"C","comparison_groups_text":"D"}),
                vec![],
            ),
            (json!({"comparison_groups":["C","D"]}), vec![]),
        ] {
            q["options"]["group_compare"] = config;
            let report = analyze(serde_json::from_value(q.clone()).unwrap()).unwrap();
            let rows = &report.tables.extra["group_compare_table"];
            let actual = rows
                .iter()
                .map(|row| row["group_value"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "{}", q["options"]);
            assert_eq!(
                report.operations["group_compare"].output_count,
                expected.len()
            );
        }
    }

    #[test]
    fn invalid_group_parameters_fail_before_corpus_loading() {
        for kind in ["group_compare", "keyness"] {
            for (cfg, valid) in [
                (json!({}), true),
                (json!({"min_frequency":1}), true),
                (json!({"min_frequency":0}), false),
                (json!({"focused":true}), false),
            ] {
                let mut wire = json!({});
                wire[kind] = cfg;
                let options: Options = serde_json::from_value(wire.clone()).unwrap();
                assert_eq!(validate_options(&options).is_ok(), valid, "{wire}");
            }
        }
    }

    #[test]
    fn shared_vocabulary_uses_document_counts_custom_metadata_and_zero_cells() {
        let mut q = json!({"stage":"filtered","documents":[
            {"doc_id":"1","filtered_tokens":["x","x","y"],"metadata":{"extra_metadata":{"city":"A"}}},
            {"doc_id":"2","filtered_tokens":["x"],"metadata":{"city":"A"}},
            {"doc_id":"3","filtered_tokens":["y","y","z","z"],"metadata":{"city":"B"}},
            {"doc_id":"4","filtered_tokens":["ignored"]}],
            "options":{"group_compare":{"group_field":"city","baseline_group":"A","comparison_groups_text":"B"},
                "keyness":{"group_field":"city","baseline_group":"A","comparison_group":"B"}}});
        let r = analyze(serde_json::from_value::<Query>(q.clone()).unwrap()).unwrap();
        let rows = &r.tables.extra["group_compare_table"];
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["document_count"], 2);
        assert_eq!(rows[0]["term_count"], 3);
        assert_eq!(rows[4]["term"], "x");
        assert_eq!(rows[4]["term_count"], 0);
        let k = &r.tables.extra["keyness_table"];
        assert_eq!(k[0]["term"], "x");
        assert_eq!(k[0]["llr"], 6.086331);
        assert_eq!(k[0]["baseline_normalized_frequency"], 0.75);
        assert_eq!(k[1]["term"], "z");
        assert_eq!(
            r.operations["keyness_analysis"].details["shared_group_index"],
            true
        );
        q["options"]["keyness"]["group_field"] = "year".into();
        let r = analyze(serde_json::from_value(q).unwrap()).unwrap();
        assert!(r.tables.extra["keyness_table"].is_empty());
        assert_eq!(
            r.operations["group_compare"].details["shared_group_index"],
            false
        );
    }
}
