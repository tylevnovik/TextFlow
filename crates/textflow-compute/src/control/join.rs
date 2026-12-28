//! Equi-join preserving input order and all matches, including duplicates.
//! Build the smaller key index for full joins; left/right joins preserve the
//! driving table's order. A connected but empty port never falls back to data
//! from another branch.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap, HashSet},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum JoinKind {
    #[default]
    Inner,
    Left,
    Right,
    Outer,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Join {
    pub left_artifact: String,
    pub right_artifact: String,
    pub join_keys: Vec<String>,
    pub join_keys_text: String,
    pub join_type: JoinKind,
}
fn cmp(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Greater,
        (_, Value::Null) => Ordering::Less,
        (Value::Number(x), Value::Number(y)) => x
            .as_f64()
            .partial_cmp(&y.as_f64())
            .unwrap_or(Ordering::Equal),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        _ => a.to_string().cmp(&b.to_string()),
    }
}
fn columns<'a>(table: &'a [Value], keys: &[&'a str]) -> BTreeSet<&'a str> {
    // A rowless input carries no schema. The join keys are known from the
    // configuration and must still be emitted for unmatched right rows.
    if table.is_empty() {
        return keys.iter().copied().collect();
    }
    table
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|r| r.keys().map(String::as_str))
        .collect()
}
fn key<'a>(row: &'a Value, keys: &[&str]) -> Vec<&'a Value> {
    keys.iter().map(|&name| &row[name]).collect()
}
impl Join {
    pub fn apply(&self, left: &[Value], right: &[Value]) -> Result<Vec<Value>> {
        let mut keys = self
            .join_keys
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if keys.is_empty() {
            keys = self
                .join_keys_text
                .split([',', '，', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
        }
        let unique = keys.iter().copied().collect::<HashSet<_>>();
        ensure!(
            !keys.is_empty() && unique.len() == keys.len(),
            "连接键不能为空或重复"
        );
        let empty = match self.join_type {
            JoinKind::Inner => left.is_empty() || right.is_empty(),
            JoinKind::Left => left.is_empty(),
            JoinKind::Right => right.is_empty(),
            JoinKind::Outer => left.is_empty() && right.is_empty(),
        };
        if empty {
            return Ok(vec![]);
        }
        let (lc, rc) = (columns(left, &keys), columns(right, &keys));
        for name in &keys {
            ensure!(
                lc.contains(name) && rc.contains(name),
                "两张输入表都需要连接字段「{name}」"
            );
        }
        let mut occupied = lc
            .clone()
            .into_iter()
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        let mut right_cols = Vec::new();
        for &name in &rc {
            if unique.contains(name) {
                continue;
            }
            let mut out = name.to_string();
            if lc.contains(name) {
                out.push_str("_right");
            }
            ensure!(
                occupied.insert(out.clone()),
                "同名列「{out}」冲突，请调整输入表"
            );
            right_cols.push((name, out));
        }
        let mut out = vec![];
        let reversed = self.join_type == JoinKind::Right
            || self.join_type == JoinKind::Outer && left.len() < right.len();
        let (main, indexed) = if reversed {
            (right, left)
        } else {
            (left, right)
        };
        let mut index = HashMap::<Vec<&Value>, Vec<usize>>::new();
        for (i, row) in indexed.iter().enumerate() {
            index.entry(key(row, &keys)).or_default().push(i);
        }
        let mut used = vec![false; indexed.len()];
        let mut emit = |a: Option<&Value>, b: Option<&Value>| {
            let (a, b) = if reversed { (b, a) } else { (a, b) };
            let mut row = Map::new();
            for &name in &lc {
                let src = if unique.contains(name) { a.or(b) } else { a };
                row.insert(
                    name.to_owned(),
                    src.map_or(Value::Null, |v| v[name].clone()),
                );
            }
            for (name, alias) in &right_cols {
                row.insert(alias.clone(), b.map_or(Value::Null, |v| v[*name].clone()));
            }
            out.push(Value::Object(row));
        };
        for a in main {
            if let Some(ids) = index.get(&key(a, &keys)) {
                for &i in ids {
                    used[i] = true;
                    emit(Some(a), Some(&indexed[i]));
                }
            } else if self.join_type != JoinKind::Inner {
                emit(Some(a), None);
            }
        }
        if self.join_type == JoinKind::Outer {
            for (i, b) in indexed.iter().enumerate() {
                if !used[i] {
                    emit(None, Some(b));
                }
            }
            out.sort_by(|a, b| {
                keys.iter()
                    .map(|&k| cmp(&a[k], &b[k]))
                    .find(|s| !s.is_eq())
                    .unwrap_or(Ordering::Equal)
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_input_preserves_the_requested_side_and_composite_keys() -> Result<()> {
        let rows = [
            json!({"term":"b","year":2024,"count":3}),
            json!({"term":"a","year":2025,"count":4}),
            json!({"term":"a","year":2024,"count":1}),
            json!({"term":"a","year":2024,"count":2}),
        ];
        let sorted = [&rows[2], &rows[3], &rows[1], &rows[0]];
        for kind in [
            JoinKind::Inner,
            JoinKind::Left,
            JoinKind::Right,
            JoinKind::Outer,
        ] {
            let cfg = Join {
                join_type: kind,
                join_keys: vec!["term".into(), "year".into()],
                ..Default::default()
            };
            assert!(cfg.apply(&[], &[])?.is_empty());
            let left = cfg.apply(&rows, &[])?;
            let right = cfg.apply(&[], &rows)?;
            match kind {
                JoinKind::Left => assert_eq!(left, rows),
                JoinKind::Right => assert_eq!(right, rows),
                JoinKind::Outer => {
                    assert_eq!(left.iter().collect::<Vec<_>>(), sorted);
                    assert_eq!(right, left);
                }
                JoinKind::Inner => {}
            }
            if matches!(kind, JoinKind::Inner | JoinKind::Right) {
                assert!(left.is_empty());
            }
            if matches!(kind, JoinKind::Inner | JoinKind::Left) {
                assert!(right.is_empty());
            }
        }
        let invalid = Join {
            join_type: JoinKind::Outer,
            join_keys_text: "missing".into(),
            ..Default::default()
        };
        assert!(invalid.apply(&rows, &[]).is_err());
        assert!(invalid.apply(&[], &rows).is_err());
        Ok(())
    }

    #[test]
    fn duplicate_nested_pairs_outer_fill_and_invalid_keys() -> Result<()> {
        let left = [
            json!({"id":3,"w":5}),
            json!({"id":3,"w":6}),
            json!({"id":2,"w":7}),
        ];
        let right = [
            json!({"id":3,"w":-1}),
            json!({"id":3,"w":-2}),
            json!({"id":1,"w":0}),
        ];
        let mut cfg = Join {
            join_keys_text: "id".into(),
            ..Default::default()
        };
        assert_eq!(cfg.apply(&left, &right)?.len(), 4);
        cfg.join_type = JoinKind::Outer;
        let r = cfg.apply(&left, &right)?;
        assert_eq!(r.len(), 6);
        assert_eq!(r[0], json!({"id":1,"w":null,"w_right":0}));
        assert_eq!(r[1], json!({"id":2,"w":7,"w_right":null}));
        assert_eq!(r[3], json!({"id":3,"w":5,"w_right":-2}));
        cfg.join_type = JoinKind::Right;
        assert_eq!(cfg.apply(&left, &right)?[1]["w"], 6);
        cfg.join_type = JoinKind::Left;
        assert_eq!(cfg.apply(&left, &right)?[4]["id"], 2);
        cfg.join_keys_text = "missing".into();
        assert!(cfg.apply(&left, &right).is_err());
        Ok(())
    }
}
