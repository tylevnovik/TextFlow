//! Runtime catalog for portable, typed table and chart steps.
use serde_json::{Value, json};
use std::sync::LazyLock;
mod frame;
mod objects;
mod panels;
mod plots;
mod publication;
pub use panels::PanelSlot;
pub use plots::reconcile_chart_edit;
mod promote;
pub(crate) mod reviews;

/// The canonical pair table has exactly one coefficient per cell. Keep all
/// related fields visible in the ordinary editor after inserting the recipe.
pub(crate) fn bind_correlation_heatmap(c: &mut Value) {
    for (k, v) in [
        ("row_field", "row_variable"),
        ("column_field", "column_variable"),
        ("measure_field", "coefficient"),
        ("pair_count_field", "paired_n"),
        ("pair_status_field", "pair_status"),
        ("pair_method_field", "correlation_method"),
        ("plot_mode", "correlation"),
        ("plot_missing", "hatch"),
        ("combine", "reject"),
        ("view_title", "变量相关系数"),
        ("x_caption", "列变量"),
        ("y_caption", "行变量"),
    ] {
        c[k] = v.into();
    }
}
pub use promote::{BranchEdit, HISTORY_ROW_LIMIT, chart_kinds, history_indices, reuse_kinds};
pub use reviews::review_choices;
mod schema;
pub(crate) use frame::table_field;
pub use frame::{ColumnPicker, column_picker, column_slot, multiple_columns};
pub(crate) use schema::inherited_ports;
pub use schema::{input_columns, input_schema};
pub use textflow_compute::frame::Schema;
use textflow_compute::frame::object;
pub use textflow_compute::frame::{STEPS as TABLE_STEPS, Step as TableTransform};
pub use textflow_files::metrics;
#[derive(Clone, Copy)]
enum View {
    Input,
    Terms,
    Cloud,
    Ranking,
    Report,
    Object(&'static object::Operation),
    Table(TableTransform),
}

impl View {
    fn identity(self) -> (&'static str, &'static str) {
        match self {
            Self::Input => ("table_input", "数据表输入"),
            Self::Terms => ("map_terms", "映射词项与权重"),
            Self::Cloud => ("word_cloud", "词云图"),
            Self::Ranking => ("ranking_chart", "排行图"),
            Self::Report => ("compose_report", "组合报告"),
            Self::Object(op) => (op.kind, op.title),
            Self::Table(step) => (step.spec().kind, step.spec().title),
        }
    }
}

fn declared() -> impl Iterator<Item = View> {
    [
        View::Input,
        View::Terms,
        View::Cloud,
        View::Ranking,
        View::Report,
    ]
    .into_iter()
    .chain(object::OPS.iter().map(View::Object))
    .chain(TableTransform::ALL.iter().copied().map(View::Table))
}

pub static NODES: LazyLock<Vec<(&'static str, &'static str)>> =
    LazyLock::new(|| declared().map(View::identity).collect());

/// Slot order is the row-origin address space. The network is the only object
/// with an optional side table. The editor can address it before it is wired.
pub(crate) fn frame_ports(kind: &str) -> &'static [&'static str] {
    if kind == "network_chart" {
        &["table_in", "vertices_in"]
    } else {
        textflow_compute::frame::inputs(kind).ports()
    }
}

pub(crate) fn active_frame_ports(
    kind: &str,
    cfg: &Value,
    connected: impl FnOnce(&str) -> bool,
) -> &'static [&'static str] {
    let ports = frame_ports(kind);
    if kind == "network_chart" && cfg["plot_mode"] != "fixed" && !connected(ports[1]) {
        &ports[..1]
    } else {
        ports
    }
}

pub fn is_view(kind: &str) -> bool {
    NODES.iter().any(|&(k, _)| k == kind)
}
fn param(key: &str, label: &str, default: Value, hint: &str) -> Value {
    json!({
        "param_id":key, "label":label, "default_value":default,
        "kind": if default.is_number() {"number"} else if default.is_boolean() {"boolean"} else {"string"}, "description":hint
    })
}

fn choice(key: &str, label: &str, options: &[(&str, &str)]) -> Value {
    let entries = options
        .iter()
        .map(|(value, label)| json!({"value":value,"label":label}))
        .collect::<Vec<_>>();
    json!({"param_id":key, "label":label, "kind":"enum","default_value":options[0].0,"options":entries})
}

fn definition(view: View, order: usize) -> Value {
    let (kind, title) = view.identity();
    let ports = frame_ports(kind);
    let (description, edge, output, ty, mut params) = match view {
        View::Input => (
            "选择本地文件、已接入的数据源、历史结果，或粘贴带列名的 CSV、TSV。",
            None,
            "source_rows",
            "ViewRows",
            vec![
                param(
                    "artifact_id",
                    "数据来源",
                    json!(""),
                    "选择已保存的运行产物，读取完整数据。",
                ),
                param(
                    "history_rows",
                    "历史行范围",
                    json!(""),
                    "从结果表制图时固定。左侧为原表编号，竖线后是从 1 开始的原始行号。清空后使用整张表。换表前请先清空。",
                ),
                param(
                    "table_text",
                    "外部表格",
                    json!(""),
                    "从表格复制，含首行字段名。内容随工作流保存，不读取原路径。",
                ),
            ],
        ),
        View::Terms => (
            "指定词项列和数值列。先合并同名词，再按最低权重筛选。",
            Some(("table_in", "AnyTable", "数据表")),
            "weighted_terms",
            "WeightedTerms",
            vec![
                param(
                    "term_field",
                    "词项列",
                    json!("term"),
                    "使用源表列名，例如 term 或 keyword。",
                ),
                param(
                    "weight_field",
                    "权重列",
                    json!("tf"),
                    "tf 是总次数，df 是覆盖篇数。也可用其他非负数值列。",
                ),
                param(
                    "term_group_field",
                    "按类别分开同名词",
                    json!(""),
                    "可选。指定一列后，只在同一类别内合并同名词。各类别按首次进入权重排行的顺序编号。单张图最多 8 类。",
                ),
                choice(
                    "combine",
                    "重复词",
                    &[
                        ("sum", "合计"),
                        ("max", "取最大值"),
                        ("reject", "报告重复并停止"),
                    ],
                ),
                param("minimum", "最低权重", json!(0.0), "只绘制大于零的权重。"),
            ],
        ),
        View::Report => (
            "将 1 至 8 张图排进同一节，核对顺序和图注。运行后可预览整图，也可接到 PNG、SVG 或 HTML 节点。",
            Some(("figures_in", "FigureInput", "图表")),
            "report_panels",
            "ReportLayout",
            vec![
                param("view_title", "小节标题", json!(""), "留空时使用节点名称。"),
                choice(
                    "layout_columns",
                    "每行图数",
                    &[("2", "双列"), ("1", "单列"), ("3", "三列")],
                ),
                param(
                    "page_width_mm",
                    "整图宽度（毫米）",
                    json!(textflow_files::ReportPanel::default_width()),
                    "60 至 210 毫米。导出 PNG 和 SVG 时按整图宽度等比缩放。HTML 随窗口宽度排版。",
                ),
                param(
                    "section_note",
                    "本节说明",
                    json!(""),
                    "说明研究问题、数据范围和比较限制。不要包含不便公开的信息。",
                ),
                choice(
                    "panel_axes",
                    "共用坐标轴",
                    &[
                        ("independent", "各图独立"),
                        ("x", "横轴"),
                        ("y", "纵轴"),
                        ("both", "横轴和纵轴"),
                    ],
                ),
                param(
                    "common_legend",
                    "共用图例",
                    json!(false),
                    "同类图表的系列列和配色须一致。所有图合计最多 8 个系列。",
                ),
                param(
                    "comparison_basis",
                    "比较依据",
                    json!(""),
                    "不同输入表共用坐标或图例时必填。说明字段、单位、坐标系或类别为何可比。分别拟合的投影和组号通常不可直接对照。最多 400 字。",
                ),
                param(
                    "panel_layout",
                    "面板顺序和图注",
                    json!(""),
                    "顺序由图表的编号决定。图注随每个来源保存。",
                ),
            ],
        ),
        View::Cloud | View::Ranking => {
            let cloud = matches!(view, View::Cloud);
            let hint = if cloud {
                "1–160，空间不足的词保留在映射表中。"
            } else {
                "1–16，仅影响排行图。"
            };
            (
                "读取同一份映射结果。可分别设置图名、数量与配色，再连接 PNG、SVG 或网页报告。",
                Some(("terms_in", "WeightedTerms", "词项与权重")),
                if cloud { "term_cloud" } else { "term_ranking" },
                "TermFigure",
                vec![
                    param(
                        "view_title",
                        "图名",
                        json!(title),
                        "建议写清资料来源和度量单位。",
                    ),
                    param(
                        "view_limit",
                        "最多展示",
                        json!(if cloud { 60 } else { 10 }),
                        hint,
                    ),
                    choice(
                        "palette",
                        "配色",
                        &[("ocean", "蓝绿"), ("earth", "暖色"), ("ink", "单色")],
                    ),
                ],
            )
        }
        View::Table(step) => {
            let (desc, params) = frame::spec(step);
            let label = if ports.len() == 2 {
                "左表"
            } else {
                "数据表"
            };
            (
                desc,
                Some((ports[0], "AnyTable", label)),
                step.spec().out,
                "ViewRows",
                params,
            )
        }
        View::Object(op) => {
            let (desc, params) = if op.role == "Figure" {
                plots::spec(op.out, op.title)
            } else {
                objects::spec(op.kind)
            };
            (
                desc,
                Some((ports[0], op.input.0, op.input.1)),
                op.out,
                op.role,
                params,
            )
        }
    };
    if matches!(ty, "TermFigure" | "Figure") {
        publication::controls(output, &mut params);
    }
    let mut inputs = edge
        .map(|(id, t, label)| json!({"port_id":id,"port_type":t,"label":label}))
        .into_iter()
        .collect::<Vec<_>>();
    if kind == "compose_report" {
        inputs[0]["allow_multiple"] = true.into();
    }
    if let Some(&second) = ports.get(1) {
        if kind == "network_chart" {
            inputs.push(json!({"port_id":second,"port_type":"AnyTable","label":"顶点属性表（可选）","optional":true}));
        } else {
            let (role, label) = object::operation(kind)
                .and_then(|d| d.second)
                .unwrap_or(("AnyTable", "右表"));
            inputs.push(json!({"port_id":second,"port_type":role,"label":label}));
        }
    }
    let layout = params
        .iter()
        .map(|p| {
            let widget = match p["kind"].as_str() {
                Some("enum") => "select",
                Some("number") => "number",
                Some("boolean") => "switch",
                _ => "text",
            };
            let mut item = json!({"config_key":p["param_id"],"label":p["label"],"widget":widget});
            if p["param_id"] == "limit" {
                item["min"] = json!(0);
                item["max"] = json!(textflow_compute::frame::MAX_ROWS);
                item["step"] = json!(1);
            }
            if p["param_id"] == "view_limit" {
                item["min"] = json!(1);
                item["max"] = json!(if kind == "word_cloud" { 160 } else { 16 });
                item["step"] = json!(1);
            }
            item
        })
        .collect::<Vec<_>>();
    json!({"type":kind,"title":title,"description":description,"category":"analysis","inputs":inputs,
        "outputs":[{"port_id":output,"port_type":ty,"label":title,"artifact_kind":"table","result_bundle_key":output}],
        "params":params,"ui":{"schema_version":"1.0","layout":layout},
        "graph":{"size":{"w":320,"h":214},"toolbox_order":460+order},
        "runtime":{"step_id":"analysis","executor":"rust.table_view","cacheable":false,"previewable":true}})
}

pub(crate) fn definitions() -> impl Iterator<Item = Value> {
    declared().enumerate().map(|(i, view)| definition(view, i))
}

/// Read only the first record for the editor. Full row validation happens on execution.
pub fn pasted_columns(text: &str) -> anyhow::Result<Vec<String>> {
    Ok(pasted_reader(text)?.1)
}

pub(crate) fn pasted_reader(text: &str) -> anyhow::Result<(csv::Reader<&[u8]>, Vec<String>)> {
    use anyhow::ensure;
    use std::collections::HashSet;
    ensure!(text.len() <= 1 << 20, "粘贴的表格超过 1 MiB，请缩小范围");
    let text = text.trim_start_matches('\u{feff}');
    let delimiter = if text.lines().next().is_some_and(|v| v.contains('\t')) {
        b'\t'
    } else {
        b','
    };
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let columns = reader
        .headers()?
        .iter()
        .map(|k| k.trim().to_owned())
        .collect::<Vec<_>>();
    ensure!(
        (1..=256).contains(&columns.len())
            && columns.iter().all(|k| !k.is_empty() && k.len() <= 256)
            && columns.iter().collect::<HashSet<_>>().len() == columns.len(),
        "首行应有 1 至 256 个不同的非空列名"
    );
    Ok((reader, columns))
}
