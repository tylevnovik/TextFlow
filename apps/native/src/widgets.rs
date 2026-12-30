use super::*;
use gpui_liquid_glass::{Form as GlassForm, empty_state};

mod surfaces;
pub(crate) use surfaces::{document_sheet, frosted_sheet, workbench_canvas, workbench_panel};

// Studio inherits the pinned library's interface face for Latin labels
// and digits. Use installed families for Chinese throughout the same tree,
// including combo boxes, tables and floating sheets. Never ship a font or
// replace the OS fallback for glyphs outside these families.
fn chinese_families(cx: &App) -> &'static [&'static str] {
    static FAMILIES: std::sync::OnceLock<Vec<&str>> = std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| {
        let names = cx.text_system().all_font_names();
        [
            "PingFang SC",
            "Noto Sans SC",
            "Source Han Sans CN",
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "Noto Sans CJK SC",
        ]
        .into_iter()
        .filter(|family| names.iter().any(|n| n == family))
        .collect()
    })
}

pub(super) fn reader_family(cx: &App) -> &'static str {
    chinese_families(cx)
        .first()
        .copied()
        .unwrap_or_else(|| appearance::interface_font(cx))
}

pub(super) fn studio_typography(mut root: Div, cx: &App) -> Div {
    static FALLBACKS: std::sync::OnceLock<FontFallbacks> = std::sync::OnceLock::new();
    let families = chinese_families(cx);
    if !families.is_empty() {
        let fallback = FALLBACKS.get_or_init(|| {
            FontFallbacks::from_fonts(families.iter().map(|s| s.to_string()).collect())
        });
        root.text_style().font_fallbacks = Some(fallback.clone());
    }
    root
}

pub fn clip(s: &str, n: usize) -> String {
    let mut chars = s.chars();
    let mut t = chars.by_ref().take(n).collect::<String>();
    if chars.next().is_some() {
        t.push('…')
    }
    t
}
pub fn count(n: usize) -> String {
    let num = n.to_string();
    let mut out = String::new();
    for (i, c) in num.chars().enumerate() {
        if i > 0 && (num.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c)
    }
    out
}
pub fn ink(p: Palette) -> u32 {
    if p.dark { 0xe9f2ff } else { 0x192941 }
}
pub fn muted(p: Palette) -> u32 {
    if p.dark { 0xa8b6cc } else { 0x617189 }
}
pub fn teal(p: Palette) -> u32 {
    if p.dark { 0x55d9c5 } else { 0x00847f }
}
pub fn area(p: Palette) -> u32 {
    if p.dark { 0x202429 } else { 0xffffff }
}
pub fn wash(p: Palette) -> u32 {
    if p.dark { 0x292e36 } else { 0xf4f7fc }
}
pub fn line(p: Palette) -> u32 {
    if p.dark { 0x373e49 } else { 0xe6ebf3 }
}
pub fn brand(p: Palette) -> u32 {
    if p.dark { 0x72b6ff } else { 0x1564d6 }
}
pub fn gradient(a: u32, b: u32, angle: f32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(rgb(a), 0.),
        linear_color_stop(rgb(b), 1.),
    )
}
pub fn paper(p: Palette) -> Div {
    col()
        .rounded(p.radius(12., gpui_liquid_glass::surfaces::metrics::LIST_RADIUS))
        .border_1()
        .border_color(rgb(line(p)))
        .bg(rgb(area(p)))
        .overflow_hidden()
}
pub fn heading(title: impl Into<SharedString>, p: Palette) -> Div {
    bold(title, 16., ink(p)).line_height(px(24.)).truncate()
}
pub fn tiny(label: impl Into<SharedString>, p: Palette) -> Div {
    text(label, 12., muted(p)).line_height(px(18.)).truncate()
}
pub fn mini(
    id: impl Into<ElementId>,
    glyph: Icon,
    tip: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    let tip = tip.into();
    // Form::tool omits the label child for an empty caption. Keep the
    // compact hit target and give the icon its accessible name and tooltip.
    GlassForm::new(p)
        .tool(id, glyph, "")
        .size(px(30.))
        .px(px(0.))
        .gap(px(0.))
        .justify_center()
        .aria_label(tip.clone())
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
}
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    GlassForm::new(p)
        .link(id, label)
        .h(px(28.))
        .py(px(0.))
        .px(px(6.))
        .gap(px(4.))
        .flex_shrink_0()
        .whitespace_nowrap()
}
pub fn tag_icon(glyph: Icon, color: u32, extent: f32) -> Div {
    row()
        .size(px(extent))
        .flex_shrink_0()
        .rounded(px(extent * 0.29))
        .bg(tint(color, 24))
        .justify_center()
        .child(icon(glyph, extent * 0.52, color))
}
pub fn page_title(name: impl Into<SharedString>, p: Palette) -> Div {
    bold(name, 21., ink(p)).line_height(px(30.)).truncate()
}
pub fn blank(glyph: Icon, title: &str, detail: impl Into<SharedString>, p: Palette) -> Div {
    // In a scrollable card, leave room for sibling actions below the message.
    let detail = detail.into();
    empty_state(glyph, title, &detail, p)
        .h_auto()
        .min_h(px(138.))
}
pub fn scroll(id: &'static str, handle: &ScrollHandle, content: impl IntoElement) -> Div {
    div()
        .relative()
        .min_h_0()
        .flex_1()
        .child(
            div()
                .id(id)
                .size_full()
                .track_scroll(handle)
                .overflow_y_scroll()
                .child(content),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .child(Scrollbar::vertical(handle)),
        )
}
pub fn reset(handle: &ScrollHandle) {
    handle.set_offset(point(px(0.), px(0.)))
}
pub fn brand_mark(side: f32) -> Div {
    row()
        .size(px(side))
        .flex_shrink_0()
        .rounded(px(side * 0.31))
        .bg(gradient(0x0bbbc7, 0x1e53df, 150.))
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let at = |x: f32, y: f32| b.origin + point(px(x * side), px(y * side));
                    for (i, start) in [0.40, 0.567, 0.734].into_iter().enumerate() {
                        let mut path = PathBuilder::stroke(px(side * 0.078));
                        path.move_to(at(0.15, start));
                        path.cubic_bezier_to(
                            at(0.85, start - 0.16),
                            at(0.4, start - 0.4),
                            at(0.60, start + 0.24),
                        );
                        if let Ok(p) = path.build() {
                            w.paint_path(p, tint(0xffffff, 255 - 22 * i as u8))
                        }
                    }
                },
            )
            .size_full(),
        )
}

/// A fine ribbon of curves on the unoccupied side of the project cover.
pub fn stream(dark: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
            let at = |x: f32, y: f32| b.origin + point(px(x * width), px(y * height));
            for i in 0..42 {
                let a = i as f32 / 41.;
                let mut path = PathBuilder::stroke(px(0.95));
                path.move_to(at(-0.13, 1.42 - a * 0.27));
                path.cubic_bezier_to(
                    at(1.12, 0.1 + a * 0.54),
                    at(0.6, 1.26 - a * 1.35),
                    at(0.36, -0.65 + a * 2.28),
                );
                let color = if a < 0.5 { 0x237be8 } else { 0x0fb1b6 };
                if let Ok(line) = path.build() {
                    w.paint_path(line, tint(color, if dark { 99 } else { 105 }))
                }
            }
            for i in 0..23 {
                let a = i as f32 / 22.;
                let mut path = PathBuilder::stroke(px(0.8));
                path.move_to(at(0.21, 1.11));
                path.cubic_bezier_to(
                    at(1.1, -0.03 + a * 0.92),
                    at(0.57, 0.68 - a * 0.62),
                    at(0.82, 1.52 - a * 0.89),
                );
                if let Ok(line) = path.build() {
                    w.paint_path(line, tint(if dark { 0x8cebf8 } else { 0x498af2 }, 94))
                }
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{clip, count};
    #[test]
    fn formatting() {
        assert_eq!(count(1211024), "1,211,024");
        assert_eq!(clip("分词处理", 2), "分词…");
    }
}
