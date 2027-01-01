//! Reuse indices while rendering, filtering and sorting large result sets.
use crate::model::string;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::BTreeMap;
pub use textflow_files::clipboard_row;
use textflow_kernels::runtime;
pub mod changes;
mod packed;
pub mod profile;
pub(crate) mod stream;
pub use packed::Changes;
pub(crate) use packed::Counts;
pub(crate) use packed::MIN_ROWS;
pub use packed::Packed;

#[derive(Default)]
pub struct Selection {
    pub visible: Vec<usize>,
    pub selected: Option<usize>,
    pub sort: Option<(String, bool)>,
    cursor: usize,
}

impl Selection {
    pub fn for_rebuild(&self) -> Self {
        Self {
            visible: Vec::new(),
            selected: self.selected,
            sort: self.sort.clone(),
            cursor: self.cursor,
        }
    }
    /// A visible offset is only a hint. Validate it after sorting, reversing
    /// or replacing the visible list, even when a row ID was set directly.
    pub fn position(&self, id: usize) -> Option<usize> {
        if self.visible.get(self.cursor) == Some(&id) {
            Some(self.cursor)
        } else if self.visible.get(id) == Some(&id) {
            Some(id)
        } else {
            self.visible.iter().position(|&i| i == id)
        }
    }
    pub fn select_at(&mut self, position: usize) {
        self.selected = self.visible.get(position).copied();
        self.cursor = position;
    }
    fn restore(&mut self) {
        self.select_at(
            self.selected
                .and_then(|id| self.position(id))
                .unwrap_or_default(),
        )
    }
    pub fn sort_by(&mut self, key: &str) {
        self.sort = Some((
            key.to_owned(),
            !matches!(&self.sort,Some((k,true)) if k==key),
        ));
    }
    pub fn rebuild(
        &mut self,
        rows: &[Value],
        query: &str,
        fields: &[&str],
        filter: impl Fn(&Value) -> bool + Sync,
    ) {
        let needle = query.trim().to_lowercase();
        let case_sensitive = needle
            .chars()
            .all(|c| (c.is_ascii() && !c.is_ascii_alphabetic()) || ('一'..='鿿').contains(&c));
        let select = |(i, row): (usize, &Value)| {
            if !filter(row) {
                return None;
            }
            (needle.is_empty()
                || if fields.is_empty() {
                    contains(row, &needle, case_sensitive)
                } else {
                    fields
                        .iter()
                        .any(|k| contains(&row[k], &needle, case_sensitive))
                })
            .then_some(i)
        };
        let parallel = rows.len() >= 8192 && runtime::threads() > 1;
        self.visible = if parallel {
            runtime::install(|| rows.par_iter().enumerate().filter_map(select).collect())
        } else {
            rows.iter().enumerate().filter_map(select).collect()
        };
        if let Some((key, rev)) = &self.sort {
            let compare = |a: &usize, b: &usize| {
                let (x, y) = (&rows[*a][key], &rows[*b][key]);
                if x.is_null() != y.is_null() && nulls_last(key) {
                    return x.is_null().cmp(&y.is_null());
                }
                let ord = compare_values(x, y);
                if *rev { ord.reverse() } else { ord }
            };
            if parallel && self.visible.len() >= 8192 {
                runtime::install(|| self.visible.par_sort_by(compare))
            } else {
                self.visible.sort_by(compare)
            }
        }
        self.restore();
    }

    pub fn ordinal(&self) -> Option<usize> {
        let i = self.selected?;
        self.position(i).map(|pos| pos + 1)
    }
    pub fn step(&mut self, delta: isize) -> Option<usize> {
        let index = self.ordinal().unwrap_or(1) - 1;
        let next = index
            .saturating_add_signed(delta)
            .min(self.visible.len().saturating_sub(1));
        self.select_at(next);
        self.selected.map(|_| next)
    }
}

// An undefined effect or test is neither the smallest nor the largest.
// Preserve the existing order of unrelated metadata and plugin columns.
fn nulls_last(key: &str) -> bool {
    matches!(
        key,
        "ratio_vs_baseline"
            | "relative_ratio"
            | "smoothed_ratio"
            | "llr"
            | "p_value"
            | "adjusted_p_value"
            | "expected_min"
            | "annualized_ratio"
            | "baseline_per_10000"
            | "difference_per_10000"
            | "baseline_normalized_frequency"
    )
}

/// Always define a total order. Comparing two numbers numerically but a
/// number and a string lexically can make mixed import columns non-transitive.
fn compare_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    let rank = |v: &Value| match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(_) => 3,
        Value::Array(_) => 4,
        Value::Object(_) => 5,
    };
    match (a, b) {
        (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Number(x), Value::Number(y)) => textflow_compute::compare_numbers(x, y),
        (Value::Array(_), Value::Array(_)) | (Value::Object(_), Value::Object(_)) => {
            a.to_string().cmp(&b.to_string())
        }
        _ => rank(a).cmp(&rank(b)),
    }
}

fn contains(v: &Value, needle: &str, case_sensitive: bool) -> bool {
    match v {
        Value::String(s) => {
            s.contains(needle) || (!case_sensitive && s.to_lowercase().contains(needle))
        }
        Value::Array(items) => items.iter().any(|v| contains(v, needle, case_sensitive)),
        Value::Object(fields) => fields.values().any(|v| contains(v, needle, case_sensitive)),
        Value::Null => false,
        _ => v.to_string().contains(needle),
    }
}

pub use textflow_files::YearValue;

/// Shared year contract for the overview tally, the missing-year filter and
/// the document editor. Raw rows keep the original cell text; only recognized
/// years in 1..=9999 count.
pub fn year_value(value: &Value) -> YearValue {
    textflow_files::year_value(value)
}

/// The overview tally and the document filter must agree for imported
/// spreadsheets and legacy records containing a year as text, number or date.
pub fn year(row: &Value) -> Option<i64> {
    textflow_files::year(&row["year"])
}
pub fn missing(row: &Value, key: &str) -> bool {
    if key == "year" {
        return year(row).is_none();
    }
    match &row[key] {
        Value::Null => true,
        Value::String(s) => s.trim_start().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}
pub fn by_year(rows: &[Value]) -> Vec<(String, usize)> {
    let mut years = BTreeMap::<i64, usize>::new();
    for row in rows {
        if let Some(y) = year(row) {
            *years.entry(y).or_default() += 1;
        }
    }
    years
        .into_iter()
        .map(|(y, count)| (y.to_string(), count))
        .collect()
}

pub fn ranking(rows: &[Value], key: &str, limit: usize) -> Vec<(String, usize)> {
    use std::borrow::Cow;
    let mut counts = std::collections::HashMap::new();
    for row in rows {
        let name = match &row[key] {
            Value::Null => continue,
            Value::String(s) => Cow::Borrowed(s.as_str()),
            other => Cow::Owned(string(other)),
        };
        if !name.trim().is_empty() {
            *counts.entry(name).or_insert(0usize) += 1
        }
    }
    let mut list = counts.into_iter().collect::<Vec<_>>();
    let compare = |a: &(Cow<'_, str>, usize), b: &(Cow<'_, str>, usize)| {
        b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
    };
    if list.len() > limit {
        list.select_nth_unstable_by(limit, compare);
        list.truncate(limit);
    }
    list.sort_unstable_by(compare);
    list.into_iter()
        .map(|(key, n)| (key.into_owned(), n))
        .collect()
}

pub fn display(value: &Value) -> String {
    match value {
        Value::Number(n) if n.is_f64() => {
            let value = n.as_f64().unwrap_or_default();
            if value != 0. && value.abs() < 0.0001 {
                format!("{value:.2e}")
            } else {
                format!("{value:.4}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            }
        }
        Value::Bool(flag) => if *flag { "是" } else { "否" }.into(),
        Value::Array(vals) => vals
            .iter()
            .take(15)
            .map(string)
            .collect::<Vec<_>>()
            .join(" · "),
        _ => string(value).replace(['\n', '\r', '\t'], " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn filter_and_numeric_sort_preserve_selection() {
        let rows = [json!({"term":"A 中文","tf":2}), json!({"term":"a","tf":10})];
        let mut s = Selection::default();
        s.rebuild(&rows, "中文", &["term"], |_| true);
        assert_eq!(s.visible, [0]);
        s.sort_by("tf");
        s.rebuild(&rows, "a", &[], |_| true);
        assert_eq!(s.visible, [1, 0]);
        assert_eq!(s.selected, Some(0));
        assert_eq!(s.step(-1), Some(0));
        assert_eq!(s.selected, Some(1));
        s.rebuild(&rows, "z", &[], |_| true);
        assert_eq!(s.step(1), None);
    }
    #[test]
    fn stable_parallel_matches_sequential_and_handles_plugin_types() {
        let values = [json!(2), json!(10), json!("15"), Value::Null, json!(true)];
        let rows = (0..20199)
            .map(|i| json!({"n":values[i%5],"title": if i%7==0{"Test数据"}else{"Other数据"}}))
            .collect::<Vec<_>>();
        let mut s = Selection::default();
        s.rebuild(&rows, "数据", &[], |_| true);
        assert!(s.visible.iter().copied().eq(0..rows.len()));
        s.selected = Some(70);
        s.sort_by("n");
        s.rebuild(&rows, "TEST", &["title"], |_| true);
        let mut sorted = (0..rows.len()).step_by(7).collect::<Vec<_>>();
        sorted.sort_by_key(|i| std::cmp::Reverse([2, 3, 4, 0, 1][i % 5]));
        assert_eq!(s.visible, sorted);
        assert_eq!(s.selected, Some(70))
    }
    #[test]
    fn ignored_missing_year() {
        assert_eq!(
            by_year(&[json!({}), json!({"year":2020}), json!({"year":"2020"})]),
            vec![("2020".into(), 2)]
        );
    }
    #[test]
    fn year_contract_counts_three_2024_writings_and_keeps_originals() {
        let rows = vec![
            json!({"year": 2024}),
            json!({"year": 2024.0}),
            json!({"year": "2024.0"}),
            json!({"year": "2024-06-01"}),
            json!({"year": "20240601"}),
            json!({"year": 2024.5}),
            json!({"year": "2024.5"}),
            json!({"year": 10000}),
            json!({"year": "bad"}),
            json!({"year": null}),
            json!({}),
        ];
        assert_eq!(by_year(&rows), vec![("2024".into(), 5)]);
        assert_eq!(rows[5]["year"], json!(2024.5));
        assert_eq!(rows[6]["year"], json!("2024.5"));
        for i in [5, 6, 7, 8, 9, 10] {
            assert!(missing(&rows[i], "year"), "row {i}");
        }
        for (i, row) in rows.iter().take(5).enumerate() {
            assert!(!missing(row, "year"), "row {i}");
        }
        assert_eq!(year_value(&json!("2024.5")), YearValue::Unrecognized);
        assert_eq!(year_value(&json!("")), YearValue::Empty);
    }
}
#[test]
fn keyboard_navigation_survives_reorder_and_filter() {
    let mut rows = Selection {
        visible: (0..100_000).rev().collect(),
        ..Default::default()
    };
    rows.select_at(96_001);
    assert_eq!(rows.ordinal(), Some(96_002));
    assert_eq!(rows.step(-1), Some(96_000));
    rows.visible.reverse();
    assert_eq!(rows.ordinal(), Some(4000));
    rows.selected = Some(17);
    assert_eq!(rows.step(1), Some(18));
    rows.visible.clear();
    assert_eq!(rows.step(1), None);
    assert_eq!(rows.ordinal(), None);
}
#[test]
fn top_sources_have_deterministic_ties() {
    let records = ["Z", "Y", "A", "M", "Z", "B", "C", "D", "A", "X", " "]
        .map(|s| serde_json::json!({"source":s}));
    assert_eq!(
        ranking(&records, "source", 4),
        [
            ("A".into(), 2),
            ("Z".into(), 2),
            ("B".into(), 1),
            ("C".into(), 1)
        ]
    );
    assert!(ranking(&records, "source", 0).is_empty());
}
