//! Searchable project values. Only the visible list rows get GPUI elements.
//! A selection stays local to this sheet until it is explicitly accepted.
use super::*;
use gpui_liquid_glass::gpui::component::input::InputEvent;
use std::{collections::HashSet, sync::Arc};

type Entries = Vec<(String, String)>;
type Provider = Arc<dyn Fn(&Value) -> Entries + Send + Sync>;
#[derive(Clone, Default)]
pub struct Source {
    fixed: Entries,
    load: Option<Provider>,
    summary: Option<String>,
    single: Option<fn(&Value) -> bool>,
    caption: Option<fn(&str) -> &str>,
}
impl Item {
    pub fn combo(key: &str, label: &str, value: impl Into<String>, fixed: Entries) -> Self {
        Self {
            kind: Kind::Combo(Source {
                fixed,
                ..Default::default()
            }),
            ..Self::line(key, label, value)
        }
    }
    pub fn checklist(key: &str, label: &str, values: Vec<String>, fixed: Entries) -> Self {
        let value = serde_json::to_string(&values).expect("string list");
        Self {
            kind: Kind::Checklist(
                Source {
                    fixed,
                    ..Default::default()
                },
                values,
            ),
            ..Self::line(key, label, value)
        }
    }
    pub fn choices_from(mut self, f: impl Fn(&Value) -> Entries + Send + Sync + 'static) -> Self {
        if let Kind::Combo(s) | Kind::Checklist(s, _) = &mut self.kind {
            s.load = Some(Arc::new(f));
        }
        self
    }

    /// A translated caption can accompany the editable identifier without
    /// replacing it, so custom columns and saved mappings remain exact.
    pub(crate) fn value_caption(mut self, display: fn(&str) -> &str) -> Self {
        if let Kind::Combo(src) = &mut self.kind {
            src.caption = Some(display);
        }
        self
    }
    pub(super) fn has_value_caption(&self) -> bool {
        matches!(&self.kind, Kind::Combo(src) if src.caption.is_some())
    }

    /// Keep the list representation on disk, but let a scalar comparison
    /// replace the previous operand in one click instead of appending to it.
    pub(crate) fn single_when(mut self, predicate: fn(&Value) -> bool) -> Self {
        if let Kind::Checklist(source, _) = &mut self.kind {
            source.single = Some(predicate);
        }
        self
    }
}

fn value_label(value: &str) -> &str {
    if value.is_empty() {
        "空值 / 缺失"
    } else if value.trim().is_empty() {
        "空白字符"
    } else {
        value
    }
}

fn selected_keys(values: &[String], multi: bool) -> HashSet<String> {
    values
        .iter()
        .take(if multi { values.len() } else { 1 })
        .cloned()
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Completion {
    Discard,
    Repeat,
    Publish,
}

fn completion(sent: (u64, u64), current: (u64, u64)) -> Completion {
    if sent.0 != current.0 {
        Completion::Discard
    } else if sent.1 != current.1 {
        Completion::Repeat
    } else {
        Completion::Publish
    }
}

#[derive(Default)]
struct Catalog {
    rows: Entries,
    search: Vec<String>,
    bytes: usize,
}
impl Catalog {
    fn new(mut rows: Entries, selected: &[String]) -> Self {
        let mut seen = HashSet::new();
        rows.retain(|(value, _)| seen.insert(value.clone()));
        for value in selected {
            if seen.insert(value.clone()) {
                rows.push((value.clone(), value_label(value).into()));
            }
        }
        let search: Vec<_> = rows
            .iter()
            .map(|(v, label)| format!("{v}\n{label}").to_lowercase())
            .collect();
        let bytes = search.iter().map(String::len).sum();
        Self {
            rows,
            search,
            bytes,
        }
    }
    fn large(&self) -> bool {
        self.rows.len() > 4096 || self.bytes > 512 * 1024
    }
    fn matches(
        &self,
        query: &str,
        only: &HashSet<String>,
        picked_only: bool,
    ) -> (Vec<usize>, bool) {
        let normalized = query.to_lowercase();
        let terms: Vec<_> = normalized.split_whitespace().collect();
        let mut exact = false;
        let mut visible = Vec::new();
        let literal = query.trim();
        for (i, key) in self.search.iter().enumerate() {
            let value = &self.rows[i].0;
            if (!picked_only || only.contains(value)) && terms.iter().all(|s| key.contains(s)) {
                exact |= value == literal;
                visible.push(i);
            }
        }
        (visible, exact)
    }
}
pub(super) struct Chooser {
    index: usize,
    label: String,
    focus: FocusHandle,
    input: Entity<InputState>,
    catalog: Catalog,
    query: String,
    visible: Vec<usize>,
    exact: bool,
    revision: u64,
    active: usize,
    scroll: UniformListScrollHandle,
    multi: bool,
    values: Vec<String>,
    selected: HashSet<String>,
    picked_only: bool,
    loading: bool,
}
impl Chooser {
    pub(super) fn orb_query(&self) -> (usize, bool) {
        (self.index, self.multi)
    }
    pub(super) fn orb_focused(&self, w: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(w)
    }
    #[cfg(feature = "capture")]
    pub(super) fn count(&self) -> Option<usize> {
        (!self.loading).then_some(self.visible.len())
    }
    fn ticket(&self) -> (u64, u64) {
        (self.input.entity_id().as_u64(), self.revision)
    }
    fn ready(&self, ticket: (u64, u64)) -> bool {
        !self.loading && self.ticket() == ticket
    }

    fn refresh(&mut self, cx: &mut Context<Studio>) {
        self.revision = self.revision.wrapping_add(1);
        self.visible.clear();
        self.exact = false;
        self.active = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        // Only one search owns this list. Typing again records the latest
        // query instead of cloning the list or starting additional scans.
        if self.loading {
            return;
        }
        if !self.catalog.large() {
            (self.visible, self.exact) =
                self.catalog
                    .matches(&self.query, &self.selected, self.picked_only);
            return;
        }
        let ticket = self.ticket();
        let query = self.query.clone();
        let picked_only = self.picked_only;
        let catalog = std::mem::take(&mut self.catalog);
        let selected = std::mem::take(&mut self.selected);
        self.loading = true;
        cx.spawn(async move |weak, cx| {
            let (catalog, selected, result) = cx
                .background_spawn(async move {
                    let result = catalog.matches(&query, &selected, picked_only);
                    (catalog, selected, result)
                })
                .await;
            let _ = weak.update(cx, move |s, cx| {
                let Some(current) = s.chooser_mut() else {
                    return;
                };
                let status = completion(ticket, current.ticket());
                if status == Completion::Discard {
                    return;
                }
                current.catalog = catalog;
                current.selected = selected;
                current.loading = false;
                if status == Completion::Publish {
                    (current.visible, current.exact) = result;
                } else {
                    current.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn custom(&self) -> Option<&str> {
        let q = self.query.trim();
        (!self.loading && !q.is_empty() && !self.picked_only && !self.exact).then_some(q)
    }
    fn pick(&mut self, value: String, cx: &mut Context<Studio>) {
        if !self.multi {
            self.values = vec![value];
            return;
        }
        if self.selected.insert(value.clone()) {
            self.values.push(value);
        } else {
            self.selected.remove(&value);
            self.values.retain(|v| v != &value);
        }
        if self.picked_only {
            self.refresh(cx);
        }
    }
    fn all(&mut self, select: bool, cx: &mut Context<Studio>) {
        if select {
            for &i in &self.visible {
                let key = &self.catalog.rows[i].0;
                if self.selected.insert(key.clone()) {
                    self.values.push(key.clone());
                }
            }
        } else {
            for &i in &self.visible {
                self.selected.remove(&self.catalog.rows[i].0);
            }
            self.values.retain(|key| self.selected.contains(key));
        }
        if self.picked_only {
            self.refresh(cx);
        }
    }
}
impl Editor {
    fn draft(&self, cx: &App) -> Value {
        // Providers only inspect dependencies. An unfinished sibling must not
        // prevent the user from browsing fields or fixing a selection.
        let mut draft = json!({});
        for (item, control) in self.form.fields.iter().zip(&self.controls) {
            if item.key.is_empty()
                || matches!(control, Control::Table(_))
                || matches!(item.kind, Kind::Checklist(..))
            {
                continue;
            }
            draft[&item.key] = match control {
                Control::Line(v) => json!(v.read(cx).value().to_string()),
                Control::Multi(v, _) => json!(v.read(cx).value().to_string()),
                _ => match &item.kind {
                    Kind::Flag => json!(item.value == "true"),
                    _ => json!(item.value),
                },
            };
        }
        draft
    }

    pub(super) fn combobox(
        &self,
        i: usize,
        input: &Entity<InputState>,
        item: &Item,
        p: Palette,
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Div {
        let id = format!("form-choose-{}", item.key);
        let caption = match &item.kind {
            Kind::Combo(src) => src.caption.and_then(|display| {
                let value = input.read(cx).value();
                let key = value.trim();
                let translated = display(key);
                (translated != key).then(|| translated.to_owned())
            }),
            _ => None,
        };
        // Keep the caption, input and picker together when the orb needs to move.
        studio.orb_form_action(
            row()
                .w_full()
                .gap(px(10.))
                .flex_shrink_0()
                .child(
                    col()
                        .min_w_0()
                        .flex_1()
                        .child(bold(item.label.clone(), 13.5, p.ink))
                        .when_some(caption, |d, caption| d.child(tiny(caption, p))),
                )
                .child(
                    self.mark_probe(
                        studio,
                        col()
                            .w(px(252.))
                            .min_w_0()
                            .child(Input::new(input).h(px(35.)).aria_label(item.label.clone())),
                        format!("form-input-{}", item.key),
                    ),
                )
                .child(
                    self.mark_probe(
                        studio,
                        div().flex_shrink_0().child(
                            ActionButton::new(
                                ("form-choices", i),
                                "选择",
                                cx.listener(move |s, _, w, cx| s.open_choices(i, w, cx)),
                            )
                            .small()
                            .icon(Icon::Search),
                        ),
                        id,
                    ),
                ),
        )
    }
    pub(super) fn checklist(
        &self,
        i: usize,
        item: &Item,
        source: &Source,
        picked: &[String],
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Div {
        let summary = source.summary.clone().unwrap_or_else(|| {
            picked
                .iter()
                .take(2)
                .map(|v| {
                    source
                        .fixed
                        .iter()
                        .find(|(value, _)| value == v)
                        .map_or(value_label(v), |(_, label)| label.as_str())
                })
                .collect::<Vec<_>>()
                .join("、")
        });
        let detail = if picked.is_empty() {
            "选择或添加".to_owned()
        } else if summary.is_empty() {
            format!("已选 {} 项", count(picked.len()))
        } else {
            format!("已选 {} 项 · {summary}", count(picked.len()))
        };
        let id = format!("form-choose-{}", item.key);
        self.mark_probe(
            studio,
            col().flex_shrink_0().w_full().min_w_0().child(
                ListRow::new(("form-choices", i), item.label.clone())
                    .detail(detail)
                    .disclosure()
                    .on_select(cx.listener(move |s, _, w, cx| s.open_choices(i, w, cx))),
            ),
            id,
        )
    }
}
impl Studio {
    fn chooser_mut(&mut self) -> Option<&mut Chooser> {
        self.editor.as_mut()?.chooser.as_mut()
    }
    pub(crate) fn chooser_active(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.chooser.is_some())
    }
    fn open_choices(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(item) = editor.form.fields.get(index) else {
            return;
        };
        let (multi, source, values) = match &item.kind {
            Kind::Checklist(src, v) => (true, src.clone(), v.clone()),
            Kind::Combo(src) => {
                let Control::Line(current) = &editor.controls[index] else {
                    return;
                };
                let value = current.read(cx).value().to_string();
                (
                    false,
                    src.clone(),
                    if value.is_empty() {
                        vec![]
                    } else {
                        vec![value]
                    },
                )
            }
            _ => return,
        };
        let draft = editor.draft(cx);
        let multi = multi && !source.single.is_some_and(|predicate| predicate(&draft));
        let input = cx.new(|cx| {
            InputState::new(w, cx).placeholder(if multi {
                "搜索候选值，也可添加自定义值"
            } else {
                "搜索候选值或直接输入"
            })
        });
        cx.observe(&input, |s, input, cx| {
            let Some(f) = s.chooser_mut().filter(|f| f.input == input) else {
                return;
            };
            let value = input.read(cx).value();
            if value.as_str() != f.query {
                f.query = value.to_string();
                f.refresh(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&input, w, |s, input, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(f) = s.chooser_mut().filter(|c| &c.input == input)
            {
                let active = (!f.visible.is_empty()).then_some(f.active);
                s.pick_choice(active, w, cx);
            }
        })
        .detach();
        let needs_load = source.load.is_some();
        let mut chooser = Chooser {
            index,
            label: item.label.clone(),
            focus: cx.focus_handle(),
            input: input.clone(),
            catalog: Catalog::default(),
            query: String::new(),
            visible: Vec::new(),
            exact: false,
            revision: 0,
            active: 0,
            scroll: Default::default(),
            multi,
            selected: HashSet::new(),
            values: Vec::new(),
            picked_only: false,
            loading: needs_load,
        };
        if let Some(load) = source.load {
            let token = input.clone();
            cx.spawn(async move |weak, cx| {
                let (catalog, selected, values) = cx
                    .background_spawn(async move {
                        let catalog = Catalog::new(load(&draft), &values);
                        let selected = selected_keys(&values, multi);
                        (catalog, selected, values)
                    })
                    .await;
                let _ = weak.update(cx, move |s, cx| {
                    // An old project scan must never populate a later editor.
                    if let Some(current) = s.chooser_mut().filter(|f| f.input == token) {
                        current.catalog = catalog;
                        current.selected = selected;
                        current.values = values;
                        current.loading = false;
                        current.refresh(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            chooser.catalog = Catalog::new(source.fixed, &values);
            chooser.selected = selected_keys(&values, multi);
            chooser.values = values;
            chooser.refresh(cx);
        }
        editor.chooser = Some(chooser);
        input.update(cx, |v, cx| v.focus(w, cx));
        cx.notify();
    }
    pub(crate) fn choices_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.chooser_mut() else {
            return;
        };
        let modifiers = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "escape" => self.close_choices(false, w, cx),
            "enter" if modifiers.control || modifiers.platform => {
                if f.multi {
                    self.close_choices(true, w, cx)
                } else {
                    self.pick_choice(None, w, cx);
                }
            }
            "up" | "down" if !f.visible.is_empty() => {
                let n = f.visible.len();
                let step = if e.keystroke.key.as_str() == "up" {
                    n - 1
                } else {
                    1
                };
                f.active = (f.active + step) % n;
                f.scroll.scroll_to_item(f.active, ScrollStrategy::Nearest);
            }
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    fn pick_choice(&mut self, pos: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.chooser_mut() else {
            return;
        };
        if f.loading {
            return;
        }
        if let Some(pos) = pos {
            let Some(&i) = f.visible.get(pos) else {
                return;
            };
            f.active = pos;
            f.pick(f.catalog.rows[i].0.clone(), cx);
        } else if let Some(value) = f.custom().map(str::to_owned) {
            let search = value.to_lowercase();
            f.catalog.bytes += search.len();
            f.catalog.search.push(search);
            f.catalog.rows.push((value.clone(), value.clone()));
            f.pick(value, cx);
            f.input
                .update(cx, |s, cx| s.set_value(String::new(), w, cx));
        } else {
            return;
        }
        if !f.multi {
            self.close_choices(true, w, cx);
        } else {
            f.input.update(cx, |v, cx| v.focus(w, cx));
            cx.notify();
        }
    }
    pub(super) fn close_choices(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if apply && editor.chooser.as_ref().is_some_and(|f| f.loading) {
            return;
        }
        let Some(chooser) = editor.chooser.take() else {
            return;
        };
        let i = chooser.index;
        w.focus(&editor.focus, cx);
        if apply {
            editor.error = None;
            let item = &mut editor.form.fields[i];
            match &mut item.kind {
                Kind::Checklist(src, values) => {
                    src.summary = Some(
                        chooser
                            .values
                            .iter()
                            .take(2)
                            .map(|v| {
                                chooser
                                    .catalog
                                    .rows
                                    .iter()
                                    .find(|(key, _)| key == v)
                                    .map_or(value_label(v), |(_, name)| name.as_str())
                            })
                            .collect::<Vec<_>>()
                            .join("、"),
                    );
                    item.value = serde_json::to_string(&chooser.values).expect("string list");
                    *values = chooser.values;
                }
                Kind::Combo(_) if let Control::Line(input) = &editor.controls[i] => {
                    if let Some(value) = chooser.values.into_iter().next() {
                        input.update(cx, |v, cx| v.set_value(value, w, cx));
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }
}
impl Chooser {
    pub(super) fn render(
        &self,
        w: &Window,
        p: Palette,
        studio: &Studio,
        parent: &Form,
        cx: &Context<Studio>,
    ) -> Div {
        let n = self.visible.len();
        let ticket = self.ticket();
        let form = GlassForm::new(p);
        let width = 644f32.min(f32::from(w.viewport_size().width) - 50.);
        let height = 632f32.min(f32::from(w.viewport_size().height) - 62.);
        let summary = if self.loading {
            "正在读取项目…".into()
        } else if self.multi {
            format!("已选 {} 项　匹配 {} 项", count(self.values.len()), count(n))
        } else {
            format!("共 {} 项", count(n))
        };
        let controls = row()
            .w_full()
            .gap(px(6.))
            .px(px(20.))
            .h(px(41.))
            .flex_shrink_0()
            .child(tiny(summary, p))
            .child(gap())
            .when(self.multi && !self.loading, |d| {
                d.child(Checkbox::new(
                    "choice-picked",
                    "只看已选",
                    self.picked_only,
                    cx.listener(move |s, &on: &bool, _, cx| {
                        if let Some(f) = s.chooser_mut().filter(|f| f.ready(ticket)) {
                            f.picked_only = on;
                            f.refresh(cx);
                            cx.notify();
                        }
                    }),
                ))
                .child(form.link("choice-all", "全选匹配项").on_click(cx.listener(
                    move |s, _, _, cx| {
                        if let Some(f) = s.chooser_mut().filter(|f| f.ready(ticket)) {
                            f.all(true, cx);
                            cx.notify();
                        }
                    },
                )))
                .child(
                    form.link("choice-clear", "清除匹配项")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(f) = s.chooser_mut().filter(|f| f.ready(ticket)) {
                                f.all(false, cx);
                                cx.notify();
                            }
                        })),
                )
            });
        let mut body = col().flex_1().min_h_0().relative();
        if n > 0 {
            let list = uniform_list(
                "choice-list",
                n,
                cx.processor(move |s, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|pos| {
                            let f = s.editor.as_ref()?.chooser.as_ref()?;
                            let index = *f.visible.get(pos)?;
                            let (value, label) = f.catalog.rows.get(index)?;
                            let picked = f.selected.contains(value);
                            let highlight = f.active == pos;
                            let tip = if label == value {
                                label.clone()
                            } else {
                                format!("{label}  ·  {value}")
                            };
                            let mut entry = ListRow::new(("choice", index), label.clone())
                                .checked(picked)
                                .on_select(cx.listener(move |s, _, w, cx| {
                                    if s.chooser_mut().is_some_and(|c| {
                                        c.ready(ticket) && c.visible.get(pos) == Some(&index)
                                    }) {
                                        s.pick_choice(Some(pos), w, cx);
                                    }
                                }));
                            if !label.contains(value) {
                                entry = entry.detail(value.clone());
                            }
                            Some(probe(
                                row().w_full().h(px(51.)).px(px(12.)).child(
                                    div()
                                        .id(("choice-detail", index))
                                        .w_full()
                                        .rounded(p.radius(7., 13.))
                                        .when(highlight, |d| d.bg(rgb(p.selected)))
                                        .child(entry)
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, w, _| {
                                            w.prevent_default()
                                        }),
                                ),
                                format!("choice-row-{pos}"),
                            ))
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            body = body.child(list).child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll)),
            );
        } else {
            body = body
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(bold(
                    if self.loading {
                        "正在读取候选值…"
                    } else if self.picked_only {
                        "没有匹配的已选项"
                    } else {
                        "没有匹配的候选值"
                    },
                    14.,
                    ink(p),
                ))
                .child(tiny(
                    if self.loading {
                        "可以先输入搜索词"
                    } else if self.picked_only {
                        "取消「只看已选」后可继续选择"
                    } else {
                        "可在上方输入自定义值，按 Enter 添加"
                    },
                    p,
                ));
        }
        let input = probe(
            col()
                .flex_1()
                .min_w_0()
                .child(search_field(p, &self.input).aria_label("搜索候选值")),
            "choice-search",
        );
        let search = row()
            .w_full()
            .px(px(20.))
            .gap(px(9.))
            .flex_shrink_0()
            .child(parent.orb_mark_field(self.index, input, studio))
            .when(self.custom().is_some(), |d| {
                d.child(probe(
                    div().child(
                        form.secondary(
                            "choice-custom",
                            if self.multi {
                                "添加此值"
                            } else {
                                "使用输入值"
                            },
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.chooser_mut().is_some_and(|f| f.ready(ticket)) {
                                s.pick_choice(None, w, cx)
                            }
                        })),
                    ),
                    "choice-custom",
                ))
            });
        let panel = frosted_sheet(p)
            .id("choose-project-value")
            .track_focus(&self.focus)
            .w(px(width))
            .h(px(height))
            .role(Role::Dialog)
            .aria_label(self.label.clone())
            .child(
                row()
                    .px(px(18.))
                    .gap(px(10.))
                    .h(px(56.))
                    .flex_shrink_0()
                    .child(
                        mini("choice-return", Icon::ArrowLeft, "返回参数", p)
                            .on_click(cx.listener(|s, _, w, cx| s.close_choices(false, w, cx))),
                    )
                    .child(heading(self.label.clone(), p))
                    .child(gap())
                    .child(tiny(if self.multi { "可多选" } else { "单选" }, p)),
            )
            .child(search)
            .child(controls)
            .child(hairline(p))
            .child(body)
            .child(hairline(p))
            .child(
                row()
                    .px(px(20.))
                    .h(px(56.))
                    .gap(px(10.))
                    .flex_shrink_0()
                    .child(tiny(
                        if self.multi {
                            "↑ ↓ 移动　Enter 勾选　Ctrl + Enter 确认"
                        } else {
                            "↑ ↓ 移动　Enter 选择　Esc 返回"
                        },
                        p,
                    ))
                    .child(gap())
                    .child(
                        form.secondary("choice-close", "取消")
                            .on_click(cx.listener(|s, _, w, cx| s.close_choices(false, w, cx))),
                    )
                    .when(self.multi && !self.loading, |d| {
                        d.child(probe(
                            div().child(
                                button("choice-confirm", Icon::Check, "确认选择", true, cx)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if s.chooser_mut().is_some_and(|f| f.ready(ticket)) {
                                            s.close_choices(true, w, cx)
                                        }
                                    })),
                            ),
                            "choice-confirm",
                        ))
                    }),
            )
            .tab_group()
            .focus_trap("choose-project-value", &self.focus);
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(tint(0x071629, if p.dark { 125 } else { 74 }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(panel)
    }
}
#[cfg(test)]
mod tests {
    use super::{Catalog, Completion, completion, selected_keys};
    use std::collections::HashSet;
    #[test]
    fn selected_empty_values_and_stale_values_are_visible_and_removable() {
        let originals = vec![String::new(), "stale".into(), String::new(), "   ".into()];
        let c = Catalog::new(vec![("x".into(), "项目项".into())], &originals);
        let mut selected = selected_keys(&originals, true);
        assert_eq!(c.matches("", &selected, true).0, vec![1, 2, 3]);
        assert_eq!(c.matches("缺失", &selected, true).0, vec![1]);
        assert_eq!(c.rows[1].0, "");
        selected.remove(&c.rows[1].0);
        assert_eq!(c.matches("", &selected, true).0, vec![2, 3]);
        assert_eq!(
            selected_keys(&originals, false),
            HashSet::from([String::new()])
        );
    }

    #[test]
    fn large_search_coalesces_changes_without_publishing_to_a_reopened_picker() {
        let c = Catalog::new(
            (0..5000)
                .map(|i| (format!("d{i}"), format!("论文 {i}")))
                .collect(),
            &[],
        );
        assert!(c.large());
        assert!(!Catalog::new(vec![("a".into(), "小列表".into())], &[]).large());
        assert!(Catalog::new(vec![("a".into(), "大".repeat(180000))], &[]).large());
        assert_eq!(
            c.matches("论文 d4999", &HashSet::new(), false),
            (vec![4999], false)
        );
        assert_eq!(
            c.matches("d4999", &HashSet::new(), false),
            (vec![4999], true)
        );
        assert_eq!(completion((1, 3), (1, 3)), Completion::Publish);
        assert_eq!(completion((1, 3), (1, 20)), Completion::Repeat);
        assert_eq!(completion((1, 3), (2, 3)), Completion::Discard);
    }
    #[test]
    fn picker_searches_title_and_id_preserves_whole_values_and_orphans() {
        let c = Catalog::new(
            vec![
                ("d1".into(), "Science, 海洋".into()),
                ("d1".into(), "Duplicate".into()),
                ("d2".into(), "Science 2".into()),
            ],
            &["x,y".into(), "d1".into()],
        );
        let selected = HashSet::from(["d1".into()]);
        assert_eq!(c.matches("d1 SCIEN 海", &selected, false), (vec![0], false));
        assert_eq!(c.matches("science", &selected, true), (vec![0], false));
        assert_eq!(c.matches("x,y", &selected, false), (vec![2], true));
    }
}
