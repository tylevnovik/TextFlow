//! Validate each row while decoding. In particular, an 8 MiB guest response
//! full of tiny arrays must not allocate a recursively expanded JSON tree.
use super::{MAX_COLUMNS, MAX_ROWS};
use serde::{
    Deserialize, Deserializer,
    de::{self, Error as _, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};
use std::{collections::BTreeSet, fmt};

const MAX_CELLS: usize = 500_000;

pub(super) fn decode(bytes: &[u8]) -> anyhow::Result<Vec<Value>> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let rows = de.deserialize_any(Output)?;
    de.end()?;
    Ok(rows)
}

struct Output;
impl<'de> Visitor<'de> for Output {
    type Value = Vec<Value>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("插件应返回 JSON 对象数组")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        if map.next_key::<String>()?.as_deref() == Some("error") {
            let message = map.next_value::<String>()?;
            return Err(A::Error::custom(format!(
                "插件报告错误：{}",
                message.chars().take(500).collect::<String>()
            )));
        }
        Err(A::Error::custom("插件应返回 JSON 对象数组"))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut out = vec![];
        let mut names = BTreeSet::new();
        let mut cells = 0;
        while let Some(Row(row)) = seq.next_element()? {
            if out.len() >= MAX_ROWS {
                return Err(A::Error::custom("插件输出不可超过 100000 行"));
            }
            cells += row.len();
            if cells > MAX_CELLS {
                return Err(A::Error::custom("插件输出不可超过 50 万个单元格"));
            }
            for name in row.keys() {
                if !names.contains(name) {
                    names.insert(name.clone());
                }
                if names.len() > MAX_COLUMNS {
                    return Err(A::Error::custom("插件输出超过 128 列"));
                }
            }
            out.push(Value::Object(row));
        }
        Ok(out)
    }
}

struct Row(Map<String, Value>);
struct Fields;
impl<'de> Deserialize<'de> for Row {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_map(Fields)
    }
}
impl<'de> Visitor<'de> for Fields {
    type Value = Row;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("插件每行应为对象")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Row, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if key.trim().is_empty() || key.len() > 160 || key.contains(char::is_control) {
                return Err(A::Error::custom("插件列名为空、过长或含控制字符"));
            }
            if out.len() >= MAX_COLUMNS {
                return Err(A::Error::custom("插件输出超过 128 列"));
            }
            let Cell(value) = map.next_value()?;
            if out.insert(key, value).is_some() {
                return Err(A::Error::custom("插件同一行含重复列名"));
            }
        }
        if out.is_empty() {
            return Err(A::Error::custom("插件输出含空行"));
        }
        Ok(Row(out))
    }
}

struct Cell(Value);
struct Scalar;
impl<'de> Deserialize<'de> for Cell {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(Scalar)
    }
}
impl Visitor<'_> for Scalar {
    type Value = Cell;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("插件的列值仅支持文本、数字、布尔值与空值")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Cell, E> {
        Ok(Cell(v.into()))
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Cell, E> {
        Ok(Cell(v.into()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Cell, E> {
        Ok(Cell(v.into()))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Cell, E> {
        Ok(Cell(v.into()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Cell, E> {
        Ok(Cell(v.into()))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Cell, E> {
        Ok(Cell(Value::Null))
    }
}
