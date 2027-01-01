//! Inputs that change only drawing must not force reaggregation, a force
//! simulation, font measurement, or a new term selection. Unknown keys stay
//! in the calculation identity until their effect is explicitly understood.
use super::*;
use textflow_compute::frame::object;

fn mapped(kind: &str) -> bool {
    object::operation(kind).is_some_and(|op| op.role == "Figure")
}
fn presentation_key(kind: &str, key: &str) -> bool {
    if matches!(
        key,
        "palette" | "view_title" | "figure_width_mm" | "show_brand"
    ) {
        return true;
    }
    if kind == "word_cloud" {
        // Font metrics, spacing, legend placement, scaling and seed affect
        // the collisions, including which candidates fit at all.
        return false;
    }
    matches!(
        key,
        "plot_labels"
            | "x_range"
            | "y_range"
            | "x_caption"
            | "y_caption"
            | "grid_lines"
            | "font_family"
            | "font_weight"
            | "font_scale"
            | "show_legend"
            | "line_style"
            | "point_scale"
            | "rank_ascending"
            | "rank_values"
    )
}
pub(super) fn signatures(n: &Node) -> Option<(String, Option<String>)> {
    let kind = n.node_type.as_str();
    if !mapped(kind) && !matches!(kind, "ranking_chart" | "word_cloud") {
        return Some((
            textflow_compute::fingerprint(&super::super::binding::effective_config(n)).ok()?,
            None,
        ));
    }
    let (display, logic) = n
        .config
        .as_object()?
        .iter()
        .partition::<std::collections::BTreeMap<_, _>, _>(|(k, _)| presentation_key(kind, k));
    Some((
        textflow_compute::fingerprint(&logic).ok()?,
        Some(
            textflow_compute::fingerprint(&(
                &display,
                (matches!(kind, "word_cloud" | "ranking_chart")
                    && field(&n.config, "view_title").trim().is_empty())
                .then_some(&n.label),
            ))
            .ok()?,
        ),
    ))
}

pub(super) fn terms(f: &mut Frame, c: &Value, label: &str) -> Result<bool> {
    let style = crate::figure::Publication::from_config(c)?;
    let mut spec = serde_json::to_value(style)?;
    if f.rows.first().is_some_and(|r| r["group_order"] != 0) {
        spec["grouped"] = true.into();
    }
    let spec = Value::String(serde_json::to_string(&spec)?);
    if f.rows.first().is_none_or(|r| {
        r["palette"] == c["palette"] && r["view_title"] == label && r["view_spec"] == spec
    }) {
        return Ok(false);
    }
    for r in &mut f.rows {
        r["palette"] = c["palette"].clone();
        r["view_title"] = label.into();
        r["view_spec"] = spec.clone();
    }
    Ok(true)
}

pub(super) fn refresh(n: &Node, label: &str, f: &mut Frame, control: &RunControl) -> Result<bool> {
    match n.node_type.as_str() {
        "ranking_chart" | "word_cloud" => terms(f, &n.config, label),
        k if mapped(k) => object::repaint(k, &n.config, f, control),
        _ => Ok(false),
    }
}
