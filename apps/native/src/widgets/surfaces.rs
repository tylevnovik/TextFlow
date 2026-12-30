// Use the same glass role, shadow and corners as the native component gallery.
// Leave room for text in both appearances without drawing a second rim.
use super::*;
use gpui_liquid_glass::surfaces::{metrics, panel};

pub(crate) fn frosted_sheet(p: Palette) -> Div {
    panel(p)
        .p_0()
        .gap_0()
        .when(!p.glass, |d| d.bg(rgb(p.sheet)))
        .overflow_hidden()
}

pub(crate) fn document_sheet(p: Palette) -> Div {
    col()
        .rounded(p.radius(12., metrics::CARD_RADIUS))
        .bg(rgb(area(p)))
        .shadow(p.floating_shadow(true))
        .overflow_hidden()
}

fn workbench_radius(p: Palette) -> Pixels {
    p.radius(13., metrics::PANE_RADIUS)
}

pub(crate) fn workbench_panel(p: Palette) -> Div {
    col()
        .rounded(workbench_radius(p))
        .bg(rgb(area(p)))
        .shadow(p.floating_shadow(false))
        .overflow_hidden()
}

pub(crate) fn workbench_canvas(p: Palette, fill: u32, content: Div) -> Div {
    // The other edges join the toolbar and node list. GPUI clips to a
    // rectangle. Inset the ink to the diagonal of the exposed corner and
    // expand its coordinate space back, so dragging and zoom stay aligned.
    let radius = workbench_radius(p);
    let guard = px((radius.as_f32() * (1. - std::f32::consts::FRAC_1_SQRT_2)).ceil());
    div()
        .absolute()
        .inset_0()
        .bg(rgb(fill))
        .rounded_br(radius)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right(guard)
                .bottom(guard)
                .overflow_hidden()
                .child(
                    content
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(-guard)
                        .bottom(-guard),
                ),
        )
}
