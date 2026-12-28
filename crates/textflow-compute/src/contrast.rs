//! Group comparisons and log-likelihood keyness. Both projections use the
//! same sparse index when they read the same metadata field and token stream.
use crate::{Document, Options, StageRun, Tables, corpus, prepare::Prepared};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Instant,
};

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
}
impl Comparison {
    fn field(&self) -> &str {
        match self.group_field.trim() {
            "" => "institution",
            s => s,
        }
    }
    fn groups<'a>(&'a self, index: &'a Index<'_>) -> BTreeSet<&'a str> {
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
        // Only an empty selection means all groups. Filtering or renaming
        // groups must never broaden an explicit selection to the full corpus.
        if active.is_empty() {
            active.extend(index.keys().copied());
        } else {
            active.insert(self.baseline_group.trim());
            active.retain(|field| index.contains_key(*field));
        }
        active
    }
}

pub(super) fn validate(o: &Options) -> Result<()> {
    for cfg in [&o.group_compare, &o.keyness].into_iter().flatten() {
        ensure!(cfg.min_frequency != Some(0), "分组最低词频必须为正数");
        ensure!(
            !cfg.focused || o.focus.is_some(),
            "聚焦分组比较缺少候选词输入"
        );
    }
    Ok(())
}

fn six(v: f64) -> f64 {
    (v * 1e6).round_ties_even() / 1e6
}

fn likelihood(a: usize, total_a: usize, b: usize, total_b: usize) -> f64 {
    fn xlnx(n: usize) -> f64 {
        if n == 0 {
            0.
        } else {
            n as f64 * (n as f64).ln()
        }
    }
    let (c, d) = (total_a - a, total_b - b);
    let value = xlnx(a) + xlnx(b) + xlnx(c) + xlnx(d) + xlnx(total_a + total_b)
        - xlnx(total_a)
        - xlnx(total_b)
        - xlnx(a + b)
        - xlnx(c + d);
    (2. * value).max(0.)
}

#[derive(Clone, Copy, Default)]
struct Count {
    tf: usize,
    df: usize,
    last_document: usize,
}

#[derive(Default)]
struct Group<'a> {
    total: usize,
    terms: HashMap<&'a str, Count>,
}
impl Group<'_> {
    fn count(&self, k: &str) -> Count {
        self.terms.get(k).copied().unwrap_or_default()
    }
    fn relative(&self, n: usize) -> f64 {
        n as f64 / self.total.max(1) as f64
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
    groups.retain(|_, g| g.total > 0);
    groups
}

fn project(index: &Index<'_>, cfg: &Comparison, keyness: bool) -> Vec<Value> {
    let name = cfg.baseline_group.trim();
    let empty = Group::default();
    let base = index.get(name).unwrap_or(&empty);
    let mut rows = Vec::new();
    let chosen = if keyness {
        if base.total == 0 {
            return rows;
        }
        BTreeSet::from([cfg.comparison_group.trim()])
    } else {
        cfg.groups(index)
    };
    let minimum = cfg.min_frequency.unwrap_or(if keyness { 2 } else { 1 });
    for label in chosen {
        let Some(group) = index.get(label) else {
            continue;
        };
        // Only the union of the two vocabularies can pass the frequency floor.
        let terms = group
            .terms
            .keys()
            .chain(base.terms.keys().filter(|&s| !group.terms.contains_key(s)));
        let mut order = terms
            .filter_map(|&term| {
                let (x, y) = (group.count(term), base.count(term));
                if x.tf + y.tf < minimum {
                    return None;
                }
                let (p, q) = (group.relative(x.tf), base.relative(y.tf));
                let ratio = six((p + 1e-9) / (q + 1e-9));
                let llr = if keyness {
                    six(likelihood(x.tf, group.total, y.tf, base.total))
                } else {
                    0.
                };
                Some((term, x, y, p, q, ratio, llr))
            })
            .collect::<Vec<_>>();
        if keyness {
            order.sort_unstable_by(|a, b| {
                b.6.total_cmp(&a.6)
                    .then_with(|| b.5.total_cmp(&a.5))
                    .then_with(|| a.0.cmp(b.0))
            });
        } else {
            order.sort_unstable_by(|a, b| b.1.tf.cmp(&a.1.tf).then_with(|| a.0.cmp(b.0)));
        }
        for (term, x, y, p, q, ratio, llr) in order {
            let row = if keyness {
                json!({"group_field":cfg.field(),"comparison_group":label,"baseline_group":name,
                    "term":term,"comparison_term_count":x.tf,"baseline_term_count":y.tf,"comparison_document_count":x.df,
                    "baseline_document_count":y.df,"comparison_normalized_frequency":six(p),"baseline_normalized_frequency":six(q),
                    "relative_ratio":ratio,"llr":llr})
            } else {
                json!({"group_field":cfg.field(),"group_value":label,"baseline_group":name,"term":term,
                    "term_count":x.tf,"document_count":x.df,"total_terms":group.total,"normalized_frequency":six(p),
                    "baseline_term_count":y.tf,"baseline_document_count":y.df,"baseline_total_terms":base.total,
                    "baseline_normalized_frequency":six(q),"ratio_vs_baseline":ratio})
            };
            rows.push(row);
        }
    }
    rows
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
                let rows = project(&idx, cfg.as_ref().unwrap(), key == "keyness_analysis");
                let mut op = StageRun::elapsed(start, method, docs.len(), rows.len());
                if i == 0 {
                    op.duration_ms += scan_ms;
                }
                op.details = json!({"field":field,"groups":idx.len(),"shared_group_index":shared,"scan_ms":scan_ms,"focused":focused});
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
