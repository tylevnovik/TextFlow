//! Read uniform result tables into dictionary-encoded columns. Large
//! term-document and co-occurrence tables contain very few distinct terms,
//! identifiers and counts compared with the number of records. Only the rows
//! currently drawn in the grid or opened for inspection need a JSON object.
use super::{Selection, compare_values, contains};
use foldhash::fast::RandomState;
use indexmap::IndexSet;
use rayon::prelude::*;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{fmt, sync::OnceLock};
use textflow_kernels::runtime;
mod chunks;
mod counts;
pub use counts::Changes;
pub(crate) use counts::Counts;

const MAX_WIDTH: usize = 64;
pub(crate) const MIN_ROWS: usize = 4096;

type Values = IndexSet<Value, RandomState>;
#[derive(Default)]
struct Builder {
    columns: Vec<(String, Values, Vec<u32>)>,
    count: usize,
}

struct Column {
    name: String,
    values: Vec<Value>,
    codes: Vec<u32>,
    ranks: OnceLock<Vec<u32>>,
}
impl Column {
    pub(super) fn new(name: String, values: Vec<Value>, codes: Vec<u32>) -> Self {
        Self {
            name,
            values,
            codes,
            ranks: OnceLock::new(),
        }
    }
    fn get(&self, row: usize) -> &Value {
        &self.values[self.codes[row] as usize]
    }
    /// Compute a total order once per distinct value and cache it. Comparing
    /// small integers replaces repeated lookups and UTF-8 comparisons inside a
    /// large sort.
    fn ranks(&self) -> &[u32] {
        self.ranks.get_or_init(|| {
            let mut ids = (0..self.values.len() as u32).collect::<Vec<_>>();
            let compare = |a: &u32, b: &u32| {
                compare_values(&self.values[*a as usize], &self.values[*b as usize])
            };
            if ids.len() >= 8192 && runtime::threads() > 1 {
                runtime::install(|| ids.par_sort_by(compare));
            } else {
                ids.sort_by(compare)
            }
            let mut ranks = vec![0; ids.len()];
            let mut rank = 0;
            for (i, &id) in ids.iter().enumerate() {
                if i > 0 && !compare(&id, &ids[i - 1]).is_eq() {
                    rank += 1
                }
                ranks[id as usize] = rank;
            }
            ranks
        })
    }
}

pub struct Packed {
    columns: Vec<Column>,
    count: usize,
}

impl Packed {
    /// Return None for heterogeneous schemas. Preserve their original keys,
    /// order and types with the general JSON reader instead.
    pub fn decode(bytes: &[u8], expected: usize) -> Option<Self> {
        Self::finish(Builder::parse(bytes)?, expected)
    }
    fn finish(data: Builder, expected: usize) -> Option<Self> {
        if expected != data.count || data.columns.is_empty() {
            return None;
        }
        let columns = data
            .columns
            .into_iter()
            .map(|(name, values, codes)| Column::new(name, values.into_iter().collect(), codes))
            .collect();
        Some(Self {
            columns,
            count: data.count,
        })
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.columns.iter().map(|c| c.name.as_str())
    }
    pub(crate) fn sheet<'a>(
        &'a self,
        key: &'a str,
        label: &'a str,
    ) -> anyhow::Result<textflow_files::Sheet<'a>> {
        textflow_files::Sheet::indexed(
            key,
            label,
            self.names().map(str::to_owned).collect(),
            self.len(),
            |i, j| self.columns[j].get(i),
        )
    }
    /// Each row code indexes this column's dictionary. Both slices belong
    /// to the same immutable table and are safe to read on background jobs.
    pub fn column(&self, key: &str) -> Option<(&[Value], &[u32])> {
        let column = self.columns.iter().find(|c| c.name == key)?;
        Some((&column.values, &column.codes))
    }
    pub fn cell(&self, i: usize, key: &str) -> &Value {
        if i >= self.count {
            return &Value::Null;
        }
        self.columns
            .iter()
            .find(|c| c.name == key)
            .map_or(&Value::Null, |c| c.get(i))
    }
    pub fn row(&self, i: usize) -> Option<Value> {
        (i < self.count).then(|| {
            Value::Object(
                self.columns
                    .iter()
                    .map(|c| (c.name.clone(), c.get(i).clone()))
                    .collect(),
            )
        })
    }
    pub fn select(&self, items: &mut Selection, query: &str, limit: Option<usize>) {
        self.select_changes(items, query, limit, Changes::All)
    }
    pub fn select_changes(
        &self,
        items: &mut Selection,
        query: &str,
        limit: Option<usize>,
        scope: Changes,
    ) {
        let n = limit.unwrap_or(self.count).min(self.count);
        let needle = query.trim().to_lowercase();
        let parallel = n >= 8192 && runtime::threads() > 1;
        if needle.is_empty() {
            items.visible = (0..n).collect();
        } else {
            let test = |col: &Column| {
                col.values
                    .iter()
                    .map(|v| contains(v, &needle, false))
                    .collect::<Vec<_>>()
            };
            let matched = if parallel {
                runtime::install(|| self.columns.par_iter().map(test).collect::<Vec<_>>())
            } else {
                self.columns.iter().map(test).collect::<Vec<_>>()
            };
            let active: Vec<(&[u32], Vec<bool>)> = self
                .columns
                .iter()
                .zip(matched)
                .filter_map(|(col, options)| {
                    options
                        .iter()
                        .any(|&b| b)
                        .then_some((col.codes.as_slice(), options))
                })
                .collect();
            if active.is_empty() {
                items.visible.clear();
            } else if active.len() == 1 {
                let (codes, options) = &active[0];
                let select = |&i: &usize| options[codes[i] as usize];
                items.visible = if parallel {
                    runtime::install(|| (0..n).into_par_iter().filter(select).collect())
                } else {
                    (0..n).filter(select).collect()
                };
            } else {
                let select =
                    |&i: &usize| active.iter().any(|(codes, opts)| opts[codes[i] as usize]);
                items.visible = if parallel {
                    runtime::install(|| (0..n).into_par_iter().filter(select).collect())
                } else {
                    (0..n).filter(select).collect()
                };
            }
        }
        if scope != Changes::All
            && let Some((values, codes)) = self.column("count_change")
        {
            let keep = values
                .iter()
                .map(|v| scope.includes(v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>();
            if parallel && items.visible.len() >= 8192 {
                items.visible = runtime::install(|| {
                    items
                        .visible
                        .par_iter()
                        .copied()
                        .filter(|&i| keep[codes[i] as usize])
                        .collect()
                });
            } else {
                items.visible.retain(|&i| keep[codes[i] as usize]);
            }
        }
        if let Some((key, rev)) = &items.sort
            && let Some(col) = self.columns.iter().find(|c| &c.name == key)
        {
            let ranks = col.ranks();
            let null_code = super::nulls_last(key)
                .then(|| col.values.iter().position(Value::is_null).map(|i| i as u32))
                .flatten();
            let rank = |&i: &usize| {
                if Some(col.codes[i]) == null_code {
                    return u32::MAX;
                }
                let order = ranks[col.codes[i] as usize];
                if *rev { !order } else { order }
            };
            if parallel && items.visible.len() >= 8192 {
                runtime::install(|| items.visible.par_sort_by_key(rank));
            } else {
                items.visible.sort_by_key(rank)
            }
        }
        items.restore();
    }
}

impl<'de> Visitor<'de> for &mut Builder {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of uniform rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(&mut *self)?.is_some() {
            self.count += 1;
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut index = 0;
        while let Some(key) = map.next_key::<&'de str>()? {
            if self.count == 0 {
                if index == MAX_WIDTH || self.columns.iter().any(|c| c.0 == key) {
                    return Err(de::Error::custom("wide or duplicate field"));
                }
                self.columns
                    .push((key.to_owned(), Values::default(), Vec::new()));
            }
            let (_, values, codes) = self
                .columns
                .get_mut(index)
                .filter(|c| c.0 == key)
                .ok_or_else(|| de::Error::custom("schema changed"))?;
            let cell: Value = map.next_value()?;
            if cell.is_array()
                || cell.is_object()
                || cell
                    .as_f64()
                    .is_some_and(|v| v == 0. && v.is_sign_negative())
            {
                return Err(de::Error::custom("non-scalar or signed zero"));
            }
            let (code, _) = values.insert_full(cell);
            codes.push(u32::try_from(code).map_err(de::Error::custom)?);
            index += 1;
        }
        if index != self.columns.len() {
            return Err(de::Error::custom("missing field"));
        }
        Ok(())
    }
}
impl<'de> DeserializeSeed<'de> for &mut Builder {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(self)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn large_integers_have_the_same_visible_and_exported_order() -> anyhow::Result<()> {
        let base = 1_u64 << 53;
        let records = vec![
            json!({"n":base + 1}),
            json!({"n":base}),
            json!({"n":u64::MAX - 1}),
            json!({"n":u64::MAX}),
            json!({"n":i64::MIN + 1}),
            json!({"n":i64::MIN}),
            json!({"n":"001"}),
            json!({"n":null}),
            json!({"n":base as f64}),
            json!({"n":-0.5}),
            json!({"n":false}),
            json!({"n":"1"}),
        ];
        let packed = Packed::decode(&serde_json::to_vec(&records)?, records.len()).unwrap();
        let (mut plain, mut encoded) = (Selection::default(), Selection::default());
        for order in [
            [11, 6, 3, 2, 0, 1, 8, 9, 4, 5, 10, 7],
            [7, 10, 5, 4, 9, 1, 8, 0, 2, 3, 6, 11],
        ] {
            plain.sort_by("n");
            encoded.sort_by("n");
            plain.rebuild(&records, "", &[], |_| true);
            packed.select(&mut encoded, "", None);
            assert_eq!(plain.visible, order);
            assert_eq!(encoded.visible, order);
        }

        let dir = tempfile::tempdir()?;
        for (name, sheet, visible) in [
            (
                "plain",
                textflow_files::Sheet::json("k", "table", &records)?,
                plain.visible,
            ),
            ("packed", packed.sheet("k", "table")?, encoded.visible),
        ] {
            let ids = visible
                .into_iter()
                .filter(|&i| !records[i]["n"].is_f64() && records[i]["n"].is_number())
                .collect::<Vec<_>>();
            let selection = sheet.select_rows(&ids)?;
            let csv = dir.path().join(format!("{name}.csv"));
            let xlsx = dir.path().join(format!("{name}.xlsx"));
            textflow_files::write_csv(&selection, &csv)?;
            textflow_files::write_workbook(&[selection], &xlsx)?;
            for path in [csv, xlsx] {
                let table = textflow_files::read(&path, records.len())?;
                assert_eq!(
                    table.rows,
                    [5, 4, 1, 0, 2, 3].map(|i| vec![json!(records[i]["n"].to_string())])
                );
            }
        }
        Ok(())
    }

    #[test]
    fn matches_json_through_selection_and_mixed_stable_order() {
        let records=(0..10287).map(|i|{
            let q=[Value::Null,json!(false),json!(0),json!("13"),json!(1.0),json!(true),json!(-8000),json!(1),json!("组织")];
            json!({"title":format!("语料 Open №{}",i%500),"year":2014+i%9,"metric":q[i%q.len()],"term":if i%23==0{"环境"}else{"技术"}})
        }).collect::<Vec<_>>();
        let packed = Packed::decode(&serde_json::to_vec(&records).unwrap(), records.len()).unwrap();
        assert_eq!(
            packed.names().collect::<Vec<_>>(),
            ["title", "year", "metric", "term"]
        );
        assert_eq!(packed.row(records.len()), None);
        for (i, row) in records.iter().enumerate() {
            assert_eq!(packed.row(i).unwrap().to_string(), row.to_string());
        }
        let mut a = Selection {
            selected: Some(10200),
            ..Default::default()
        };
        let mut b = Selection {
            selected: a.selected,
            ..Default::default()
        };
        for (col, query, limit) in [
            ("title", "", None),
            ("metric", "", None),
            ("metric", "open", None),
            ("title", "语料", Some(9000)),
            ("year", "环", None),
            ("year", "2014", None),
            ("metric", "missing", None),
            ("term", "TRUE", Some(84)),
            ("title", "№2", None),
        ] {
            a.sort_by(col);
            b.sort_by(col);
            a.rebuild(
                &records[..limit.unwrap_or(records.len())],
                query,
                &[],
                |_| true,
            );
            packed.select(&mut b, query, limit);
            assert_eq!(a.selected, b.selected);
            assert!(a.visible == b.visible, "sort {col} and search {query}");
        }
    }

    #[test]
    fn undefined_comparisons_remain_last_in_both_sort_directions() {
        let records = vec![
            json!({"relative_ratio":null}),
            json!({"relative_ratio":0}),
            json!({"relative_ratio":2}),
        ];
        let packed = Packed::decode(&serde_json::to_vec(&records).unwrap(), records.len()).unwrap();
        let (mut a, mut b) = (Selection::default(), Selection::default());
        for expected in [[2, 1, 0], [1, 2, 0]] {
            a.sort_by("relative_ratio");
            b.sort_by("relative_ratio");
            a.rebuild(&records, "", &[], |_| true);
            packed.select(&mut b, "", None);
            assert_eq!(a.visible, expected);
            assert_eq!(b.visible, expected);
        }
    }

    #[test]
    fn never_silently_normalize_irregular_tables() {
        for cases in [
            r#"[{"a":1},{"b":1}]"#,
            r#"[{"a":1,"b":0},{"b":0,"a":1}]"#,
            r#"[{"a":{}},{"a":{}}]"#,
            r#"[{"a":-0.0},{"a":0.0}]"#,
            r#"[{"a":1},{"a":1,"a":2}]"#,
            r#"[1,2]"#,
            r#"[{"a":true}]"#,
        ] {
            assert!(Packed::decode(cases.as_bytes(), 2).is_none(), "{cases}");
        }
    }
}
