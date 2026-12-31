//! A layout describes only figures connected to it, in user order. Its rows
//! retain an explicit one-to-many path to every contributing figure record.
//! It is safe to run this node without an export sink.
use super::*;
mod comparison;
use crate::views::PanelSlot;
use comparison::Settings;
use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};
use textflow_files::ReportPanel;

fn page_width(c: &Value) -> Result<u16> {
    let Some(v) = c.get("page_width_mm") else {
        return Ok(ReportPanel::default_width());
    };
    v.as_u64()
        .filter(|n| (60..=210).contains(n))
        .map(|n| n as u16)
        .context("整图宽度须为 60 至 210 毫米的整数")
}

pub(super) fn validate(plan: &Plan, node: &Node) -> Result<()> {
    let slots = PanelSlot::resolve(&plan.graph, node)?;
    let c = &node.config;
    for (k, max, label) in [
        ("view_title", 160, "小节标题"),
        ("section_note", 800, "本节说明"),
    ] {
        ensure!(
            c[k].as_str().is_some_and(|s| s.chars().count() <= max),
            "{label}最多 {max} 字"
        );
    }
    ensure!(
        matches!(field(c, "layout_columns"), "1" | "2" | "3"),
        "每行可排一至三张图"
    );
    page_width(c)?;
    let mut count = 0;
    for (s, _, port) in plan.inputs(node) {
        ensure!(
            !s.bypassed()
                && port == "figures_in"
                && (matches!(s.node_type.as_str(), "word_cloud" | "ranking_chart")
                    || textflow_compute::frame::object::operation(&s.node_type)
                        .is_some_and(|op| op.role == "Figure")),
            "请连接已启用的独立图表，再核对顺序和图注"
        );
        count += 1;
    }
    ensure!(count == slots.len(), "图表数量与面板数量不一致");
    Settings::read(c)?.calibration(plan, node)?;
    Ok(())
}

fn scope<'a>(plan: &'a Plan, source: &'a Node) -> String {
    let mut todo = vec![source];
    let mut seen = HashSet::new();
    let mut origins = BTreeSet::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(&n.node_id) {
            continue;
        }
        match n.node_type.as_str() {
            "table_input" => {
                let id = field(&n.config, "artifact_id");
                let desc = if id.is_empty() {
                    "粘贴表格".into()
                } else if crate::native::table_source::is_input(id) {
                    format!("项目数据源 {id}")
                } else {
                    let run = plan
                        .history_runs
                        .get(id)
                        .map(String::as_str)
                        .unwrap_or("未标明");
                    let range = if field(&n.config, "history_rows").is_empty() {
                        "整表"
                    } else {
                        "选集"
                    };
                    format!("历史运行 {run} · {range} {id}")
                };
                origins.insert(desc);
            }
            "corpus_input" => {
                origins.insert("本次运行语料".to_owned());
            }
            _ => todo.extend(plan.inputs(n).map(|(parent, _, _)| parent)),
        }
    }
    let count = origins.len();
    let mut names = origins.into_iter().take(6).collect::<Vec<_>>().join("、");
    if count > 6 {
        names.push_str(&format!(" 等 {count} 个来源"));
    }
    names
}

fn method(plan: &Plan, source: &Node) -> String {
    let title = crate::views::NODES
        .iter()
        .find(|(k, _)| *k == source.node_type)
        .map_or("图表", |&(_, title)| title);
    if let Some((map, _, _)) = plan.inputs(source).next()
        && map.node_type == "map_terms"
    {
        let c = &map.config;
        let combine = match field(c, "combine") {
            "max" => "取最大值",
            "reject" => "拒绝重复",
            _ => "合计",
        };
        return format!(
            "{title} · 词项列 {} · 权重列 {} · 同名词{combine}",
            field(c, "term_field"),
            field(c, "weight_field")
        );
    }
    title.into()
}

pub(super) fn compose(
    plan: &Plan,
    n: &Node,
    label: &str,
    keys: &[String],
    args: &[Arc<Frame>],
    control: &RunControl,
) -> Result<Frame> {
    let slots = PanelSlot::resolve(&plan.graph, n)?;
    let config = &n.config;
    let mut out = Frame::new(
        ReportPanel::COLUMNS.iter().map(|s| s.to_string()).collect(),
        vec![],
    )?;
    let options = Settings::read(config)?;
    let mut aligned = options.calibration(plan, n)?;
    if aligned.enabled() {
        for ((_, key, _), arg) in plan.inputs(n).zip(args) {
            control.check()?;
            aligned.include(key, &arg.rows)?;
        }
    }
    let scale_summary = aligned.summary()?;
    let cols: u8 = field(config, "layout_columns").parse()?;
    let mut origins = BTreeSet::new();
    for (i, slot) in slots.into_iter().enumerate() {
        control.check()?;
        let (j, (source, _, _)) = plan
            .inputs(n)
            .enumerate()
            .find(|(_, (s, _, _))| s.node_id == slot.source)
            .context("面板来源不存在，请核对接入的图表")?;
        let input = &args[j];
        let name = field(&source.config, "view_title").trim();
        let summary = scope(plan, source);
        origins.insert(summary.clone());
        let panel = ReportPanel {
            section: label.into(),
            section_note: field(config, "section_note").into(),
            layout_columns: cols,
            page_width_mm: page_width(config)?,
            panel: i + 1,
            panel_title: if name.is_empty() {
                source.label.clone()
            } else {
                name.into()
            },
            caption: slot.caption,
            source_key: keys[j].clone(),
            source_rows: input.rows.len(),
            source_sha256: textflow_compute::fingerprint(&input.rows)?,
            method: method(plan, source),
            scope: summary,
            panel_axes: options.axes,
            common_legend: options.legend,
            comparison_basis: options.basis.clone(),
            scale_summary: scale_summary.clone(),
        };
        out.push(
            serde_json::to_value(panel)?,
            (0..input.rows.len()).map(|k| Origin(j as u8, k)).collect(),
        )?;
    }
    out.audit = json!({"panels":out.rows.len(),"layout_columns":cols,"scale_summary":scale_summary,"comparison_basis":options.basis,"source_scopes":origins,"multiple_scopes":origins.len()>1});
    Ok(out)
}
