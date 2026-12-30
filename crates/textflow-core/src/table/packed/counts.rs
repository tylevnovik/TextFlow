//! Join counts directly from saved JSON into compact columns. Consume one
//! source payload at a time, retaining only interned keys and two counts.
use super::{Column, Packed, RandomState, Values, runtime};
use anyhow::{Context, Result, ensure};
use indexmap::{IndexMap, IndexSet};
use rayon::prelude::*;
use serde::{
    Deserialize, Serialize,
    de::{self, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{borrow::Cow, cmp::Reverse, fmt};

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Changes {
    #[default]
    All,
    Different,
    Left,
    Right,
    Increased,
    Decreased,
    Same,
}
impl Changes {
    pub const OPTIONS: [Self; 7] = [
        Self::All,
        Self::Different,
        Self::Left,
        Self::Right,
        Self::Increased,
        Self::Decreased,
        Self::Same,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Different => "有变化",
            Self::Left => "仅左表",
            Self::Right => "仅右表",
            Self::Increased => "增加",
            Self::Decreased => "减少",
            Self::Same => "相同",
        }
    }
    pub(super) fn includes(self, label: &str) -> bool {
        match self {
            Self::All => true,
            Self::Different => label != Self::Same.label(),
            _ => self.label() == label,
        }
    }
    fn of([left, right]: [i64; 2]) -> Self {
        match (left, right) {
            (0, _) => Self::Right,
            (_, 0) => Self::Left,
            (a, b) if b > a => Self::Increased,
            (a, b) if b < a => Self::Decreased,
            _ => Self::Same,
        }
    }
}

#[derive(Clone, Copy)]
enum Key {
    Term,
    Document,
    Year,
    Pair,
}
impl Key {
    fn columns(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Term => ("term", None),
            Self::Document => ("term", Some("doc_id")),
            Self::Year => ("term", Some("year")),
            Self::Pair => ("term_a", Some("term_b")),
        }
    }
}

type Strings = IndexSet<String, RandomState>;
type Years = IndexSet<i64, RandomState>;
type Joined = IndexMap<[u32; 2], [i64; 2], RandomState>;

pub(crate) struct Counts {
    kind: Key,
    first: Strings,
    second: Strings,
    years: Years,
    entries: Joined,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Source<'a> {
    #[serde(borrow)]
    term: Cow<'a, str>,
    #[serde(borrow)]
    term_a: Cow<'a, str>,
    #[serde(borrow)]
    term_b: Cow<'a, str>,
    #[serde(borrow)]
    doc_id: Cow<'a, str>,
    tf: i64,
    term_count_in_doc: i64,
    tf_in_year: i64,
    year: Value,
    cooccurrence_count: i64,
}
fn intern(pool: &mut Strings, text: &str) -> Result<u32> {
    ensure!(!text.is_empty(), "对照键缺失");
    let id = pool
        .get_index_of(text)
        .unwrap_or_else(|| pool.insert_full(text.to_owned()).0);
    u32::try_from(id).context("词表过大")
}
fn intern_year(pool: &mut Years, year: i64) -> Result<u32> {
    let (id, _) = pool.insert_full(year);
    u32::try_from(id).context("年份范围过大")
}

struct Side<'a>(&'a mut Counts, usize);
impl<'de> Visitor<'de> for Side<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a count table")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<usize, A::Error> {
        let mut count = 0;
        while let Some(row) = seq.next_element::<Source<'de>>()? {
            self.0.add(self.1, row).map_err(de::Error::custom)?;
            count += 1;
        }
        Ok(count)
    }
}

impl Counts {
    pub fn new(base: &str) -> Result<Self> {
        let kind = match base {
            "frequency_table" => Key::Term,
            "term_document_table" => Key::Document,
            "term_year_table" => Key::Year,
            "cooccurrence_table" => Key::Pair,
            _ => anyhow::bail!("仅支持词频、词项与文档、词项与年份和共现表之间的同类对照"),
        };
        Ok(Self {
            kind,
            first: Default::default(),
            second: Default::default(),
            years: Default::default(),
            entries: Default::default(),
        })
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read(&mut self, side: usize, bytes: &[u8], expected: usize) -> Result<()> {
        use serde::Deserializer;
        ensure!(side < 2, "结果对照需要两张表");
        let mut reader = serde_json::Deserializer::from_slice(bytes);
        let count = reader.deserialize_seq(Side(self, side))?;
        reader.end()?;
        ensure!(count == expected, "归档行数不符");
        Ok(())
    }
    pub fn read_reader<R: std::io::Read>(
        &mut self,
        side: usize,
        input: R,
        expected: usize,
    ) -> Result<()> {
        use serde::Deserializer;
        ensure!(side < 2, "结果对照需要两张表");
        let mut reader = serde_json::Deserializer::from_reader(input);
        let count = reader.deserialize_seq(Side(self, side))?;
        reader.end()?;
        ensure!(count == expected, "归档行数不符");
        Ok(())
    }
    fn add(&mut self, side: usize, row: Source<'_>) -> Result<()> {
        let (a, b, n) = match self.kind {
            Key::Term => (&*row.term, 0, row.tf),
            Key::Year => (
                &*row.term,
                intern_year(&mut self.years, row.year.as_i64().context("缺少年份")?)?,
                row.tf_in_year,
            ),
            Key::Document => (
                &*row.term,
                intern(&mut self.second, &row.doc_id)?,
                row.term_count_in_doc,
            ),
            Key::Pair => {
                let (mut a, mut b) = (&*row.term_a, &*row.term_b);
                ensure!(a != b, "无法对照相同词项组成的共现对");
                if a > b {
                    std::mem::swap(&mut a, &mut b)
                }
                (a, intern(&mut self.second, b)?, row.cooccurrence_count)
            }
        };
        // All four native tables only publish positive counts. The zero
        // sentinel means absent, never an observed count or a numeric delta.
        ensure!(n > 0, "记录缺少有效的正整数计数");
        let key = [intern(&mut self.first, a)?, b];
        let counts = self.entries.entry(key).or_default();
        ensure!(counts[side] == 0, "同一侧有重复计数键，请核对归档");
        counts[side] = n;
        Ok(())
    }

    pub fn finish(self) -> (Packed, Value) {
        let Self {
            kind,
            first,
            second,
            years,
            entries,
        } = self;
        let n = entries.len();
        let mut pairs = entries.into_iter().collect::<Vec<_>>();
        // Stable ties follow encounter order, even with parallel sorting.
        let order = |&(_, [l, r]): &([u32; 2], [i64; 2])| {
            if l == r {
                (2, Reverse(l))
            } else if l == 0 || r == 0 {
                (1, Reverse(l.max(r)))
            } else {
                (0, Reverse((r - l).abs()))
            }
        };
        if n >= 8192 && runtime::threads() > 1 {
            runtime::install(|| pairs.par_sort_by_key(order))
        } else {
            pairs.sort_by_key(order)
        }
        let (first_key, second_key) = kind.columns();
        let make_strings = |key: &str, pool: Strings, index: usize| {
            Column::new(
                key.to_owned(),
                pool.into_iter().map(Value::String).collect(),
                pairs.iter().map(|p| p.0[index]).collect(),
            )
        };
        let mut columns = vec![make_strings(first_key, first, 0)];
        if let Some(key) = second_key {
            if matches!(kind, Key::Year) {
                columns.push(Column::new(
                    key.to_owned(),
                    years.into_iter().map(Value::from).collect(),
                    pairs.iter().map(|p| p.0[1]).collect(),
                ));
            } else {
                columns.push(make_strings(key, second, 1));
            }
        }
        let mut totals = [0usize; Changes::OPTIONS.len()];
        let mut append = |name: &str, generate: &mut dyn FnMut([i64; 2]) -> Value| {
            let mut dict = Values::default();
            let codes = pairs
                .iter()
                .map(|p| dict.insert_full(generate(p.1)).0 as u32)
                .collect();
            columns.push(Column::new(
                name.to_owned(),
                dict.into_iter().collect(),
                codes,
            ));
        };
        for (side, name) in ["left_count", "right_count"].into_iter().enumerate() {
            append(name, &mut |c| {
                if c[side] == 0 {
                    Value::Null
                } else {
                    Value::from(c[side])
                }
            });
        }
        append("count_delta", &mut |[l, r]| {
            if l == 0 || r == 0 {
                Value::Null
            } else {
                Value::from(r - l)
            }
        });
        append("count_change", &mut |c| {
            let change = Changes::of(c);
            totals[change as usize] += 1;
            Value::from(change.label())
        });
        totals[Changes::All as usize] = n;
        totals[Changes::Different as usize] = n - totals[Changes::Same as usize];
        let summary = Changes::OPTIONS
            .into_iter()
            .map(|kind| (kind.label().to_owned(), Value::from(totals[kind as usize])))
            .collect();
        (Packed { columns, count: n }, Value::Object(summary))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unordered_pairs_missing_rows_and_signed_deltas() -> Result<()> {
        let mut c = Counts::new("cooccurrence_table")?;
        c.read(0,br#"[{"term_a":"beta","term_b":"alpha","cooccurrence_count":9},{"term_a":"delta","term_b":"new","cooccurrence_count":8}]"#,2)?;
        c.read(1,br#"[{"term_a":"alpha","term_b":"beta","cooccurrence_count":3},{"term_a":"new","term_b":"gamma","cooccurrence_count":1}]"#,2)?;
        let (t, meta) = c.finish();
        assert_eq!(meta["有变化"], 3);
        assert_eq!(meta["减少"], 1);
        assert_eq!(t.len(), 3);
        assert_eq!(t.cell(0, "count_delta"), -6);
        assert_eq!(t.cell(0, "term_a"), "alpha");
        for i in [1, 2] {
            assert!(t.cell(i, "count_delta").is_null())
        }
        let mut s = super::super::Selection::default();
        t.select_changes(&mut s, "new", None, Changes::Left);
        assert_eq!(s.visible, [1]);
        assert_eq!(s.selected, Some(1));
        t.select_changes(&mut s, "beta", None, Changes::Right);
        assert!(s.visible.is_empty());
        assert!(s.selected.is_none());
        Ok(())
    }

    #[test]
    fn keys_include_year_or_document_and_do_not_hide_duplicates() -> Result<()> {
        let mut c = Counts::new("term_year_table")?;
        let y =
            br#"[{"term":"a","year":2018,"tf_in_year":1},{"term":"a","year":2024,"tf_in_year":3}]"#;
        for side in 0..2 {
            c.read(side, y, 2)?;
        }
        let (t, s) = c.finish();
        assert_eq!(s["相同"], 2);
        assert_eq!(t.cell(0, "year"), 2024);
        let mut c = Counts::new("term_document_table")?;
        let doc = br#"[{"term":"a","doc_id":"B","term_count_in_doc":3,"year":""}]"#;
        c.read(0, doc, 1)?;
        assert!(c.read(0, doc, 1).is_err());
        let mut c = Counts::new("frequency_table")?;
        assert!(c.read(0, br#"[{"term":"test","tf":0}]"#, 1).is_err());
        let mut c = Counts::new("frequency_table")?;
        c.read(0, br#"[]"#, 0)?;
        c.read(1, br#"[{"term":"a\u0026b","tf":2}]"#, 1)?;
        let (t, _) = c.finish();
        assert_eq!(t.cell(0, "term"), "a&b");
        assert!(t.cell(0, "left_count").is_null());
        assert!(Counts::new("untrusted").is_err());
        Ok(())
    }
}
