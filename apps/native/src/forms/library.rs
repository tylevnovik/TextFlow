//! A searchable node library embedded in the ordinary add-node form.
//! Browsing never mutates the workflow. Only the form's explicit commit does.
use super::*;
use crate::coach::Subject;
use crate::graph::catalog::{self, ENTRIES, GROUPS, Group};
use workflow::CatalogEntry;

const OPTION_HEIGHT: f32 = 40.;
const OPTION_GAP: f32 = 3.;

// All options share one scroll child. Compute its offset from the row's
// position on that rail, including when the viewport has yet to be measured.
fn row_offset(index: usize, offset: Pixels, height: Pixels) -> Pixels {
    let top = px(index as f32 * (OPTION_HEIGHT + OPTION_GAP));
    if index == 0 || height <= px(0.) || top + offset < px(0.) {
        -top
    } else if top + px(OPTION_HEIGHT) + offset > height {
        height - top - px(OPTION_HEIGHT)
    } else {
        offset
    }
}

const EXTENSIONS: Group = Group {
    id: "extensions",
    label: "扩展节点",
    icon: Icon::Box,
    summary: "使用已启用的插件处理数据",
};

struct Node {
    kind: String,
    group: &'static str,
    icon: Icon,
    title: String,
    graph_label: String,
    summary: String,
    ports: String,
    keywords: String,
}

impl Node {
    fn from_definition(def: &CatalogEntry) -> Self {
        let entry = catalog::entry(&def.kind);
        let (group, icon, title, summary, ports) = if let Some(e) = entry {
            (
                e.group,
                e.icon,
                e.title,
                e.summary,
                format!("输入  {}    →    输出  {}", e.input, e.output),
            )
        } else {
            let ports = |list: &[workflow::Port]| {
                if list.is_empty() {
                    return "无".to_owned();
                }
                list.iter()
                    .map(|p| {
                        if p.label.is_empty() {
                            p.port_type.as_str()
                        } else {
                            p.label.as_str()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("、")
            };
            (
                EXTENSIONS.id,
                EXTENSIONS.icon,
                def.title.as_str(),
                def.description.as_str(),
                format!(
                    "输入  {}    →    输出  {}",
                    ports(&def.inputs),
                    ports(&def.outputs)
                ),
            )
        };
        Self {
            group,
            icon,
            title: title.to_owned(),
            graph_label: def.title.clone(),
            summary: summary.to_owned(),
            kind: def.kind.clone(),
            keywords: format!("{} {} {} {}", def.kind, def.title, def.description, ports)
                .to_lowercase(),
            ports,
        }
    }

    fn rank(&self, query: &str) -> Option<u8> {
        if self.kind.eq_ignore_ascii_case(query)
            || self.title.eq_ignore_ascii_case(query)
            || self.graph_label.eq_ignore_ascii_case(query)
        {
            Some(0)
        } else if self.title.to_lowercase().contains(query) {
            Some(1)
        } else if query.split_whitespace().all(|part| {
            self.keywords.contains(part)
                || catalog::entry(&self.kind).is_some_and(|e| e.matches(part))
        }) {
            Some(2)
        } else {
            None
        }
    }
}

struct Browser {
    groups: Vec<Group>,
    nodes: Vec<Node>,
    group: Option<&'static str>,
    query: String,
    visible: Vec<usize>,
    cursor: usize,
}

impl Browser {
    fn new(definitions: &[CatalogEntry]) -> Self {
        let mut nodes = definitions
            .iter()
            .map(Node::from_definition)
            .collect::<Vec<_>>();
        nodes.sort_by_key(|node| {
            ENTRIES
                .iter()
                .position(|e| e.kind == node.kind)
                .unwrap_or(usize::MAX)
        });
        let groups = GROUPS
            .iter()
            .copied()
            .chain([EXTENSIONS])
            .filter(|g| nodes.iter().any(|n| n.group == g.id))
            .collect();
        let mut browser = Self {
            groups,
            nodes,
            group: None,
            query: String::new(),
            visible: Vec::new(),
            cursor: 0,
        };
        browser.filter("");
        browser
    }
}

// Keep an immediately usable list on the first page. A missing definition
// never creates a synthetic node or changes the order of the full catalog.
const COMMON: &[&str] = &[
    "corpus_input",
    "clean_text",
    "tokenize",
    "frequency_statistics",
    "keyword_extraction",
    "save_csv",
];

fn section_name(group: &Group) -> &'static str {
    match group.id {
        "corpus" => "语料",
        "terms" => "预处理",
        "counts" => "统计",
        "topics" => "主题",
        "network" => "网络",
        "semantic" => "语义",
        "flow" => "编排",
        "export" => "图表导出",
        "matrices" => "矩阵",
        "tables" => "表格",
        "extensions" => "扩展",
        _ => group.label,
    }
}

impl Browser {
    fn selected(&self) -> Option<&Node> {
        self.visible
            .get(self.cursor)
            .map(|&index| &self.nodes[index])
    }
    fn selected_kind(&self) -> String {
        self.selected().map(|n| n.kind.clone()).unwrap_or_default()
    }
    fn row_for(&self, kind: &str) -> Option<usize> {
        self.visible
            .iter()
            .position(|&i| self.nodes[i].kind == kind)
    }
    fn target_for(&self, kind: &str) -> Option<String> {
        if self.row_for(kind).is_some() {
            return Some(option_id(kind));
        }
        let group = self.nodes.iter().find(|n| n.kind == kind)?.group;
        Some(section_id(Some(group)))
    }
    fn home(&self) -> bool {
        self.group.is_none() && self.query.is_empty()
    }
    fn filter(&mut self, value: &str) {
        self.query = value.trim().to_owned();
        self.cursor = 0;
        let query = self.query.to_lowercase();
        let group = self
            .groups
            .iter()
            .find(|g| query == section_name(g) || query == g.label)
            .map(|g| g.id);
        if self.home() || query == "常用" {
            self.visible = COMMON
                .iter()
                .filter_map(|&kind| self.nodes.iter().position(|n| n.kind == kind))
                .collect();
            if self.visible.is_empty() {
                self.visible.extend(0..self.nodes.len().min(6));
            }
        } else if query.is_empty() || group.is_some() {
            // Typing a tab name should present exactly the same nodes as
            // clicking that tab, even if other examples mention the word.
            let section = group.or(self.group);
            self.visible = self
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| (Some(n.group) == section).then_some(i))
                .collect();
        } else {
            let mut hits = self
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| n.rank(&query).map(|rank| (rank, i)))
                .collect::<Vec<_>>();
            hits.sort_unstable();
            self.visible = hits.into_iter().map(|(_, i)| i).collect();
        }
    }
    fn choose(&mut self, index: usize) -> Option<&str> {
        let &id = self.visible.get(index)?;
        self.cursor = index;
        Some(&self.nodes[id].kind)
    }
    fn section(&self) -> usize {
        self.groups
            .iter()
            .position(|g| Some(g.id) == self.group)
            .map_or(0, |i| i + 1)
    }
    fn browse(&mut self, index: usize) {
        if index > self.groups.len() {
            return;
        }
        self.group = index.checked_sub(1).map(|i| self.groups[i].id);
        self.filter("");
    }
    fn back(&mut self) {
        if self.query.is_empty() {
            self.browse(0)
        } else {
            self.filter("")
        }
    }
    fn step(&mut self, delta: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(delta)
            .min(self.visible.len().saturating_sub(1));
    }
}

pub(super) struct Library {
    browser: Browser,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    names: std::collections::BTreeMap<String, String>,
    renaming: bool,
}

fn option_id(kind: &str) -> String {
    format!("node-option-{kind}")
}

fn section_id(group: Option<&str>) -> String {
    group.map_or_else(|| "node-back".into(), |id| format!("node-group-{id}"))
}

impl Form {
    pub(crate) fn node_library(
        definitions: &[CatalogEntry],
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let browser = Browser::new(definitions);
        let options = browser
            .nodes
            .iter()
            .map(|n| (n.kind.clone(), n.title.clone()))
            .collect();
        let mut form = Self::new(
            "添加节点",
            vec![
                Item::pick("kind", "节点库", browser.selected_kind(), options)
                    .hint("搜索节点名称、用途或示例"),
                Item::line("label", "自定义名称（可选）", ""),
            ],
        );
        let input =
            cx.new(|cx| InputState::new(w, cx).placeholder("搜索节点或用途，如去重、分词、词频"));
        cx.observe_in(&input, w, |s, input, w, cx| {
            let Some(editor) = s.editor.as_mut() else {
                return;
            };
            let Some(l) = editor.form.library.as_mut().filter(|l| l.input == input) else {
                return;
            };
            let state = input.read(cx);
            if state.is_composing() {
                return;
            }
            let value = state.value();
            if l.browser.query != value.trim() {
                l.browser.filter(&value);
                editor.sync_library_choice(w, cx);
                cx.notify();
            }
        })
        .detach();
        let library = Library {
            browser,
            input,
            scroll: ScrollHandle::new(),
            names: Default::default(),
            renaming: false,
        };
        library.reveal();
        form.library = Some(Box::new(library));
        form.with_role(FormRole::NodeLibrary)
    }
}

impl Editor {
    pub(crate) fn library_group_name(&self, kind: &str) -> Option<&'static str> {
        let browser = &self.form.library.as_ref()?.browser;
        let node = browser.nodes.iter().find(|n| n.kind == kind)?;
        browser
            .groups
            .iter()
            .find(|g| g.id == node.group)
            .map(section_name)
    }
    pub(crate) fn node_library_selected(&self) -> Option<&str> {
        Some(&self.form.library.as_ref()?.browser.selected()?.kind)
    }

    /// Use a row when the current list contains it, otherwise its category.
    pub(crate) fn node_library_target(&self, kind: &str) -> Option<String> {
        self.form.library.as_ref()?.browser.target_for(kind)
    }

    /// Reveal a real row without picking it, changing the query or editing its name.
    pub(crate) fn reveal_library_node(&self, kind: &str) -> bool {
        let Some(library) = self.form.library.as_ref() else {
            return false;
        };
        let Some(row) = library.browser.row_for(kind) else {
            return false;
        };
        library.reveal_row(row);
        true
    }

    // A name belongs to one candidate. Preserve it during comparison,
    // even if an intermediate search has no matches. Closing discards all drafts.
    fn sync_library_choice(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(lib) = self.form.library.as_mut() else {
            return;
        };
        self.coach = None;
        lib.renaming = false;
        lib.reveal();
        let kind = lib.browser.selected_kind();
        let old = &self.form.fields[0].value;
        if *old != kind
            && let Control::Line(label) = &self.controls[1]
        {
            let value = label.read(cx).value();
            if !old.is_empty() && !value.is_empty() {
                lib.names.insert(old.clone(), value.to_string());
            }
            let name = lib.names.remove(&kind).unwrap_or_default();
            if value.as_str() != name {
                label.update(cx, |input, cx| input.set_value(name, w, cx));
            }
        }
        self.select_option(0, kind, w, cx);
    }
}

enum Pick {
    Browse(usize),
    Preview(usize),
    Step(isize),
    Back,
}

impl Studio {
    fn library_pick(&mut self, pick: Pick, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(lib) = editor.form.library.as_mut() else {
            return;
        };
        let clear = !lib.browser.query.is_empty();
        match pick {
            Pick::Browse(i) => lib.browser.browse(i),
            Pick::Preview(i) => {
                if lib.browser.choose(i).is_none() {
                    return;
                }
            }
            Pick::Step(delta) => lib.browser.step(delta),
            Pick::Back => lib.browser.back(),
        }
        if clear && lib.browser.query.is_empty() {
            lib.input.update(cx, |input, cx| input.set_value("", w, cx));
        }
        w.focus(&lib.input.focus_handle(cx), cx);
        editor.sync_library_choice(w, cx);
        cx.notify();
    }

    fn library_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut()
            && let Some(lib) = editor.form.library.as_mut()
            && let Control::Line(input) = &editor.controls[1]
        {
            editor.coach = None;
            lib.renaming = !lib.renaming;
            let target = if lib.renaming { input } else { &lib.input };
            w.focus(&target.focus_handle(cx), cx);
            cx.notify();
        }
    }
    pub(super) fn node_library_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(lib) = editor.form.library.as_ref() else {
            return;
        };
        // Enter finalizes a composition before it can add the selection.
        if lib.input.read(cx).is_composing()
            || matches!(&editor.controls[1],Control::Line(i) if i.read(cx).is_composing())
        {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let ctrl = m.control || m.platform;
        let search = lib.input.focus_handle(cx).is_focused(w) || editor.focus.is_focused(w);
        let name_focused = lib.renaming
            && matches!(&editor.controls[1], Control::Line(i) if i.focus_handle(cx).is_focused(w));
        let b = &lib.browser;
        match k.key.as_str() {
            "f" if ctrl && !m.alt => w.focus(&lib.input.focus_handle(cx), cx),
            "escape" if e.is_held => {}
            "escape" if lib.renaming => self.library_rename(w, cx),
            "escape" if !b.home() => self.library_pick(Pick::Back, w, cx),
            "escape" => self.dismiss(w, cx),
            "enter" if !m.alt && (ctrl || search || name_focused) => {
                if !e.is_held && b.selected().is_some() {
                    self.commit_form(w, cx)
                }
            }
            _ if !search || ctrl || m.alt || m.shift => return,
            key => {
                let action = match key {
                    "left" if b.query.is_empty() => Pick::Browse(b.section().saturating_sub(1)),
                    "right" if b.query.is_empty() => {
                        Pick::Browse((b.section() + 1).min(b.groups.len()))
                    }
                    "up" => Pick::Step(-1),
                    "down" => Pick::Step(1),
                    "pageup" => Pick::Step(-4),
                    "pagedown" => Pick::Step(4),
                    _ => return,
                };
                self.library_pick(action, w, cx)
            }
        }
        cx.stop_propagation();
        w.prevent_default();
    }
}

impl Library {
    pub(super) fn can_target(&self, index: usize) -> bool {
        index == 0 || index == 1 && self.browser.selected().is_some()
    }
    pub(super) fn reveal_field(&mut self, index: usize) {
        self.renaming = index == 1;
    }
    pub(super) fn search_input(&self) -> Option<&Entity<InputState>> {
        Some(&self.input)
    }
    // Reserve space for the floating controls on narrow windows.
    pub(super) fn dimensions(&self, view: f32) -> (f32, f32, f32) {
        ((view - 144.).clamp(548., 654.).min(view - 28.), 410., 0.)
    }
    fn reveal(&self) {
        self.reveal_row(self.browser.cursor);
    }
    fn reveal_row(&self, index: usize) {
        let mut offset = self.scroll.offset();
        let y = row_offset(index, offset.y, self.scroll.bounds().size.height);
        if y != offset.y {
            offset.y = y;
            self.scroll.set_offset(offset);
        }
    }

    /// GPUI owns the highlight and drag movement in both dimensions. The
    /// catalog changes which definitions are visible; browsing never edits the draft.
    fn sections(&self, p: Palette, studio: &Studio, cx: &Context<Studio>) -> Div {
        let mut tabs = Tabs::strip("node-sections", p, false);
        let b = &self.browser;
        for (index, group) in std::iter::once(None)
            .chain(b.groups.iter().map(Some))
            .enumerate()
        {
            let caption = group.map_or("常用", section_name);
            let key = section_id(group.map(|g| g.id));
            let selected = if b.query.is_empty() {
                b.section() == index
            } else {
                b.query == caption || group.is_some_and(|g| b.query == g.label)
            };
            let mut tab = row()
                .id(("node-section", index))
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .aria_label(group.map_or("常用", |g| g.label))
                .justify_center()
                .rounded_full()
                .child(probe(
                    div().child(
                        text(caption, 12.5, if selected { p.ink } else { p.muted })
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .whitespace_nowrap(),
                    ),
                    key.as_str(),
                ));
            if let Some(g) = group {
                let explanation = format!("{} · {}", g.label, g.summary);
                tab = tab.tooltip(move |w, cx| Tooltip::new(explanation.clone()).build(w, cx));
            }
            tabs.item(
                selected,
                studio.orb_mark(tab.relative(), Subject::Control(key.into())),
                cx.listener(move |s, _, w, cx| s.library_pick(Pick::Browse(index), w, cx)),
            );
        }
        div().w_full().flex_shrink_0().child(tabs)
    }

    fn search(&self, p: Palette, cx: &Context<Studio>) -> Div {
        row()
            .w_full()
            .flex_shrink_0()
            .gap(px(10.))
            .child(probe(
                div().flex_1().min_w_0().child(
                    search_field(p, &self.input)
                        .cleanable(false)
                        .h(px(38.))
                        .text_size(px(14.))
                        .aria_label("搜索全部节点"),
                ),
                "node-search",
            ))
            .when(!self.browser.query.is_empty(), |d| {
                d.child(probe(
                    div()
                        .child(link("node-clear", "清空", p).on_click(
                            cx.listener(|s, _, w, cx| s.library_pick(Pick::Back, w, cx)),
                        )),
                    "node-clear",
                ))
            })
            .child(
                ActionButton::new(
                    "form-x",
                    "关闭",
                    cx.listener(|s, _, w, cx| s.dismiss(w, cx)),
                )
                .symbol_only(Icon::X)
                .small()
                .style(ButtonStyle::Gray),
            )
    }

    fn options(&self, p: Palette, studio: &Studio, cx: &Context<Studio>) -> Div {
        let b = &self.browser;
        let mut tabs = Tabs::new("node-list", col().w_full().gap(px(OPTION_GAP))).vertical();
        for (i, &index) in b.visible.iter().enumerate() {
            let n = &b.nodes[index];
            let key = option_id(&n.kind);
            let active = i == b.cursor;
            let glyph = if active { p.blue } else { n.tone(p) };
            let title = text(n.title.clone(), 14., if active { p.blue } else { p.ink })
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .truncate();
            let item = row()
                .id(("node-candidate", i))
                .w_full()
                .h(px(OPTION_HEIGHT))
                .flex_shrink_0()
                .rounded(p.radius(6., 18.))
                .aria_label(n.title.clone())
                .child(probe(
                    div().w_full().h_full().child(
                        row()
                            .size_full()
                            .px(px(14.))
                            .gap(px(11.))
                            .child(icon(n.icon, 18., glyph))
                            .child(title.flex_1())
                            .when(active, |d| d.child(icon(Icon::ChevronRight, 14., p.blue))),
                    ),
                    key.as_str(),
                ));
            tabs.item(
                active,
                studio.orb_mark(item.relative(), Subject::Control(key.into())),
                cx.listener(move |s, _, w, cx| s.library_pick(Pick::Preview(i), w, cx)),
            );
        }
        // The strip is a single child; let the tab rail reveal the active
        // row instead of scrolling to an index of that outer container.
        let tabs = tabs.reveal_in(&self.scroll);
        let list = div()
            .relative()
            .h_full()
            .w(px(if studio.compact { 206. } else { 234. }))
            .flex_shrink_0()
            .child(
                col()
                    .id("node-options")
                    .size_full()
                    .pr(Scrollbar::width())
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(tabs),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll)),
            );
        probe(list, "node-options-viewport")
    }

    fn title(
        &self,
        n: &Node,
        editor: &Editor,
        studio: &Studio,
        p: Palette,
        cx: &Context<Studio>,
    ) -> Div {
        let Control::Line(label) = &editor.controls[1] else {
            unreachable!()
        };
        let rename = self.renaming;
        let title = label.read(cx).value();
        let name = if title.trim().is_empty() {
            n.graph_label.clone()
        } else {
            title.to_string()
        };
        let mut header = row()
            .w_full()
            .gap(px(10.))
            .flex_shrink_0()
            .h(px(38.))
            .child(tag_icon(n.icon, n.tone(p), 36.));
        if rename {
            header = header.child(probe(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(label).h(px(34.)).aria_label("自定义名称")),
                "form-input-label",
            ));
        } else {
            header = header.child(bold(name, 18., p.ink).flex_1().truncate());
        }
        header = header.child(probe(
            div().child(
                ActionButton::new(
                    "node-rename",
                    if rename {
                        "完成命名"
                    } else {
                        "自定义名称"
                    },
                    cx.listener(|s, _, w, cx| s.library_rename(w, cx)),
                )
                .symbol_only(if rename { Icon::Check } else { Icon::Pencil })
                .style(ButtonStyle::Plain)
                .small(),
            ),
            "node-rename",
        ));
        editor.form.orb_mark_field(1, header, studio)
    }

    fn detail(
        &self,
        n: &Node,
        editor: &Editor,
        studio: &Studio,
        p: Palette,
        cx: &Context<Studio>,
    ) -> Div {
        let tone = n.tone(p);
        let title = self.title(n, editor, studio, p, cx);
        let example = if let Some(e) = catalog::entry(&n.kind) {
            let (before, after) = e.example().split_once(" → ").unwrap_or_default();
            let lane = |label: &str, port: &str, sample: &str, accent| {
                row()
                    .w_full()
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(15.))
                            .rounded_full()
                            .bg(tint(accent, 28))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .flex()
                            .child(div().size(px(7.)).rounded_full().bg(rgb(accent))),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(text(format!("{label} · {port}"), 11.5, p.muted).truncate())
                            .child(
                                text(sample.to_owned(), 14., p.ink)
                                    .line_height(px(19.))
                                    .font_weight(FontWeight::MEDIUM),
                            ),
                    )
            };
            probe(
                div().w_full().child(
                    col()
                        .w_full()
                        .gap(px(9.))
                        .px(px(14.))
                        .py(px(11.))
                        .rounded(p.radius(8., 17.))
                        .bg(tint(tone, if p.dark { 23 } else { 15 }))
                        .child(lane("输入示例", e.input, before, muted(p)))
                        .child(div().pl(px(25.)).child(hairline(p)))
                        .child(lane("输出示例", e.output, after, tone)),
                ),
                "node-example",
            )
        } else {
            text(n.ports.clone(), 13., p.muted).line_height(px(19.))
        };
        let content = col()
            .w_full()
            .gap(px(10.))
            .child(title)
            .child(text(n.summary.clone(), 13.5, p.muted).line_height(px(20.)))
            .child(example)
            .when_some(editor.error.clone(), |d, error| {
                d.child(field_message(p, error, true))
            });
        let details = probe(
            div().w_full().child(probe(
                div().w_full().child(content),
                format!("node-detail-{}", n.kind),
            )),
            "node-detail",
        );
        let add = studio.orb_form_commit(
            button("form-commit", Icon::Plus, editor.form.confirm, true, cx)
                .on_click(cx.listener(|s, _, w, cx| s.commit_form(w, cx))),
        );
        let actions = row()
            .w_full()
            .flex_shrink_0()
            .gap(px(10.))
            .child(tiny("↑ ↓  浏览   ↵  添加", p))
            .child(gap())
            .child(probe(div().child(add), "form-submit"));
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .gap(px(10.))
            .child(
                div()
                    .id(("node-preview", self.browser.cursor))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(studio.orb_exclusion(details.relative())),
            )
            .child(actions)
    }

    pub(super) fn body(
        &self,
        editor: &Editor,
        studio: &Studio,
        p: Palette,
        cx: &Context<Studio>,
    ) -> Div {
        let b = &self.browser;
        let panel = col().size_full().p(px(18.)).gap(px(12.));
        let choices = if let Some(current) = b.selected() {
            row()
                .size_full()
                .gap(px(15.))
                .items_start()
                .child(self.options(p, studio, cx))
                .child(div().h_full().w(px(1.)).bg(p.stroke()))
                .child(self.detail(current, editor, studio, p, cx))
        } else {
            probe(
                div().size_full().child(blank(
                    Icon::Search,
                    "没找到相关节点",
                    "试试「分词」「词频」，或点上面的分类。",
                    p,
                )),
                "node-empty",
            )
        };
        panel
            .child(editor.form.orb_mark_field(0, self.search(p, cx), studio))
            .child(self.sections(p, studio, cx))
            .child(div().min_h_0().flex_1().child(choices))
    }
}

impl Node {
    fn tone(&self, p: Palette) -> u32 {
        let k = match self.group {
            "corpus" => 0,
            "terms" => 1,
            "counts" => 6,
            "topics" => 3,
            "network" => 4,
            "semantic" => 6,
            "flow" => 2,
            "export" => 7,
            "matrices" => 5,
            "tables" => 8,
            _ => 0,
        };
        gpui_liquid_glass::graph::color(p, k)
    }
}

#[cfg(feature = "capture")]
type Snapshot = (String, String, Vec<String>, usize);

#[cfg(feature = "capture")]
impl Editor {
    pub(crate) fn node_library_snapshot(&self) -> Option<Snapshot> {
        let b = &self.form.library.as_ref()?.browser;
        Some((
            if b.query.is_empty() {
                b.group.unwrap_or_default()
            } else {
                ""
            }
            .to_owned(),
            b.query.clone(),
            b.visible.iter().map(|&i| b.nodes[i].kind.clone()).collect(),
            b.cursor,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Browser, COMMON, CatalogEntry, ENTRIES, EXTENSIONS, GROUPS, px, row_offset};
    use crate::workflow;

    fn definitions() -> Vec<CatalogEntry> {
        // A workspace may supply its definitions in any order.
        ENTRIES
            .iter()
            .rev()
            .map(|entry| CatalogEntry {
                kind: entry.kind.into(),
                title: entry.title.into(),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn home_group_and_back_follow_the_same_order_as_keyboard_navigation() {
        let mut b = Browser::new(&definitions());
        assert!(b.home());
        assert_eq!(b.groups.len(), GROUPS.len());
        assert_eq!(b.selected_kind(), "corpus_input");
        assert!(
            b.visible
                .iter()
                .map(|&i| b.nodes[i].kind.as_str())
                .eq(COMMON.iter().copied())
        );
        for (i, group) in GROUPS.iter().enumerate() {
            b.browse(i + 1);
            assert_eq!(b.group, Some(group.id));
            let expected = ENTRIES
                .iter()
                .filter(|e| e.group == group.id)
                .map(|e| e.kind);
            assert!(
                b.visible
                    .iter()
                    .map(|&j| b.nodes[j].kind.as_str())
                    .eq(expected)
            );
            b.step(100);
            assert_eq!(b.cursor, b.visible.len() - 1);
            b.step(-100);
            assert_eq!(b.cursor, 0);
            b.back();
            assert!(b.home());
            assert_eq!(b.cursor, 0);
        }
    }

    #[test]
    fn exact_tab_names_show_the_tab_without_unrelated_example_hits() {
        let mut b = Browser::new(&definitions());
        let common = b.visible.clone();
        for (i, group) in GROUPS.iter().enumerate() {
            b.browse(i + 1);
            let expected = b.visible.clone();
            b.back();
            for name in [super::section_name(group), group.label] {
                b.filter(name);
                assert_eq!(b.visible, expected, "{name}");
            }
        }
        b.filter("常用");
        assert_eq!(b.visible, common);
    }

    #[test]
    fn search_is_global_prefers_exact_names_and_returns_to_the_open_group() {
        let mut defs = definitions();
        defs.iter_mut().find(|d| d.kind == "group").unwrap().title = "分组".into();
        let mut b = Browser::new(&defs);
        b.browse(2);
        assert_eq!(b.group, Some("terms"));
        let index = b.row_for("tokenize").unwrap();
        assert_eq!(b.choose(index), Some("tokenize"));
        for (query, kind) in [
            ("词频", "frequency_statistics"),
            ("分组", "group"),
            ("  EXcel 冻结  ", "save_xlsx"),
            ("TOKENIZE", "tokenize"),
        ] {
            b.filter(query);
            assert_eq!(b.choose(0), Some(kind), "{query}");
        }
        b.filter("unknown_node_no_matches");
        b.step(1);
        assert_eq!(b.choose(b.cursor), None);
        b.back();
        assert_eq!(b.choose(0), Some("clean_text"));
        b.back();
        assert!(b.home());
    }

    #[test]
    fn targets_follow_the_live_list_without_changing_the_choice() {
        let mut b = Browser::new(&definitions());
        assert_eq!(b.nodes.len(), ENTRIES.len());
        assert_eq!(
            b.target_for("tokenize").as_deref(),
            Some("node-option-tokenize")
        );
        assert_eq!(
            b.target_for("filter_terms").as_deref(),
            Some("node-group-terms")
        );
        assert_eq!(b.target_for("unknown"), None);
        assert_eq!(b.selected_kind(), "corpus_input");
        for (i, group) in GROUPS.iter().enumerate() {
            b.browse(i + 1);
            for e in ENTRIES.iter().filter(|e| e.group == group.id) {
                let row = b.row_for(e.kind).unwrap();
                assert_eq!(
                    b.target_for(e.kind),
                    Some(format!("node-option-{}", e.kind))
                );
                assert_eq!(b.nodes[b.visible[row]].kind, e.kind);
                assert_eq!(b.cursor, 0);
            }
        }
        b.filter("切词");
        assert_eq!(
            b.target_for("tokenize").as_deref(),
            Some("node-option-tokenize")
        );
        b.filter("nothing-matched");
        assert_eq!(
            b.target_for("tokenize").as_deref(),
            Some("node-group-terms")
        );
        assert!(b.selected().is_none());
        assert_eq!(b.query, "nothing-matched");
    }

    #[test]
    fn scrolling_a_row_into_view_only_moves_as_far_as_necessary() {
        assert_eq!(row_offset(2, px(0.), px(100.)), px(-26.));
        assert_eq!(row_offset(1, px(-26.), px(100.)), px(-26.));
        assert_eq!(row_offset(1, px(-86.), px(100.)), px(-43.));
        assert_eq!(row_offset(0, px(-43.), px(100.)), px(0.));
        assert_eq!(row_offset(3, px(0.), px(0.)), px(-129.));
    }

    #[test]
    fn a_workspace_extension_is_found_by_id_and_live_port_without_filling_absent_groups() {
        let plugin = CatalogEntry {
            kind: "wasm_0123456789abcdef".into(),
            title: "自定义表格处理".into(),
            outputs: vec![workflow::Port {
                label: "整理结果".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut b = Browser::new(std::slice::from_ref(&plugin));
        assert_eq!(b.groups.len(), 1);
        assert_eq!(b.groups[0].id, EXTENSIONS.id);
        for q in ["表格 整理结果", plugin.kind.as_str()] {
            b.filter(q);
            assert_eq!(b.choose(0), Some(plugin.kind.as_str()));
        }
    }
}
