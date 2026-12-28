//! Small, editable parameter tables. Only the current page owns GPUI inputs.
//! Keep the source objects so an unrelated edit cannot erase extra columns.
use super::*;

const PAGE: usize = 6;
const VALUES_PER_PAGE: usize = 4;

#[derive(Clone)]
pub(crate) enum CellKind {
    Line,
    Suggest(&'static [(&'static str, &'static str)]),
    Pick(Vec<(Value, String)>),
    Values,
}

#[derive(Clone)]
pub(crate) struct Column {
    key: &'static str,
    label: &'static str,
    width: Option<f32>,
    kind: CellKind,
}

impl Column {
    pub(crate) fn line(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            width: None,
            kind: CellKind::Line,
        }
    }

    pub(crate) fn suggest(
        key: &'static str,
        label: &'static str,
        choices: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            kind: CellKind::Suggest(choices),
            ..Self::line(key, label)
        }
    }

    pub(crate) fn pick(
        key: &'static str,
        label: &'static str,
        width: f32,
        choices: Vec<(Value, String)>,
    ) -> Self {
        Self {
            key,
            label,
            width: Some(width),
            kind: CellKind::Pick(choices),
        }
    }

    pub(crate) fn values(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            width: None,
            kind: CellKind::Values,
        }
    }

    fn layout(&self) -> Div {
        let d = col().min_w_0();
        match self.width {
            Some(width) => d.w(px(width)).flex_shrink_0(),
            None => d.flex_1(),
        }
    }

    fn binary(&self) -> bool {
        let CellKind::Pick(options) = &self.kind else {
            return false;
        };
        matches!(options.as_slice(), [(Value::Bool(a), _), (Value::Bool(b), _)] if a != b)
    }
}

#[derive(Clone)]
pub struct Spec {
    pub(crate) key: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Value>,
    pub(crate) blank: Value,
}

impl Spec {
    pub fn initial(&self) -> Value {
        Value::Array(self.rows.clone())
    }
}

fn input(value: &Value, w: &mut Window, cx: &mut Context<Studio>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).default_value(string(value)))
}

// An unchanged number, null or boolean must survive even if a preceding
// value was deleted. Preserve a numeric edit only if its spelling is exact.
fn scalar(original: &Value, edited: &str) -> Value {
    if string(original) == edited {
        return original.clone();
    }
    if (original.is_number() || original.is_boolean())
        && let Ok(parsed) = serde_json::from_str::<Value>(edited)
        && ((original.is_number() && parsed.is_number())
            || (original.is_boolean() && parsed.is_boolean()))
        && string(&parsed) == edited
    {
        return parsed;
    }
    Value::String(edited.to_owned())
}

enum Cell {
    Line(Entity<InputState>),
    Pick(Value),
    Values(Entries),
}

// A project checklist can hold thousands of selected values. Converting it to
// the first row of a compound filter must not create an input for each one.
struct Entries {
    values: Vec<Value>,
    start: usize,
    page: Vec<Entity<InputState>>,
}

impl Entries {
    fn new(raw: &Value, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut list = Self {
            values: rows(raw).to_vec(),
            start: 0,
            page: Vec::new(),
        };
        list.open(w, cx);
        list
    }

    fn open(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        self.page = self.values[self.start..]
            .iter()
            .take(VALUES_PER_PAGE)
            .map(|v| input(v, w, cx))
            .collect();
    }

    fn write(&self, values: &mut [Value], cx: &App) {
        for (value, entry) in values[self.start..].iter_mut().zip(&self.page) {
            *value = scalar(value, entry.read(cx).value().as_str());
        }
    }

    fn change(&mut self, action: Change, w: &mut Window, cx: &mut Context<Studio>) {
        let mut values = std::mem::take(&mut self.values);
        self.write(&mut values, cx);
        self.start = action.apply(&mut values, &json!(""), self.start, VALUES_PER_PAGE);
        self.values = values;
        self.open(w, cx);
        if matches!(action, Change::Add)
            && let Some(last) = self.page.last()
        {
            w.focus(&last.focus_handle(cx), cx);
        }
    }

    fn height(&self) -> f32 {
        38. * self.page.len().max(1) as f32
            + if self.values.len() > VALUES_PER_PAGE {
                34.
            } else {
                0.
            }
    }

    fn render(
        &self,
        (i, index, j): (usize, usize, usize),
        probe_id: &str,
        label: &str,
        p: Palette,
        cx: &Context<Studio>,
    ) -> Div {
        let button = |action: Change, glyph: Icon, tip: &'static str, id: String| {
            probe(
                div().flex_shrink_0().child(
                    ActionButton::new(
                        id.clone(),
                        tip,
                        cx.listener(move |s, _, w, cx| {
                            edit(s, i, cx, |t, cx| {
                                if let Some(Cell::Values(list)) = t.cell(index, j) {
                                    list.change(action, w, cx);
                                }
                            });
                        }),
                    )
                    .symbol_only(glyph)
                    .small()
                    .style(ButtonStyle::Plain),
                ),
                id,
            )
        };
        let mut list = col().min_w_0().flex_1().gap(px(4.));
        for (local, entry) in self.page.iter().enumerate() {
            let k = self.start + local;
            list = list.child(
                row()
                    .w_full()
                    .gap(px(2.))
                    .child(probe(
                        col().min_w_0().flex_1().child(
                            Input::new(entry)
                                .h(px(34.))
                                .aria_label(format!("{label} {}", k + 1)),
                        ),
                        format!("{probe_id}-{k}"),
                    ))
                    .child(button(
                        Change::Remove(k),
                        Icon::X,
                        "移除此值",
                        format!("{probe_id}-remove-{k}"),
                    )),
            );
        }
        let mut area = col().min_w_0().flex_1().gap(px(4.)).child(
            row()
                .w_full()
                .gap(px(2.))
                .items_start()
                .child(list)
                .child(button(
                    Change::Add,
                    Icon::Plus,
                    "添加筛选值",
                    format!("{probe_id}-add"),
                )),
        );
        let len = self.values.len();
        if len > VALUES_PER_PAGE {
            let mut nav = row().w_full().gap(px(3.));
            if self.start > 0 {
                nav = nav.child(button(
                    Change::Page(self.start - VALUES_PER_PAGE),
                    Icon::ArrowLeft,
                    "上一页筛选值",
                    format!("{probe_id}-previous"),
                ));
            }
            nav = nav.child(tiny(
                format!(
                    "{}–{} / {len}",
                    self.start + 1,
                    self.start + self.page.len()
                ),
                p,
            ));
            if self.start + VALUES_PER_PAGE < len {
                nav = nav.child(button(
                    Change::Page(self.start + VALUES_PER_PAGE),
                    Icon::ArrowRight,
                    "下一页筛选值",
                    format!("{probe_id}-next"),
                ));
            }
            area = area.child(nav);
        }
        area
    }
}

impl Cell {
    fn new(col: &Column, v: &Value, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        match &col.kind {
            CellKind::Line | CellKind::Suggest(_) => Self::Line(input(v, w, cx)),
            CellKind::Pick(options) => Self::Pick(
                options
                    .iter()
                    .find(|(key, _)| key == v)
                    .or_else(|| options.first())
                    .map(|(key, _)| key.clone())
                    .unwrap_or_default(),
            ),
            CellKind::Values => Self::Values(Entries::new(v, w, cx)),
        }
    }

    fn write(&self, column: &Column, object: &mut Value, cx: &App) {
        let old = &object[column.key];
        let next = match self {
            Self::Line(entry) => scalar(old, entry.read(cx).value().as_str()),
            Self::Pick(selected) => {
                // Missing optional fields display the first (executor default)
                // option. Merely viewing that default must not insert the key.
                if (old.is_null() || old == "")
                    && let CellKind::Pick(options) = &column.kind
                    && options.first().is_some_and(|(key, _)| key == selected)
                {
                    return;
                }
                selected.clone()
            }
            Self::Values(entries) => {
                let mut values = entries.values.clone();
                entries.write(&mut values, cx);
                Value::Array(values)
            }
        };
        if old != &next {
            object[column.key] = next;
        }
    }
}

pub struct Table {
    spec: Spec,
    start: usize,
    page: Vec<Vec<Cell>>,
}

impl Table {
    pub(super) fn orb_focused(&self, w: &Window, cx: &App) -> bool {
        let focused = |input: &Entity<InputState>| input.focus_handle(cx).is_focused(w);
        self.page.iter().flatten().any(|cell| match cell {
            Cell::Line(input) => focused(input),
            Cell::Values(entries) => entries.page.iter().any(focused),
            Cell::Pick(_) => false,
        })
    }

    pub fn new(spec: &Spec, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut table = Self {
            spec: spec.clone(),
            start: 0,
            page: Vec::new(),
        };
        table.open(0, w, cx);
        table
    }

    fn open(&mut self, start: usize, w: &mut Window, cx: &mut Context<Studio>) {
        let last = self.spec.rows.len().saturating_sub(1) / PAGE * PAGE;
        self.start = start.min(last);
        self.page = self
            .spec
            .rows
            .iter()
            .skip(self.start)
            .take(PAGE)
            .map(|record| {
                self.spec
                    .columns
                    .iter()
                    .map(|column| Cell::new(column, &record[column.key], w, cx))
                    .collect()
            })
            .collect();
    }

    fn update_page(&self, data: &mut [Value], cx: &App) {
        for (record, cells) in data.iter_mut().zip(&self.page) {
            for (column, cell) in self.spec.columns.iter().zip(cells) {
                cell.write(column, record, cx);
            }
        }
    }

    pub fn value(&self, cx: &App) -> Result<Value> {
        let mut records = self.spec.rows.clone();
        self.update_page(&mut records[self.start..], cx);
        Ok(Value::Array(records))
    }

    pub fn height(&self) -> f32 {
        let body = self
            .page
            .iter()
            .map(|cells| {
                cells
                    .iter()
                    .find_map(|cell| match cell {
                        Cell::Values(v) => Some(v.height()),
                        _ => None,
                    })
                    .unwrap_or(36.)
                    + 6.
            })
            .sum::<f32>();
        78. + body
    }

    fn change(&mut self, action: Change, w: &mut Window, cx: &mut Context<Studio>) {
        let mut records = std::mem::take(&mut self.spec.rows);
        self.update_page(&mut records[self.start..], cx);
        let start = action.apply(&mut records, &self.spec.blank, self.start, PAGE);
        self.spec.rows = records;
        self.open(start, w, cx);
        if matches!(action, Change::Add)
            && let Some(entry) = self.page.last().and_then(|cells| {
                cells.iter().find_map(|c| match c {
                    Cell::Line(entry) => Some(entry),
                    _ => None,
                })
            })
        {
            w.focus(&entry.focus_handle(cx), cx);
        }
    }

    pub fn render(&self, i: usize, p: Palette, scroll: &ScrollHandle, cx: &Context<Studio>) -> Div {
        let key = format!("form-table-{}", self.spec.key);
        let form = GlassForm::new(p);
        let mut panel = form
            .stack()
            .min_w_0()
            .flex_shrink_0()
            .rounded(p.radius(8., 15.))
            .border_1()
            .border_color(p.stroke())
            .bg(p.shade(8))
            .gap(px(6.))
            .px(px(8.))
            .py(px(7.));
        let mut header = row().w_full().gap(px(6.));
        for column in &self.spec.columns {
            header = header.child(
                column
                    .layout()
                    .when(column.binary(), |d| d.items_center())
                    .child(bold(column.label, 12., p.muted).truncate()),
            );
        }
        panel = panel
            .child(header.child(div().w(px(30.)).flex_shrink_0()))
            .child(hairline(p));
        for (local, cells) in self.page.iter().enumerate() {
            let index = self.start + local;
            let mut item = row().w_full().gap(px(6.)).items_start().flex_shrink_0();
            for (j, (column, cell)) in self.spec.columns.iter().zip(cells).enumerate() {
                let probe_id = format!("{key}-{}-{index}", column.key);
                let label = format!("第 {} 行{}", index + 1, column.label);
                let d = column.layout();
                let cell = match cell {
                    Cell::Line(entry) => {
                        let menu_id = format!("{probe_id}-choose");
                        let line = probe(
                            d.child(Input::new(entry).h(px(34.)).aria_label(label)),
                            probe_id,
                        );
                        if let CellKind::Suggest(options) = &column.kind {
                            let options = options
                                .iter()
                                .map(|&(key, name)| {
                                    Choice::command(format!("{name} · {key}"), key.to_owned())
                                })
                                .collect();
                            let picker = Picker::new(
                                menu_id.clone(),
                                "选择",
                                options,
                                cx.listener(move |s, value: &String, w, cx| {
                                    edit(s, i, cx, |t, cx| {
                                        if let Some(Cell::Line(entry)) = t.cell(index, j) {
                                            entry.update(cx, |state, cx| {
                                                state.set_value(value.clone(), w, cx)
                                            });
                                        }
                                    });
                                }),
                            )
                            .style(PickerStyle::Commands)
                            .probe(menu_id)
                            .track_scroll(scroll);
                            row()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.))
                                .child(line)
                                .child(picker)
                        } else {
                            line
                        }
                    }
                    Cell::Pick(Value::Bool(on)) if column.binary() => {
                        let toggle = Switch::new(
                            "table-toggle",
                            column.label,
                            *on,
                            cx.listener(move |s, _, _, cx| {
                                edit(s, i, cx, |t, _| {
                                    if let Some(Cell::Pick(Value::Bool(current))) = t.cell(index, j)
                                    {
                                        *current = !*current;
                                    }
                                });
                            }),
                        );
                        // Scope per-cell interaction state below the named cell,
                        // while the value stays in the original typed Pick cell.
                        d.items_center().child(
                            probe(row().child(toggle.accessory()), probe_id.clone())
                                .id(probe_id)
                                .aria_label(label),
                        )
                    }
                    Cell::Pick(selected) => {
                        let CellKind::Pick(options) = &column.kind else {
                            continue;
                        };
                        let choices = options
                            .iter()
                            .map(|(v, name)| Choice::new(name.clone(), v == selected, v.clone()))
                            .collect();
                        // The column header already names this control. Repeating
                        // that caption inside the picker crowds out its value.
                        let picker = Picker::new(
                            probe_id.clone(),
                            "",
                            choices,
                            cx.listener(move |s, value: &Value, _, cx| {
                                edit(s, i, cx, |t, _| {
                                    if let Some(Cell::Pick(current)) = t.cell(index, j) {
                                        *current = value.clone();
                                    }
                                });
                            }),
                        )
                        .style(PickerStyle::End)
                        .probe(probe_id)
                        .track_scroll(scroll);
                        d.child(picker)
                    }
                    Cell::Values(values) => values.render((i, index, j), &probe_id, &label, p, cx),
                };
                item = item.child(cell);
            }
            let remove = format!("{key}-remove-{index}");
            panel = panel.child(
                item.child(probe(
                    div().flex_shrink_0().child(
                        ActionButton::new(
                            remove.clone(),
                            format!("移除第 {} 行", index + 1),
                            cx.listener(move |s, _, w, cx| {
                                edit(s, i, cx, |t, cx| t.change(Change::Remove(index), w, cx));
                            }),
                        )
                        .symbol_only(Icon::Trash)
                        .small()
                        .style(ButtonStyle::Plain),
                    ),
                    remove,
                )),
            );
        }
        let len = self.spec.rows.len();
        let add = format!("{key}-add");
        let mut footer = row()
            .w_full()
            .gap(px(6.))
            .child(probe(
                div().flex_shrink_0().child(
                    form.tool(add.clone(), Icon::Plus, "新增一行")
                        .on_click(cx.listener(move |s, _, w, cx| {
                            edit(s, i, cx, |t, cx| t.change(Change::Add, w, cx));
                            if let Some(editor) = &s.editor
                                && !(i + 1..editor.form.fields.len())
                                    .any(|j| editor.form.visible(j))
                            {
                                editor.scroll.scroll_to_bottom();
                            }
                        })),
                ),
                add,
            ))
            .child(gap());
        if self.start > 0 {
            footer = footer.child(page_link(&key, i, self.start - PAGE, "上一页", p, cx));
        }
        let count = if len > PAGE {
            format!(
                "{}–{} / {len} 行",
                self.start + 1,
                self.start + self.page.len()
            )
        } else {
            format!("共 {len} 行")
        };
        footer = footer.child(tiny(count, p));
        if self.start + PAGE < len {
            footer = footer.child(page_link(&key, i, self.start + PAGE, "下一页", p, cx));
        }
        panel.child(footer)
    }

    fn cell(&mut self, index: usize, j: usize) -> Option<&mut Cell> {
        self.page
            .get_mut(index.checked_sub(self.start)?)?
            .get_mut(j)
    }
}

#[derive(Clone, Copy)]
enum Change {
    Add,
    Remove(usize),
    Page(usize),
}

impl Change {
    fn apply(
        self,
        records: &mut Vec<Value>,
        blank: &Value,
        mut start: usize,
        size: usize,
    ) -> usize {
        match self {
            Self::Add => {
                start = records.len();
                records.push(blank.clone());
            }
            Self::Remove(index) if index < records.len() => {
                records.remove(index);
            }
            Self::Page(index) => start = index,
            _ => {}
        }
        start.min(records.len().saturating_sub(1)) / size * size
    }
}

fn edit(
    studio: &mut Studio,
    i: usize,
    cx: &mut Context<Studio>,
    apply: impl FnOnce(&mut Table, &mut Context<Studio>),
) {
    if let Some(editor) = studio.editor.as_mut()
        && let Some(table) = editor.table_mut(i)
    {
        apply(table, cx);
        editor.error = None;
        cx.notify();
    }
}

fn page_link(
    key: &str,
    i: usize,
    start: usize,
    label: &'static str,
    p: Palette,
    cx: &Context<Studio>,
) -> Div {
    let id = format!("{key}-page-{}", start / PAGE);
    probe(
        div().child(
            GlassForm::new(p)
                .link(id.clone(), label)
                .on_click(cx.listener(move |s, _, w, cx| {
                    edit(s, i, cx, |t, cx| t.change(Change::Page(start), w, cx));
                })),
        ),
        id,
    )
}

#[cfg(test)]
mod tests {
    use super::{Change, Column, PAGE, VALUES_PER_PAGE, scalar};
    use serde_json::{Value, json};

    #[test]
    fn only_two_distinct_boolean_choices_use_a_switch() {
        let binary = |a, b| {
            Column::pick("x", "状态", 84., vec![(a, "开".into()), (b, "关".into())]).binary()
        };
        assert!(binary(json!(true), json!(false)));
        assert!(binary(json!(false), json!(true)));
        assert!(!binary(json!(true), json!(true)));
        assert!(!binary(json!("true"), json!("false")));
        assert!(!binary(json!(true), Value::Null));
    }

    #[test]
    fn scalar_edits_keep_exact_types_without_coercing_text() {
        assert_eq!(scalar(&json!(2025), "2026"), json!(2026));
        assert_eq!(scalar(&json!(true), "false"), json!(false));
        assert_eq!(scalar(&json!(2025), "001"), json!("001"));
        assert_eq!(scalar(&json!("2025"), "2026"), json!("2026"));
        assert_eq!(scalar(&Value::Null, ""), Value::Null);
        assert_eq!(scalar(&json!(10), "1e1"), json!("1e1"));
    }

    #[test]
    fn paging_rows_and_values_preserves_order_and_returns_from_an_empty_last_page() {
        for size in [PAGE, VALUES_PER_PAGE] {
            let mut records = (0..size * 3).map(Value::from).collect::<Vec<_>>();
            let add = json!({"field":"year","values":["2026"]});
            let last = Change::Add.apply(&mut records, &add, 0, size);
            assert_eq!(last, size * 3);
            assert_eq!(records[last], add);
            assert_eq!(
                Change::Page(usize::MAX).apply(&mut records, &add, 0, size),
                last
            );
            let previous = Change::Remove(last).apply(&mut records, &add, last, size);
            assert_eq!(previous, size * 2);
            let first = Change::Page(0).apply(&mut records, &add, previous, size);
            assert_eq!(first, 0);
            assert_eq!(Change::Remove(1).apply(&mut records, &add, first, size), 0);
            assert_eq!(records[1], 2);
            assert_eq!(records.last().unwrap(), &json!(3 * size - 1));
            records.truncate(1);
            assert_eq!(Change::Remove(0).apply(&mut records, &add, 0, size), 0);
            assert!(records.is_empty());
        }
    }
}
