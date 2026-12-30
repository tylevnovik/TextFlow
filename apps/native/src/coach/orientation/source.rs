//! Source-specific help for ordinary imports, including a user's own files.
//! Describe the applied reader and the actual first sample, never a guessed
//! schema or a proposed change that has not produced a new preview yet.
use super::*;

fn reading(sample: &Value) -> Option<(String, String)> {
    let options = &sample["reader"]["options"];
    let count = sample["count"].as_u64()?;
    let kind = std::path::Path::new(field(sample, "path"))
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    let info = match kind.as_str() {
        "txt" => {
            let by = match field(options,"text_unit") {
                "line" => "每个非空行算一篇",
                "paragraph" => "用空行隔开不同的文档",
                "separator" => "用指定的分隔符划分文档",
                _ => "整个文件算一篇",
            };
            (format!("TXT 文件只存文字。现在{by}，读到了 {count} 条记录。"),
                "一条评论占一行时，可以按非空行读。文章内部也会换行时，按行读会拆散文章。".into())
        }
        "csv" | "tsv" => (
            format!("这份表格读出了 {count} 条记录。表头写的是列名，下面每一行数据是一条记录。"),
            "如果所有内容挤在一列，检查「列分隔符」。中文显示成乱码时，在「读取设置」里换一种字符编码。".into()),
        "xlsx" | "xls" => {
            let name = options["worksheet"].as_str().filter(|n| !n.is_empty())
                .map(|n|format!("「{}」",clip(n,18))).unwrap_or_else(|| "第一张工作表".into());
            (format!("Excel 文件里可以有多张表。这次从{name}读出了 {count} 条记录。"),
             "如果读到的是说明或汇总，在「读取设置」里选明细表。写着列名的那一行就是表头。".into())
        }
        "jsonl" => (
            format!("这种文件每个非空行放一条 JSON 记录。这次读到了 {count} 条记录。"),
            "一条记录可以同时保存原文、标题和日期。检查换行是否把一条记录拆到了两行。".into()),
        "json" => {
            let layer = match options["json_path"].as_str().filter(|p| !p.is_empty()) {
                Some(path) => format!("「{}」",clip(path,24)),
                None => "最外层".into(),
            };
            let next = rows(&sample["record_paths"]).iter().find(|p|
                p[0].is_string() && p[0] != options["json_path"] && p[1].is_u64());
            let how = if let Some(path) = next {
                format!("「{}」里有 {} 条。若这才是要分析的清单，在「读取设置」里把它选为记录路径。",clip(path[0].as_str().unwrap_or_default(),24),path[1])
            } else {
                "如果每项都有一篇完整的原文，这一层就合适。若只看到一份总表，请检查「记录路径」。".into()
            };
            (format!("JSON 可以一层套一层。记录路径指定从哪一层逐条读取。现在从{layer}读到了 {count} 条。"), how)
        }
        _=>return None,
    };
    Some(info)
}

pub(super) fn explain(s: &Studio, area: &str, item: &mut StepCard) {
    let Some(sample) = s.import.preview["samples"].get(s.import.file) else {
        return;
    };
    if s.import.stale {
        item.what = "文件或设置已经改变，这里还是上次读到的内容。".into();
        item.how = "先点「重新预览」，再核对篇数和正文。".into();
    } else if sample["error"].is_string() {
        item.what = "当前文件未能正常读取。先看预览区的错误说明。".into();
        item.how = "改好文件或读取设置后重新预览。多份文件一起导入时，也可以先移出这一份。".into();
    } else if area == "import-reading" {
        if let Some((what, how)) = reading(sample) {
            item.what = what;
            item.how = how;
        }
    } else if let Some(example) = rows(&sample["examples"]).first() {
        let names = crate::ingest::source_fields(sample, example);
        item.what = if names.is_empty() || field(&example["mapped"], "raw_text").trim().is_empty() {
            "第一条记录还没有可分析的正文。左边是文件里的原始内容，右边是按当前设置得到的文档。"
                .into()
        } else {
            format!(
                "第一条正文取自「{}」。对照左右两边，检查要分析的文字有没有漏掉或重复。",
                clip(&names, 28)
            )
        };
        item.how="标题、作者和日期等描述文档的信息叫元数据。要保留标题又不统计它，在「字段映射与正文」里为标题选好列，但不要把它写进正文列。".into();
    }
}

#[cfg(test)]
mod tests {
    use super::{json, reading};
    #[test]
    fn nested_list_suggestions_do_not_claim_the_file_has_already_been_split() {
        let mut sample = json!({"path":"资料.JSON","count":1,
            "record_paths":[["法律.条文",63]],"reader":{"options":{}}});
        let (before, how) = reading(&sample).unwrap();
        assert!(
            before.contains("最外层")
                && before.contains("1 条")
                && how.contains("法律.条文")
                && how.contains("63 条")
        );
        sample["reader"]["options"]["json_path"] = json!("法律.条文");
        sample["count"] = json!(63);
        let (after, how) = reading(&sample).unwrap();
        assert!(
            after.contains("法律.条文") && after.contains("63 条") && !how.contains("把它选为")
        );
    }

    #[test]
    fn use_applied_split_not_proposed_reader() {
        let sample = json!({"path":"笔记.txt","count":2,"reader":{"options":{"text_unit":"paragraph"}},"requested":{"text_unit":"file"}});
        let (what, _) = reading(&sample).unwrap();
        assert!(what.contains("空行") && what.contains("2 条") && !what.contains("整个文件"));
    }
}
