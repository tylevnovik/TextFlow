//! Keep the document unit explicit and reproducible. In particular, a TXT
//! file's display name is not part of its language unless chosen as a field.
use super::{BatchHandler, Checkpoint, ReadOptions, Table};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
