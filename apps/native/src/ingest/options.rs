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
    parts.join(" · ")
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
    if actual.is_empty() {
        return format!("{rows} 行 · 预览前 3 行");
    }
    if wide {
        format!("{rows} 行 · 预览前 3 行      {actual}")
    } else {
        format!("{rows} 行 · {actual}")
    }
}

/// Positions of fields with free-form names (including whitespace) must not
/// be inferred from labels or passed through text normalization.
fn form_options(values: &Value) -> Result<Value> {
    let mut options = json!({});
    for key in ["encoding", "delimiter", "worksheet"] {
        if let Some(value) = values[key].as_str().filter(|s| !s.is_empty()) {
            options[key] = value.into();
        }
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
        let mut request = json!({"file_paths":self.paths,"import_template":self.template});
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
        if is_sheet || is_csv {
            items.push(
                Item::line("header_row", "表头行", string(&init["header_row"])).hint(if is_sheet {
                    "按 Excel 左侧行号填写。留空使用工作表的首个已用行。"
                } else {
                    "从 1 开始，空行不计，引号内的换行仍算同一条。留空自动选择。"
                }),
            );
        }
        let actual = setting(&sample["reader"]["options"], false);
        let status = if sample["error"].is_string() {
            "请调整读取选项后再预览。".to_owned()
        } else {
            format!("当前使用  {actual}")
        };
        self.show(
            Form::new("读取设置", items)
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
