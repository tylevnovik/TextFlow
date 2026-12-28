//! The F2 index shares the assistant's panel. Its input and virtual list own
//! only their part of the card; the editor remains interactive underneath.
use super::*;

const SECTIONS: [(&str, Section); 5] = [
    ("全部", Section::All),
    ("本页", Section::Current),
    ("节点", Section::Nodes),
    ("参数", Section::Parameters),
    ("练习", Section::Courses),
];

fn list_size(width: f32, height: f32, fields: bool, section: Section) -> (f32, usize) {
    let compact = width < 951. || height < 580.;
    let max = if compact { 260f32 } else { 330. };
    let available = max.min(height - 178.);
    // Keep whole rows between the search controls and the shortcuts.
    let controls = if fields { 70. } else { 110. };
    let row = if fields || matches!(section, Section::Parameters | Section::Courses) {
        62.
    } else {
        50.
    };
    (row, ((available - controls) / row).floor().max(1.) as usize)
}

impl Finder {
    pub(crate) fn orb_body(&self, w: &Window, p: Palette, cx: &Context<Studio>) -> Div {
        let viewport = w.viewport_size();
        let fields = self.form_title.is_some();
        let (height, slots) = list_size(
            viewport.width.as_f32(),
            viewport.height.as_f32(),
            fields,
            self.section,
        );
        let ticket = self.ticket();
        let search = div().w_full().min_w_0().flex_shrink_0().child(
            search_field(p, &self.input)
                .aria_label(if fields {
                    "搜索当前表单字段"
                } else {
                    "搜索操作、节点、参数或练习"
                })
                .h(px(34.))
                .text_size(px(14.)),
        );
        #[cfg(feature = "capture")]
        let search = search.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("find-header", &bounds, cx);
            gpui_liquid_glass::capture::record("orb-index-input", &bounds, cx)
        });
        let mut body = col().w_full().min_w_0().gap(px(5.)).child(search);
        if self.coach {
            let tabs = Tabs::labels(
                "coach-search-scope",
                p,
                SECTIONS.map(|(label, section)| (label, self.section == section, section)),
                false,
                cx.listener(move |s, section: &Section, w, cx| {
                    if s.find.as_ref().is_some_and(|f| f.ticket() == ticket) {
                        s.filter_tasks(*section, w, cx);
                    }
                }),
            );
            body = body.child(row().w_full().justify_center().flex_shrink_0().child(tabs));
        }
        let mut footer = row()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .h(px(24.))
            .gap(px(7.))
            .child(tiny(format!("{} 项", self.visible.len()), p))
            .child(gap())
            .child(tiny(
                if fields {
                    "↑ ↓ 选择   Enter 定位   Esc 返回"
                } else {
                    "↑ ↓ 选择   Enter 查看"
                },
                p,
            ));
        if self.coach {
            let practice =
                div()
                    .flex_shrink_0()
                    .child(
                        link("coach-search-home", "从空白练习", p).on_click(cx.listener(
                            move |s, _, w, cx| {
                                if s.find.as_ref().is_some_and(|f| {
                                    f.ticket() == ticket && f.coach && f.current(s)
                                }) {
                                    s.close_finder(w, cx);
                                    s.coach_home(w, cx);
                                }
                            },
                        )),
                    );
            #[cfg(feature = "capture")]
            let practice = practice.on_children_prepainted(|bounds, _, cx| {
                gpui_liquid_glass::capture::record("coach-search-home", &bounds, cx)
            });
            footer = footer.child(practice);
        }
        body.child(self.result_list(p, cx, height, slots))
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{SECTIONS, Section, list_size};

    #[test]
    fn index_height_stays_within_the_card_with_and_without_scope_tabs() {
        for (w, h, cap) in [(724., 501., 260.), (1280., 800., 330.)] {
            for fields in [false, true] {
                for (_, section) in SECTIONS {
                    let (row, count) = list_size(w, h, fields, section);
                    assert!(count >= 2);
                    let controls = if fields { 70. } else { 110. };
                    assert!(row * count as f32 + controls <= cap);
                }
            }
        }
        assert!(SECTIONS[4].1 == Section::Courses);
    }
}
