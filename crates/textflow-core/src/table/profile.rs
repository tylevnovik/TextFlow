//! One pass over an archived table. All counts are over the complete table,
//! including rows predating a column. Never estimate frequencies from a preview.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, io::Read};
use textflow_compute::RunControl;

const MAX_COLUMNS: usize = 512;
const CATEGORIES: usize = 4096;
const MAX_CATEGORY_BYTES: usize = 4096;
const MAX_ENTRIES: usize = 131072;
const KEY_BUDGET: usize = 8 << 20;

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Column {
    pub name: String,
    pub meaning: Option<String>,
    pub missing: usize,
    pub absent: usize,
    pub nulls: usize,
    pub blanks: usize,
    pub numbers: usize,
    pub integers: usize,
    pub imprecise: usize,
    pub booleans: usize,
    pub text: usize,
    pub numeric_text: usize,
    pub structured: usize,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
    pub text_range: Option<(usize, usize)>,
    pub distinct: usize,
    pub exact: bool,
    /// Quoted (for text), bounded, display-only examples. Counts are exact.
    pub frequent: Vec<(String, usize)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Profile {
    pub run_id: String,
    pub result_key: String,
    pub artifact_id: String,
    pub rows: usize,
    pub columns: Vec<Column>,
    pub previous: Option<String>,
    pub baseline: Option<Box<Profile>>,
}

#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: usize,
}
struct Counter {
    data: Column,
    seen: usize,
    keys: HashMap<String, usize>,
    bytes: usize,
}
impl Counter {
    fn new(name: &str) -> Self {
        Self {
            data: Column {
                name: name.into(),
                exact: true,
                ..Default::default()
            },
            seen: 0,
            keys: HashMap::new(),
            bytes: 0,
        }
    }
    fn add(&mut self, v: &Value, budget: &mut Budget) {
        self.seen += 1;
        let d = &mut self.data;
        match v {
            Value::Null => {
                d.nulls += 1;
                return;
            }
            Value::String(s) if s.trim().is_empty() => {
                d.blanks += 1;
                return;
            }
            Value::String(s) => {
                d.text += 1;
                d.numeric_text += usize::from(s.trim().parse::<f64>().is_ok_and(f64::is_finite));
                let len = s.chars().count();
                let (a, b) = d.text_range.unwrap_or((len, len));
                d.text_range = Some((a.min(len), b.max(len)));
            }
            Value::Number(n) => {
                d.numbers += 1;
                let integer = n.is_i64() || n.is_u64();
                d.integers += usize::from(integer);
                if let Some(x) = n.as_f64().filter(|x| x.is_finite()) {
                    d.imprecise += usize::from(integer && x.abs() >= 9007199254740992.);
                    d.min = Some(d.min.map_or(x, |m| m.min(x)));
                    d.max = Some(d.max.map_or(x, |m| m.max(x)));
                    let previous = d.mean.unwrap_or(x);
                    let count = d.numbers as f64;
                    // Opposite extrema may have an infinite difference.
                    d.mean = Some(if x.is_sign_positive() == previous.is_sign_positive() {
                        previous + (x - previous) / count
                    } else {
                        previous * ((count - 1.) / count) + x / count
                    });
                }
            }
            Value::Bool(_) => d.booleans += 1,
            Value::Array(_) | Value::Object(_) => d.structured += 1,
        }
        if !d.exact {
            return;
        }
        // Arrays, objects and unbounded free text are not category dictionaries.
        let key = match v {
            Value::Array(_) | Value::Object(_) => None,
            Value::String(s) if s.len() > MAX_CATEGORY_BYTES => None,
            _ => Some(v.to_string()),
        };
        if let Some(key) = key {
            if let Some(hit) = self.keys.get_mut(&key) {
                *hit += 1;
                return;
            }
            if self.keys.len() < CATEGORIES
                && budget.entries < MAX_ENTRIES
                && budget.bytes + key.len() <= KEY_BUDGET
            {
                budget.entries += 1;
                budget.bytes += key.len();
                self.bytes += key.len();
                self.keys.insert(key, 1);
                return;
            }
        }
        d.exact = false;
        d.distinct = self.keys.len() + 1;
        budget.bytes -= self.bytes;
        budget.entries -= self.keys.len();
        self.keys = HashMap::new();
    }
    fn finish(mut self, count: usize) -> Column {
        let d = &mut self.data;
        d.absent = count - self.seen;
        d.missing = d.nulls + d.blanks + d.absent;
        if d.exact {
            d.distinct = self.keys.len();
            let mut keys = self
                .keys
                .into_iter()
                .filter(|(_, n)| *n > 1)
                .collect::<Vec<_>>();
            keys.sort_unstable_by(|(a, an), (b, bn)| bn.cmp(an).then(a.cmp(b)));
            d.frequent = keys
                .into_iter()
                .take(3)
                .map(|(v, n)| {
                    let v = if v.chars().count() > 60 {
                        format!("{}…", v.chars().take(59).collect::<String>())
                    } else {
                        v
                    };
                    (v, n)
                })
                .collect();
        }
        self.data
    }
}

#[derive(Default)]
struct Scan {
    index: HashMap<String, usize>,
    counters: Vec<Counter>,
}
impl Scan {
    fn slot(&mut self, key: &str) -> Result<usize> {
        if let Some(&i) = self.index.get(key) {
            return Ok(i);
        }
        let index = self.counters.len();
        ensure!(
            index < MAX_COLUMNS && !key.is_empty() && key.len() <= 1024,
            "统计最多支持 {MAX_COLUMNS} 列，每个列名需在 1 到 1024 字节之间"
        );
        self.index.insert(key.into(), index);
        self.counters.push(Counter::new(key));
        Ok(index)
    }
}
pub(crate) fn scan(
    reader: impl Read,
    header: &Value,
    count: usize,
    control: &RunControl,
    progress: &mut dyn FnMut(usize),
) -> Result<Vec<Column>> {
    control.check()?;
    let schema = crate::views::Schema::archive(header);
    let mut scan = Scan::default();
    for k in &schema.columns {
        scan.slot(k)?;
    }
    let mut budget = Budget::default();
    let actual = super::stream::scan(
        reader,
        control,
        |pos, row: serde_json::Map<String, Value>| {
            ensure!(pos < count, "归档数据超过记录的行数");
            if pos.is_multiple_of(8192) {
                control.check_memory_now()?;
                progress(pos);
            }
            for (k, v) in row {
                let i = scan.slot(&k)?;
                scan.counters[i].add(&v, &mut budget);
            }
            Ok(())
        },
    )?;
    ensure!(actual == count, "归档实际行数少于记录的行数");
    Ok(scan
        .counters
        .into_iter()
        .map(|s| {
            let mut col = s.finish(count);
            col.meaning = schema.measures.get(&col.name).map(|m| m.explanation());
            col
        })
        .collect())
}
#[cfg(test)]
mod tests;
