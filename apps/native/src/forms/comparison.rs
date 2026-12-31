use super::*;
use textflow_core::table::changes::Pair;

pub(super) struct Columns {
    names: [String; 2],
    pair: Pair,
}

impl Columns {
    pub(super) fn render(&self, p: Palette) -> Div {
        let pair = &self.pair;
        row().items_start().w_full().gap(px(14.)).children(
            [&pair.before, &pair.after]
                .into_iter()
                .enumerate()
                .map(|(i, side)| {
                    let accent = if i == 0 { p.minus } else { brand(p) };
                    let style = HighlightStyle {
                        font_weight: Some(FontWeight::SEMIBOLD),
                        background_color: Some(tint(accent, if p.dark { 62 } else { 35 }).into()),
                        ..Default::default()
                    };
                    let value = if side.text.is_empty() {
                        "（空）".to_owned()
                    } else {
                        side.text.clone()
                    };
                    let marks = side
                        .ranges
                        .iter()
                        .filter(|r| value.get((*r).clone()).is_some())
                        .map(|r| (r.clone(), style));
                    let content = StyledText::new(value.clone()).with_highlights(marks);
                    col()
                        .min_w_0()
                        .flex_1()
                        .gap(px(4.))
                        .child(bold(self.names[i].clone(), 13., accent))
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(21.))
                                .text_color(rgb(ink(p)))
                                .child(content),
                        )
                }),
        )
    }
}
impl Item {
    pub fn text_changes(label: &str, names: [String; 2], pair: Pair) -> Self {
        let plain = format!(
            "{}\n{}\n\n{}\n{}",
            names[0], pair.before.text, names[1], pair.after.text
        );
        Self {
            comparison: Some(Rc::new(Columns { names, pair })),
            ..Self::note(label, plain)
        }
    }
}
