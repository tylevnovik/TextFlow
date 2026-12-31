//! Interpret output-node properties in one place for compilation and execution.
//! Old workflows often contain only a file prefix and an enabled switch.
use super::{Node, field, sink};
use anyhow::{Context, Result, bail, ensure};
use textflow_files::{Delimiter, ExportOptions, Freeze};

pub(super) fn report_title(node: &Node) -> Option<&str> {
    let title = field(&node.config, "report_title").trim();
    (node.node_type == "save_html_report" && !title.is_empty()).then_some(title)
}

pub(super) fn parse(node: &Node, inputs: crate::export::ImageInputs) -> Result<ExportOptions> {
    let mut options = ExportOptions::default();
    let formats = sink(node).3;
    let config = &node.config;
    let flag = |key: &str, label: &str, default: bool| {
        config.get(key).map_or(Ok(default), |v| {
            v.as_bool()
                .with_context(|| format!("「{}」的{label}应为开关", node.label))
        })
    };
    let number = |key: &str, label: &str, default: usize| {
        config.get(key).map_or(Ok(default), |v| {
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .with_context(|| format!("「{}」的{label}应为正整数", node.label))
        })
    };
    if formats.csv {
        if let Some(value) = config.get("csv_delimiter") {
            options.csv.delimiter = match value.as_str() {
                Some("comma") => Delimiter::Comma,
                Some("tab") => Delimiter::Tab,
                Some("semicolon") => Delimiter::Semicolon,
                Some("pipe") => Delimiter::Pipe,
                _ => bail!("「{}」请选择有效的 CSV 字段分隔符", node.label),
            };
        }
        options.csv.utf8_bom = flag("csv_utf8_bom", "写入 UTF-8 BOM", options.csv.utf8_bom)?;
    }
    if formats.xlsx {
        if let Some(value) = config.get("xlsx_freeze") {
            options.workbook.freeze = match value.as_str() {
                Some("header_and_first") => Freeze::HeaderAndFirst,
                Some("header") => Freeze::Header,
                Some("none") => Freeze::None,
                _ => bail!("「{}」请选择有效的冻结窗格方式", node.label),
            };
        }
        options.workbook.autofilter = flag(
            "xlsx_autofilter",
            "启用表头筛选",
            options.workbook.autofilter,
        )?;
    }
    if formats.images() && inputs.inactive_reason("chart_top_n").is_none() {
        options.charts.top_n = number("chart_top_n", "排行榜条目上限", options.charts.top_n)?;
    }
    if formats.images() && inputs.inactive_reason("wordcloud_limit").is_none() {
        options.charts.wordcloud_limit = number(
            "wordcloud_limit",
            "词云候选词上限",
            options.charts.wordcloud_limit,
        )?;
    }
    if formats.html {
        if let Some(title) = config.get("report_title") {
            ensure!(
                title
                    .as_str()
                    .is_some_and(|s| s.trim().chars().count() <= 160),
                "「{}」报告标题应为不超过 160 个字符的文本",
                node.label
            );
        }
        options.preview_rows = number("preview_rows", "每表展示行数", options.preview_rows)?;
        options.include_charts = flag("include_charts", "嵌入图表", options.include_charts)?;
    }
    options
        .validate(formats)
        .map_err(|error| anyhow::anyhow!("「{}」{error}", node.label))?;
    Ok(options)
}
