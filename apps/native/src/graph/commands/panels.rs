//! Each figure owns a position and a caption. Keep the source stable even
//! while editing several positions or resetting to the graph's edge order.
use super::*;
use textflow_core::views::PanelSlot;
fn inputs(g: &Workflow, node: &Node) -> Vec<String> {
    PanelSlot::draft(g, node, &Value::Null)
        .into_iter()
        .map(|s| s.source)
        .collect()
}
pub(super) fn edit(items: &mut Vec<Item>, g: &Workflow, n: &Node, cfg: &Value) {
    items.retain(|i| i.key != "panel_layout");
    let ids = inputs(g, n);
    if ids.is_empty() {
        let mut note = Item::note(
            "面板顺序和图注",
            "先将独立图表接到「图表」端口。重新打开这里，可逐图调整排列位置和图注。",
        );
        note.key = "panel_layout".into();
        items.push(note);
    }
    let slots = PanelSlot::draft(g, n, cfg);
    let positions = (1..=slots.len())
        .map(|i| (i.to_string(), format!("第 {i} 张")))
        .collect::<Vec<_>>();
    for (i, id) in ids.iter().enumerate() {
        let Some(src) = g.node(id) else {
            continue;
        };
        let Some((j, slot)) = slots
            .iter()
            .enumerate()
            .find(|(_, slot)| &slot.source == id)
        else {
            continue;
        };
        let title = field(&src.config, "view_title").trim();
        let label = if title.is_empty() {
            src.label.as_str()
        } else {
            title
        };
        items.push(
            Item::pick(
                &format!("panel_place_{i}"),
                &format!("位置 · {label}"),
                (j + 1).to_string(),
                positions.clone(),
            )
            .hint("按编号从左到右排列。要交换两张图，请对调它们的编号。"),
        );
        items.push(
            Item::line(
                &format!("panel_caption_{i}"),
                &format!("图注 · {label}"),
                slot.caption.clone(),
            )
            .multi(62.)
            .hint("可选，最多 320 字。图注跟随图表保留，换位置后仍与同一来源配对。"),
        );
    }
}
pub(super) fn save(g: &Workflow, n: &Node, data: &Value, cfg: &mut Value) -> anyhow::Result<()> {
    let ids = inputs(g, n);
    let mut ordered = vec![None; ids.len()];
    for (i, source) in ids.into_iter().enumerate() {
        let position = field(data, &format!("panel_place_{i}"))
            .parse::<usize>()
            .context("请为每张图选择位置")?;
        ensure!((1..=ordered.len()).contains(&position), "请核对面板位置");
        let slot = &mut ordered[position - 1];
        ensure!(
            slot.is_none(),
            "第 {position} 张的位置重复，请对调对应图表的编号"
        );
        *slot = Some(PanelSlot {
            source,
            caption: field(data, &format!("panel_caption_{i}")).trim().into(),
        });
    }
    cfg["panel_layout"] = PanelSlot::encode(&ordered.into_iter().flatten().collect::<Vec<_>>())?;
    Ok(())
}
