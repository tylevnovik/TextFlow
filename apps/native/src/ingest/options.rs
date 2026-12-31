//! Only keep per-file controls in the transient import draft. Column mapping
//! templates remain reusable across machines and unrelated source files.
use super::*;
use crate::corpus::Import;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

const ENCODINGS: &[(&str, &str)] = &[
    ("auto", "自动识别"),
    ("utf-8", "UTF-8"),
    ("gb18030", "GB18030（兼容 GBK）"),
    ("big5", "Big5"),
    ("windows-1252", "Windows-1252"),
    ("utf-16le", "UTF-16 LE"),
    ("utf-16be", "UTF-16 BE"),
];
const DELIMITERS: &[(&str, &str)] = &[
    ("auto", "自动识别"),
    ("comma", "逗号"),
    ("tab", "制表符"),
    ("semicolon", "分号"),
    ("pipe", "竖线"),
];
const UNITS: &[(&str, &str)] = &[
    ("file", "整个文件算一篇"),
    ("line", "每个非空行算一篇"),
    ("paragraph", "空行之间的文字算一篇"),
    ("separator", "按自定义分隔符分篇"),
];
fn choice(key: &str, title: &str, init: &Value, options: &[(&str, &str)]) -> Item {
    Item::pick(
        key,
        title,
        init[key].as_str().unwrap_or("auto"),
        options
            .iter()
            .map(|(id, name)| ((*id).into(), (*name).into()))
            .collect(),
    )
}
fn setting(options: &Value, compact: bool) -> String {
    let mut parts = vec![];
    if let Some(name) = options["worksheet"].as_str() {
        parts.push(if compact {
            clip(name, 16)
        } else {
            format!("工作表「{name}」")
        });
    }
    match field(options, "encoding") {
        "" | "auto" => {}
        "big5" => parts.push("Big5".into()),
        other => parts.push(other.to_uppercase()),
    }
    if let Some((_, label)) = DELIMITERS[1..]
        .iter()
        .find(|(id, _)| *id == field(options, "delimiter"))
    {
        parts.push((*label).into());
    }
    if let Some(h) = options["header_row"].as_u64() {
        parts.push(format!("表头 {h}"));
    }
    if let Some((_, label)) = UNITS
        .iter()
        .find(|(id, _)| *id == field(options, "text_unit"))
    {
        parts.push((*label).into());
    }
    if options["filename_as_title"] == true {
        parts.push("文件名列为 title".into());
    }
    if let Some(path) = options["json_path"].as_str() {
        parts.push(format!(
            "记录路径 {}",
            if compact { clip(path, 24) } else { path.into() }
        ));
    }
    if options["raw_numbers"] == true {
        parts.push("按存储数值".into());
    }
    if let Some(widths) = options["code_widths"].as_object() {
        parts.push(if compact {
            format!("{} 列补零", widths.len())
        } else {
            format!(
                "编号补零 {}",
                widths
                    .iter()
                    .map(|(name, n)| format!("{name}={n}"))
                    .collect::<Vec<_>>()
                    .join("，")
            )
        });
    }
    parts.join(" · ")
}

pub(super) fn is_text(sample: &Value) -> bool {
    Path::new(field(sample, "path"))
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("txt"))
}

/// Use the actual mapped sources. A TXT file has synthetic columns whose
/// names must remain available in the raw preview for custom mappings.
pub(crate) fn source_fields(sample: &Value, example: &Value) -> String {
    let txt = is_text(sample);
    rows(&example["text_sources"])
        .iter()
        .map(|key| match (txt, key.as_str()) {
            (true, Some("raw_text")) => "文件内容".to_owned(),
            (true, Some("file_name" | "title")) => "文件名".to_owned(),
            _ => string(key),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Show consequences before opening the settings. File names are still used
/// as display labels, and a root JSON object is not always the record unit.
pub(super) fn reading_note(sample: &Value) -> Option<String> {
    let config = &sample["reader"]["options"];
    let ext = Path::new(field(sample, "path"))
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" => {
            let unit = UNITS
                .iter()
                .find(|(id, _)| *id == field(config, "text_unit"))
                .unwrap_or(&UNITS[0])
                .1;
            let Some(example) = rows(&sample["examples"]).first() else {
                return Some(format!("{unit}。没有读到记录，请检查文件内容和分篇设置。"));
            };
            let sources = rows(&example["text_sources"]);
            let name_in_body = sources.iter().any(|s| s == "file_name" || s == "title");
            let content_in_body = sources.iter().any(|s| s == "raw_text");
            let body = match (name_in_body, content_in_body) {
                (true, true) => "首条正文同时包含文件名和文件内容",
                (true, false) => {
                    "首条正文只有文件名。要分析文件内容，请在「字段映射与正文」加入 raw_text"
                }
                (false, true) => "首条正文只取文件内容",
                (false, false) => "首条正文为空，请核对文件内容及正文列 raw_text",
            };
            // The reader option names a header. A custom template can map
            // either header to title or keywords independently of the body.
            let extra = &example["mapped"]["extra_metadata"];
            let title = match field(extra, "_title_field") {
                "file_name" | "title" => "文件名已映射为标题，启用标题来源时可参与关键词提取",
                "raw_text" => "文件内容已映射为标题",
                _ => "文件名用于显示，不作为标题参与关键词提取",
            };
            let keywords = match field(extra, "_keyword_field") {
                "file_name" | "title" => "文件名也已映射为导入关键词。",
                "raw_text" => "文件内容已映射为导入关键词。",
                _ => "",
            };
            Some(format!(
                "{unit}。{body}。{title}。{keywords}在「读取设置」更改分篇。"
            ))
        }
        "json" if !rows(&sample["record_paths"]).is_empty() && config["json_path"].is_null() => {
            let hint = &sample["record_paths"][0];
            Some(format!(
                "当前按最外层读取。发现「{}」含 {} 条记录，在「读取设置」中选择记录路径。",
                clip(&string(&hint[0]), 68),
                hint[1]
            ))
        }
        "xls" | "xlsx" => rows(&sample["format_examples"])
            .first()
            .map(|s| format!("{}。可在「读取设置」调整。", string(s))),
        _ => None,
    }
}
pub(crate) fn source_detail(src: &Value) -> String {
    let mut lines = String::new();
    let settings = setting(&src["reader"], false);
    if !settings.is_empty() {
        lines.push('\n');
        lines.push_str(&settings);
    }
    if let Some(hash) = src["sha256"].as_str() {
        let hex = hash.strip_prefix("sha256:").unwrap_or(hash);
        lines.push_str("\nSHA-256  ");
        lines.push_str(hex);
    }
    lines
}
pub(super) fn label(sample: &Value, wide: bool) -> String {
    let actual = setting(&sample["reader"]["options"], true);
    let rows = sample["count"].as_u64().unwrap_or_default();
    if sample["error"].is_string() {
        return "读取失败".into();
    }
    let n = crate::model::rows(&sample["examples"]).len();
    let summary = if n == 0 || rows <= n as u64 {
        format!("{rows} 条")
    } else {
        format!("{rows} 条 · 预览前 {n} 条")
    };
    if actual.is_empty() {
        return summary;
    }
    if wide {
        format!("{summary}      {actual}")
    } else {
        format!("{rows} 条 · {actual}")
    }
}

/// Positions of fields with free-form names (including whitespace) must not
/// be inferred from labels or passed through text normalization.
fn form_options(values: &Value) -> Result<Value> {
    let mut options = json!({});
    for key in [
        "encoding",
        "delimiter",
        "worksheet",
        "json_path",
        "text_unit",
    ] {
        if let Some(value) = values[key].as_str().filter(|s| !s.is_empty()) {
            options[key] = value.into();
        }
    }
    if values["text_unit"] == "separator" {
        let raw = field(values, "text_separator");
        ensure!(
            !raw.is_empty() && raw.len() <= 4096,
            "请填写分隔符，最长 4096 字节"
        );
        options["text_separator"] = raw.into();
    }
    for flag in ["filename_as_title", "raw_numbers"] {
        if values[flag] == true {
            options[flag] = true.into();
        }
    }
    let mut widths = std::collections::BTreeMap::new();
    for line in field(values, "code_widths")
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let (name, width) = line
            .rsplit_once('=')
            .context("每行填写列名和位数，例如 编号=5")?;
        let width = width
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=128).contains(n))
            .context("补零位数应为 1 至 128 的整数")?;
        ensure!(
            !name.trim().is_empty() && widths.insert(name, width).is_none(),
            "请核对补零列名，不能留空或重复"
        );
    }
    if !widths.is_empty() {
        options["code_widths"] = json!(widths);
    }
    let raw = field(values, "header_row").trim();
    if !raw.is_empty() {
        let index = raw
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1_048_576).contains(n))
            .context("表头行请填写 1 至 1048576 的整数，或留空自动选择")?;
        options["header_row"] = index.into();
    }
    Ok(options)
}
impl Import {
    pub(crate) fn confirmation(&self) -> Result<Value> {
        let items = rows(&self.preview["samples"]);
        ensure!(
            self.active && !self.stale && !items.is_empty() && items.len() == self.paths.len(),
            "请重新预览所选文件"
        );
        let mut request = self.request();
        if items
            .iter()
            .all(|item| item["plans"][self.mode().key()]["kept"].is_number())
        {
            let stats = items
                .iter()
                .map(|item| {
                    let mut plan = item["plans"][self.mode().key()].clone();
                    if let Some(obj) = plan.as_object_mut() {
                        obj.retain(|_, v| v.is_number());
                    }
                    plan
                })
                .collect::<Vec<_>>();
            request["expected_plans"] = stats.into();
        }
        ensure!(
            items.iter().all(|item| !item["error"].is_string()),
            "请先修正读取失败的文件"
        );
        if items.iter().any(|item| item["reader"].is_object()) {
            let mut readers = Vec::with_capacity(items.len());
            for (item, path) in items.iter().zip(&self.paths) {
                let reader = &item["reader"];
                ensure!(
                    reader["path"] == json!(path) && reader["sha256"].is_string(),
                    "文件选择与预览不一致，请重新预览"
                );
                readers.push(reader);
            }
            request["previewed"] = true.into();
            request["readers"] = json!(readers);
        } else {
            ensure!(
                self.readers.is_empty(),
                "此预览不支持自定义读取，请重新选择文件"
            );
        }
        Ok(request)
    }
    fn revise_reader(&mut self, index: usize, values: &Value) -> Result<()> {
        let items = rows(&self.preview["samples"]);
        ensure!(
            self.active && index < items.len() && items.len() == self.paths.len(),
            "请重新选择文件"
        );
        let mut readers = items
            .iter()
            .map(|s| json!({"path":s["path"],"options":s["requested"]}))
            .collect::<Vec<_>>();
        readers[index]["options"] = form_options(values)?;
        self.readers = readers;
        Ok(())
    }
}
impl Studio {
    pub(crate) fn source_options_form(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sample) = rows(&self.import.preview["samples"]).get(index) else {
            return;
        };
        let init = &sample["requested"];
        let path = Path::new(field(sample, "path"));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let is_sheet = matches!(ext.as_str(), "xls" | "xlsx");
        let is_csv = matches!(ext.as_str(), "csv" | "tsv");
        let mut items = Vec::new();
        if is_sheet {
            let mut sheets = vec![(String::new(), "自动选第一张表".into())];
            sheets.extend(
                rows(&sample["sheets"])
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|n| (n.to_owned(), n.to_owned())),
            );
            items.push(Item::pick(
                "worksheet",
                "工作表",
                field(init, "worksheet"),
                sheets,
            ));
        } else {
            items.push(choice("encoding","字符编码",init,ENCODINGS)
                .hint("自动检查字节序标记和 UTF-8，无法按 UTF-8 解码时尝试 GB18030。若出现乱码，请手动选择。"));
        }
        if is_csv {
            items.push(choice("delimiter", "列分隔符", init, DELIMITERS));
        }
        if ext == "txt" {
            items.push(
                Item::pick(
                    "text_unit",
                    "一篇文档怎么划分",
                    init["text_unit"].as_str().unwrap_or("file"),
                    UNITS
                        .iter()
                        .map(|(id, text)| ((*id).into(), (*text).into()))
                        .collect(),
                )
                .hint("一份文件只有一篇文章时选整个文件。一行一条评论时按非空行读。用空行分篇可以保留段落内的换行。"),
            );
            items.push(
                Item::line("text_separator", "分隔符", field(init, "text_separator"))
                    .hint("填写两篇之间的标记，例如 ---。软件会在每个相同的标记处断开，正文里不保留标记。"),
            );
            items.push(
                Item::flag(
                    "filename_as_title",
                    "把文件名作为标题列",
                    init["filename_as_title"] == true,
                )
                .hint("勾选后，文件名列从 file_name 改为 title。是否用于正文、标题或导入关键词，请核对实际映射。"),
            );
        }
        if ext == "json" {
            let paths = rows(&sample["record_paths"])
                .iter()
                .filter_map(|p| {
                    let path = p[0].as_str()?;
                    Some((path.to_owned(), format!("{path}  ·  {} 条", p[1])))
                })
                .collect();
            items.push(
                Item::combo("json_path", "记录路径", field(init, "json_path"), paths)
                    .hint("留空读取最外层。若 data 里面的 items 才是逐篇排列的清单，选中它或填写 data.items。"),
            );
        }
        if is_sheet || is_csv {
            items.push(
                Item::line("header_row", "表头行", string(&init["header_row"])).hint(if is_sheet {
                    "填写列名所在的行号，以 Excel 左侧的数字为准。留空从第一行有内容的地方读取。"
                } else {
                    "填写列名所在的行号，从 1 开始。空行不计，引号内的换行仍算同一条。留空自动选择。"
                }),
            );
        }
        if is_sheet {
            if ext == "xlsx" {
                items.push(Item::flag("raw_numbers","保留 Excel 存储数值",init["raw_numbers"]==true)
                    .hint("默认按纯补零格式读编号，例如数值 1 显示为 00001 时读为文本 00001。勾选此项读取数值 1。日期和普通数字不变。"));
            }
            let widths = init["code_widths"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, n)| format!("{name}={n}"))
                .collect::<Vec<_>>()
                .join("\n");
            items.push(Item::line("code_widths","指定编号列的补零位数",widths).multi(64.)
                .hint("可留空。每行填原始列名和位数，例如 编号=5。仅对数值整型生效，优先于自动格式，已有文本不变。"));
            if !rows(&sample["format_examples"]).is_empty() {
                items.push(Item::note(
                    "当前预览中的编号",
                    rows(&sample["format_examples"])
                        .iter()
                        .take(3)
                        .map(string)
                        .collect::<Vec<_>>()
                        .join("\n"),
                ));
            }
        }
        let actual = setting(&sample["reader"]["options"], false);
        let status = if sample["error"].is_string() {
            "请调整读取选项后再预览。".to_owned()
        } else {
            format!("当前使用  {actual}")
        };
        self.show(
            Form::new("读取设置", items)
                .with_role(forms::FormRole::ReaderOptions)
                .show_fields_when(|items, key| {
                    key != "text_separator"
                        || items
                            .iter()
                            .any(|i| i.key == "text_unit" && i.value == "separator")
                })
                .detail(format!(
                    "{}   ·   仅应用到这个文件\n{status}",
                    clip(&name, 46)
                ))
                .commit("重新预览", move |s, v, w, cx| {
                    s.import.revise_reader(index, &v)?;
                    s.inspect(w, cx);
                    Ok(())
                }),
            w,
            cx,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::{Import, Result, form_options, json, source_detail};
    #[test]
    fn text_preview_describes_the_actual_body_and_preserves_real_column_names() {
        let mut sample = json!({"path":"退款.TXT", "examples":[{"text_sources":["raw_text"]}]});
        let fields = |s: &serde_json::Value| super::source_fields(s, &s["examples"][0]);
        assert_eq!(fields(&sample), "文件内容");
        assert!(
            super::reading_note(&sample)
                .unwrap()
                .contains("文件名用于显示")
        );
        sample["examples"][0]["text_sources"] = json!(["file_name"]);
        assert!(super::reading_note(&sample).unwrap().contains("只有文件名"));
        sample["examples"][0]["text_sources"] = json!(["title", "raw_text"]);
        assert_eq!(fields(&sample), "文件名 + 文件内容");
        assert!(super::reading_note(&sample).unwrap().contains("同时包含"));
        sample["path"] = json!("数据.csv");
        assert_eq!(fields(&sample), "title + raw_text");
    }

    #[test]
    fn text_note_uses_actual_mapped_fields_even_when_the_reader_option_differs() {
        let mut sample = json!({"path":"问卷.txt", "reader":{"options":{"filename_as_title":false}},
        "examples":[{"text_sources":["raw_text"],"mapped":{"extra_metadata":{
            "_title_origin":"field","_title_field":"file_name","_keyword_field":"file_name"
        }}}]});
        let note = super::reading_note(&sample).unwrap();
        assert!(note.contains("正文只取文件内容"));
        assert!(note.contains("文件名已映射为标题"));
        assert!(note.contains("文件名也已映射为导入关键词"));
        assert!(!note.contains("文件名用于显示"));
        sample["reader"]["options"]["filename_as_title"] = true.into();
        sample["examples"][0]["mapped"]["extra_metadata"] = json!({"_title_origin":"filename"});
        let note = super::reading_note(&sample).unwrap();
        assert!(note.contains("文件名用于显示"));
        assert!(!note.contains("文件名已映射为标题"));
        sample["examples"][0]["text_sources"] = json!([]);
        assert!(super::reading_note(&sample).unwrap().contains("正文为空"));
    }

    #[test]
    fn reading_controls_persist_only_relevant_settings() -> Result<()> {
        let txt = form_options(
            &json!({"text_unit":"line","text_separator":"---","filename_as_title":true}),
        )?;
        assert_eq!(txt, json!({"text_unit":"line","filename_as_title":true}));
        assert!(form_options(&json!({"text_unit":"separator","text_separator":""})).is_err());
        assert_eq!(
            form_options(&json!({"text_unit":"separator","text_separator":" · "}))?["text_separator"],
            " · "
        );
        assert_eq!(
            form_options(&json!({"json_path":"data.items"}))?["json_path"],
            "data.items"
        );
        let sheet = form_options(&json!({"raw_numbers":true,"code_widths":"编号=5\n地区代码=6"}))?;
        assert_eq!(sheet["code_widths"], json!({"编号":5,"地区代码":6}));
        for bad in ["编号=0", "编号=999", "=5", "编号=4\n编号=5", "编号"] {
            assert!(form_options(&json!({"code_widths":bad})).is_err());
        }
        let suggestions = json!({"path":"list.json","record_paths":[["data.items",2]]});
        assert!(
            super::reading_note(&suggestions)
                .unwrap()
                .contains("data.items")
        );
        Ok(())
    }
    #[test]
    fn header_and_sheet_are_exact_and_empty_means_automatic() {
        assert_eq!(
            form_options(&json!({"header_row":"  ","worksheet":""})).unwrap(),
            json!({})
        );
        assert_eq!(
            form_options(&json!({"header_row":" 3","worksheet":" 表 1 "})).unwrap(),
            json!({"header_row":3,"worksheet":" 表 1 "})
        );
        for value in ["0", "1.1", "二", "-1", "1048577"] {
            assert!(form_options(&json!({"header_row":value})).is_err());
        }
        assert_eq!(source_detail(&json!({})), "");
    }
    #[test]
    fn preview_binds_resolved_values_and_preserves_other_requests() -> Result<()> {
        let mut draft = Import {
            active: true,
            paths: vec!["a.csv".into(), "b.txt".into()],
            preview: json!({"memory":{"import_bytes":10000},"samples":[
                {"path":"a.csv","requested":{"encoding":"auto"},"reader":{"path":"a.csv","sha256":"sha256:a","options":{"encoding":"utf-8","header_row":1}}},
                {"path":"b.txt","requested":{"encoding":"big5"},"reader":{"path":"b.txt","sha256":"sha256:b","options":{"encoding":"big5"}}}
            ]}),
            ..Default::default()
        };
        let payload = draft.confirmation()?;
        assert!(payload.get("memory").is_none());
        assert_eq!(payload["readers"][0], draft.preview["samples"][0]["reader"]);
        assert_eq!(payload["readers"][0]["options"]["encoding"], "utf-8");
        draft.revise_reader(0, &json!({"header_row":"2","delimiter":"semicolon"}))?;
        assert_eq!(draft.readers[0]["options"]["header_row"], 2);
        assert_eq!(
            draft.readers[1],
            json!({"path":"b.txt","options":{"encoding":"big5"}})
        );
        draft.stale = true;
        assert!(draft.confirmation().is_err());
        draft.stale = false;
        draft.paths.reverse();
        assert!(draft.confirmation().is_err());
        draft.paths.reverse();
        draft.preview["samples"][0]["error"] = "error".into();
        assert!(draft.confirmation().is_err());
        Ok(())
    }
}
