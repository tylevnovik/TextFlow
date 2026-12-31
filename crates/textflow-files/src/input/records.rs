//! Keep the document unit explicit and reproducible. In particular, a TXT
//! file's display name is not part of its language unless chosen as a field.
use super::{BatchHandler, Checkpoint, ReadOptions, Table};
use anyhow::{Context, Result, ensure};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, map::Entry};
use std::fmt;

/// Decode raw JSON without silently replacing duplicate object members.
/// Accepts the same JSON scalar types and preserves the source member order.
pub struct UniqueKeyJson(pub Value);

impl<'de> Deserialize<'de> for UniqueKeyJson {
    fn deserialize<D: de::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        JsonPath::Root.deserialize(decoder).map(Self)
    }
}

// Borrow the current path from the visitor stack. Format it only on error.
enum JsonPath<'a> {
    Root,
    Member(&'a JsonPath<'a>, &'a str),
    Index(&'a JsonPath<'a>, usize),
}

impl fmt::Display for JsonPath<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => out.write_str("$"),
            Self::Member(parent, key) => {
                let key = serde_json::to_string(key).map_err(|_| fmt::Error)?;
                write!(out, "{parent}[{key}]")
            }
            Self::Index(parent, index) => write!(out, "{parent}[{index}]"),
        }
    }
}

impl<'de> DeserializeSeed<'de> for JsonPath<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, decoder: D) -> Result<Value, D::Error> {
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for JsonPath<'_> {
    type Value = Value;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(JsonPath::Index(&self, values.len()))? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            match values.entry(key) {
                Entry::Vacant(entry) => {
                    let value = object.next_value_seed(JsonPath::Member(&self, entry.key()))?;
                    entry.insert(value);
                }
                Entry::Occupied(entry) => {
                    let key = serde_json::to_string(entry.key()).map_err(de::Error::custom)?;
                    return Err(de::Error::custom(format_args!(
                        "重复字段 {key}（对象路径 {self}）"
                    )));
                }
            }
        }
        Ok(Value::Object(values))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextUnit {
    #[default]
    File,
    Line,
    Paragraph,
    Separator,
}
impl TextUnit {
    pub(super) fn is_file(&self) -> bool {
        *self == Self::File
    }
}

impl ReadOptions {
    pub(super) fn validate_format(&self, ext: &str, sheet: bool) -> Result<()> {
        ensure!(
            ext == "txt"
                || (self.text_unit.is_file()
                    && self.text_separator.is_none()
                    && !self.filename_as_title),
            "仅 TXT 文件可以设置分篇和文件名选项"
        );
        if self.text_unit == TextUnit::Separator {
            ensure!(
                self.text_separator
                    .as_ref()
                    .is_some_and(|s| (1..=4096).contains(&s.len())),
                "请填写用于分篇的分隔符，最长 4096 字节"
            );
        } else {
            ensure!(self.text_separator.is_none(), "仅自定义分篇可设置分隔符");
        }
        ensure!(
            self.json_path.is_none() || ext == "json",
            "仅 JSON 文件可以设置记录路径"
        );
        ensure!(
            sheet || (!self.raw_numbers && self.code_widths.is_empty()),
            "仅 Excel 文件可以设置编号格式"
        );
        Ok(())
    }
}

pub(super) fn text(
    options: &ReadOptions,
    source: &str,
    title: String,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
    check: &Checkpoint,
) -> Result<Table> {
    let name = if options.filename_as_title {
        "title"
    } else {
        "file_name"
    };
    let mut t = Table::empty(vec![name.into(), "raw_text".into()])?;
    let mut emit = |part: &str| -> Result<()> {
        let part = if options.text_unit.is_file() {
            part
        } else {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            trimmed
        };
        if t.count < limit {
            t.rows.push(vec![title.clone().into(), part.into()]);
        }
        t.count += 1;
        t.flush_if_ready(&mut batch)
    };
    match options.text_unit {
        TextUnit::File => emit(source)?,
        TextUnit::Line => {
            for (n, line) in source.split(['\r', '\n']).enumerate() {
                check.row(n)?;
                emit(line)?;
            }
        }
        TextUnit::Paragraph => {
            // Keep the exact line endings inside a paragraph. A whitespace-only
            // line counts as a break, including on legacy CR-only inputs.
            let (mut start, mut offset) = (0, 0);
            for (n, line) in source.split_inclusive(['\r', '\n']).enumerate() {
                check.row(n)?;
                let end = offset + line.len();
                let crlf_tail =
                    line == "\n" && offset > 0 && source.as_bytes()[offset - 1] == b'\r';
                if !crlf_tail && line.trim().is_empty() {
                    emit(&source[start..offset])?;
                    start = end;
                }
                offset = end;
            }
            emit(&source[start..])?;
        }
        TextUnit::Separator => {
            let separator = options
                .text_separator
                .as_deref()
                .context("请填写分篇分隔符")?;
            for (n, part) in source.split(separator).enumerate() {
                check.row(n)?;
                emit(part)?;
            }
        }
    }
    Ok(t)
}

/// Suggest record arrays under object keys. Use a pointer when a key would
/// make dot notation ambiguous. Don't auto-expand arrays in a single record.
pub(super) fn paths(root: &Value) -> Vec<(String, usize)> {
    fn walk(
        value: &Value,
        keys: &mut Vec<String>,
        out: &mut Vec<(String, usize)>,
        remaining: &mut usize,
    ) {
        if keys.len() > 16 || out.len() >= 32 || *remaining == 0 {
            return;
        }
        *remaining -= 1;
        if let Some(arr) = value.as_array() {
            if !keys.is_empty() && arr.first().is_some_and(Value::is_object) {
                let path = if keys
                    .iter()
                    .any(|s| s.is_empty() || s.trim() != s || s.contains(['.', '/', '~', '$']))
                {
                    keys.iter()
                        .map(|s| format!("/{}", s.replace('~', "~0").replace('/', "~1")))
                        .collect()
                } else {
                    keys.join(".")
                };
                out.push((path, arr.len()));
            }
            return;
        }
        if let Some(map) = value.as_object() {
            for (k, v) in map {
                if *remaining == 0 || out.len() == 32 {
                    break;
                }
                if k.len() > 512 {
                    *remaining -= 1;
                    continue;
                }
                keys.push(k.to_owned());
                walk(v, keys, out, remaining);
                keys.pop();
            }
        }
    }
    let mut out = vec![];
    walk(root, &mut vec![], &mut out, &mut 2048);
    out
}

pub(super) fn select(root: &mut Value, path: Option<&str>) -> Result<Value> {
    let Some(path) = path.filter(|s| !s.is_empty() && *s != "$") else {
        return Ok(root.take());
    };
    ensure!(path.len() <= 16384, "JSON 记录路径过长");
    let pointer = if path.starts_with('/') {
        path.to_string()
    } else {
        path.strip_prefix("$.")
            .unwrap_or(path)
            .split('.')
            .map(|s| format!("/{}", s.replace('~', "~0").replace('/', "~1")))
            .collect()
    };
    let target = root
        .pointer_mut(&pointer)
        .with_context(|| format!("没有找到记录路径「{path}」，请在读取设置中选择对象数组"))?;
    ensure!(
        target.is_array() || target.is_object(),
        "「{path}」不是对象或记录数组，请更换路径"
    );
    Ok(target.take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{FileReader, read, visit};
    use std::fs;

    #[test]
    fn rejects_duplicate_json_fields_even_beyond_the_preview_or_selected_path() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("records.json");
        fs::write(&file, r#"{"text":"first","t\u0065xt":"last"}"#)?;
        let error = format!("{:#}", read(&file, 1).unwrap_err());
        assert!(
            error.contains(r#"重复字段 "text"（对象路径 $）"#),
            "{error}"
        );
        assert!(error.contains("line 1 column "), "{error}");

        fs::write(
            &file,
            "{\n\"selected\":[{\"text\":\"first\"}],\n\"more\":[{}, {\"a.b\":{\"year\":2021,\"year\":2023}}]\n}",
        )?;
        let mut reader = FileReader::new(ReadOptions {
            json_path: Some("selected".into()),
            ..Default::default()
        });
        let error = format!("{:#}", reader.read(&file, 1).unwrap_err());
        assert!(
            error.contains(r#"重复字段 "year"（对象路径 $["more"][1]["a.b"]）"#),
            "{error}"
        );
        assert!(error.contains("line 3 column "), "{error}");
        Ok(())
    }

    #[test]
    fn duplicate_jsonl_field_on_the_last_physical_line_prevents_all_batches() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("records.jsonl");
        fs::write(
            &file,
            format!(
                "\u{feff}\r\n{}\r\n{}",
                "{\"text\":\"hello\"}\r\n".repeat(520),
                r#"{"text":"last","meta":{"year":2021,"year":2023}}"#,
            ),
        )?;
        let preview = format!("{:#}", read(&file, 3).unwrap_err());
        let mut batches = 0;
        let import = visit(&file, |_| {
            batches += 1;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(batches, 0);
        assert_eq!(preview, format!("{import:#}"));
        assert!(preview.contains("JSONL 第 523 行"), "{preview}");
        assert!(
            preview.contains(r#"重复字段 "year"（对象路径 $["meta"]）"#),
            "{preview}"
        );
        Ok(())
    }

    #[test]
    fn valid_nested_json_retains_types_and_first_seen_column_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("records.json");
        fs::write(
            &file,
            r#"{"a.b":[{"z":{"z":true,"n":18446744073709551615},"a":-3,"b":null},
                       {"z":{"z":"other","n":1.25},"a":5,"late":[null,false]}]}"#,
        )?;
        let mut reader = FileReader::new(ReadOptions {
            json_path: Some("/a.b".into()),
            ..Default::default()
        });
        let table = reader.read(&file, 2)?;
        assert_eq!(table.fields, ["z", "a", "b", "late"]);
        assert_eq!(table.rows[0][0], serde_json::json!({"z":true,"n":u64::MAX}));
        assert_eq!(table.rows[0][1], -3);
        assert!(table.rows[0][2].is_null());
        assert_eq!(table.rows[1][0], serde_json::json!({"z":"other","n":1.25}));
        assert_eq!(table.rows[1][3], serde_json::json!([null, false]));
        assert_eq!(reader.record_paths, [("/a.b".into(), 2)]);
        Ok(())
    }
}
