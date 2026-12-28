//! Inline selectors shared by mapping, dictionary and workflow forms.
//! Each uses a native inset group and a virtual list, even for hundreds of ports.
use super::*;
use gpui_liquid_glass::ListSection;

/// Only explicitly opted-in selects use an inline, virtualized list.
/// A highlighted row is provisional until a click or Enter confirms it.
pub(super) struct Expanded {
    pub(super) index: usize,
    active: Option<usize>,
    pub(super) scroll: UniformListScrollHandle,
    opening: Rc<Cell<bool>>,
}

impl Item {
    pub(crate) fn expandable(mut self) -> Self {
        self.expandable = true;
        self
    }
}

impl Expanded {
    fn new(index: usize, active: Option<usize>) -> Self {
        let scroll = UniformListScrollHandle::default();
        if let Some(pos) = active {
            scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
        Self {
            index,
            active,
            scroll,
            opening: Rc::new(Cell::new(true)),
        }
    }

    pub(super) fn opening(&self) -> bool {
        self.opening.get()
    }

    // Reveal the heading and the choices together, once. Subsequent scroll
    // gestures belong entirely to the user, including in a compact window.
    fn reveal(&self, view: Div, scroll: &ScrollHandle) -> Div {
        if !self.opening.get() {
            return view;
        }
        let scroll = scroll.clone();
        let opening = self.opening.clone();
        view.on_children_prepainted(move |bounds, w, cx| {
            let Some(group) = bounds.first() else { return };
            let viewport = scroll.bounds();
            if viewport.size.height <= px(0.) || !opening.replace(false) {
                return;
            }
            let offset = scroll.offset();
            let y = reveal_offset(
                offset.y,
                scroll.max_offset().y,
                viewport,
                group.dilate(px(5.)),
            );
            if y != offset.y {
                let scroll = scroll.clone();
                w.defer(cx, move |w, _| {
                    if scroll.offset() == offset && scroll.bounds() == viewport {
                        scroll.set_offset(point(offset.x, y));
                        w.refresh();
                    }
                });
            }
        })
    }

    pub(super) fn height(&self, form: &Form) -> f32 {
        match &form.fields[self.index].kind {
            Kind::Pick(options) => 51. * options.len().min(4) as f32,
            _ => 0.,
        }
    }
}

impl Editor {
    fn toggle_list(&mut self, index: usize, w: &mut Window, cx: &mut Context<Studio>) {
        if self.expanded.take().is_some_and(|list| list.index == index) {
            return;
        }
        let Some(item) = self.form.fields.get(index) else {
            return;
        };
        let Kind::Pick(options) = &item.kind else {
            return;
        };
        if options.is_empty() || !item.expandable {
            return;
        }
        let active = options.iter().position(|(v, _)| v == &item.value);
        self.expanded = Some(Expanded::new(index, active));
        self.focus(w, cx);
    }

    fn choose_row(&mut self, index: usize, pos: usize, w: &mut Window, cx: &mut Context<Studio>) {
        if self
            .expanded
            .as_ref()
            .is_none_or(|list| list.index != index)
        {
            return;
        }
        let Kind::Pick(options) = &self.form.fields[index].kind else {
            return;
        };
        let Some((value, _)) = options.get(pos) else {
            return;
        };
        self.expanded = None;
        self.select_option(index, value.clone(), w, cx);
        cx.notify();
    }

    pub(super) fn expanded_select(
        &self,
        i: usize,
        options: &[(String, String)],
        studio: &Studio,
        p: Palette,
        cx: &Context<Studio>,
    ) -> Div {
        let item = &self.form.fields[i];
        let open = self.expanded.as_ref().filter(|list| list.index == i);
        let label = options
            .iter()
            .find(|(v, _)| v == &item.value)
            .map_or("请选择", |(_, label)| label.as_str());
        let header = ListRow::new(("form-select", i), item.label.clone())
            .detail(label.to_owned())
            .disabled(options.is_empty())
            .on_select(cx.listener(move |s, _, w, cx| {
                if let Some(e) = &mut s.editor {
                    e.toggle_list(i, w, cx);
                    cx.notify();
                }
            }));
        let header = if open.is_some() {
            header
        } else {
            header.disclosure()
        };
        let mut group = ListSection::new("").child(self.mark_probe(
            studio,
            col().w_full().flex_shrink_0().child(header),
            format!("form-select-{}", item.key),
        ));
        if let Some(list) = open {
            let rows = uniform_list(
                ("form-options", i),
                options.len(),
                cx.processor(move |s, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|pos| {
                            let editor = s.editor.as_ref()?;
                            let list = editor.expanded.as_ref().filter(|list| list.index == i)?;
                            let item = editor.form.fields.get(i)?;
                            let Kind::Pick(options) = &item.kind else {
                                return None;
                            };
                            let (key, caption) = options.get(pos)?;
                            let tip = caption.clone();
                            let row = ListRow::new(("form-option", pos), caption.clone())
                                .checked(key == &item.value)
                                .on_select(cx.listener(move |s, _, w, cx| {
                                    if let Some(e) = &mut s.editor {
                                        e.choose_row(i, pos, w, cx);
                                    }
                                }));
                            let row = editor.mark_probe(
                                s,
                                col()
                                    .w_full()
                                    .rounded(p.radius(7., 13.))
                                    .when(list.active == Some(pos), |d| d.bg(rgb(p.selected)))
                                    .child(row),
                                format!("form-option-{}-{pos}", item.key),
                            );
                            Some(
                                div()
                                    .id(("form-option-label", pos))
                                    .h(px(51.))
                                    .w_full()
                                    .pr(px(9.))
                                    .child(row)
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                            )
                        })
                        .collect()
                }),
            )
            .track_scroll(&list.scroll)
            .size_full();
            group = group.child(
                div()
                    .relative()
                    .w_full()
                    .h(px(list.height(&self.form)))
                    .flex_shrink_0()
                    .child(rows)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::vertical(&list.scroll)),
                    ),
            );
        }
        let body = col().w_full().flex_shrink_0().child(group);
        if let Some(list) = open {
            list.reveal(body, &self.scroll)
        } else {
            body
        }
    }
}

impl Studio {
    pub(super) fn expanded_select_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(list) = editor.expanded.as_mut() else {
            return;
        };
        let index = list.index;
        let Kind::Pick(options) = &editor.form.fields[index].kind else {
            return;
        };
        let count = options.len();
        if count == 0
            || !editor.focus.is_focused(w)
            || event.keystroke.modifiers != Modifiers::default()
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => editor.expanded = None,
            "enter" if !event.is_held => {
                if let Some(pos) = list.active {
                    editor.choose_row(index, pos, w, cx);
                }
            }
            key @ ("up" | "down" | "home" | "end") => {
                let pos = match (key, list.active) {
                    ("home", _) | ("down", None) => 0,
                    ("up", Some(old)) => (old + count - 1) % count,
                    ("down", Some(old)) => (old + 1) % count,
                    _ => count - 1,
                };
                list.active = Some(pos);
                list.scroll.scroll_to_item(pos, ScrollStrategy::Nearest);
            }
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Expanded, Form, Item};
    #[test]
    fn expanded_lists_reserve_space_for_at_most_four_rows() {
        for (n, height) in [(1, 51.), (3, 153.), (4, 204.), (200, 204.)] {
            let choices = (0..n)
                .map(|i| (i.to_string(), format!("端口 {i}")))
                .collect();
            let form = Form::new(
                "连接",
                vec![Item::pick("pair", "端口", "", choices).expandable()],
            );
            let list = Expanded::new(0, None);
            assert_eq!(list.height(&form), height);
        }
    }
}
