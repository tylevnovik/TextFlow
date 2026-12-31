use super::*;
mod choices;
mod comparison;
mod field;
pub(crate) use field::FieldRole;
mod guide;
mod library;
mod node;
mod orb;
mod role;
pub(crate) use role::FormRole;
mod search;
mod select;
pub(crate) mod table;
use choices::{Chooser, Source};
use gpui_liquid_glass::{
    ActionButton, ButtonStyle, Checkbox, ControlStyle, Form as GlassForm, ListRow, Stepper,
    field_message, gpui::base::FocusTrapElement,
};

fn probe(view: Div, _id: impl Into<String>) -> Div {
    #[cfg(feature = "capture")]
    let view = {
        let id = _id.into();
        view.on_children_prepainted(move |bounds, _, cx| {
            if let Some(b) = bounds.first() {
                gpui_liquid_glass::capture::record(&id, &[*b], cx);
            }
        })
    };
    view
}

// The stepper and tab strips have equal-width hit areas. Use each
// instance's measured box so the replay works with repeated controls and DPI.
fn probe_segments<const N: usize>(view: Div, ids: [String; N], studio: &Studio) -> Div {
    let regions = row().absolute().inset_0().children(ids.iter().map(|id| {
        studio.orb_mark(
            div().relative().flex_1().h_full(),
            coach::Subject::Control(id.clone().into()),
        )
    }));
    let view = view.relative().child(regions);
    #[cfg(feature = "capture")]
    let view = view.on_children_prepainted(move |bounds, _, cx| {
        if let Some(mut b) = bounds.first().copied() {
            b.size.width *= 1. / N as f32;
            for id in &ids {
                gpui_liquid_glass::capture::record(id, &[b], cx);
                b.origin.x += b.size.width;
            }
        }
    });
    view
}
use anyhow::{Result, ensure};
use std::{cell::Cell, rc::Rc};

type Commit =
    Box<dyn Fn(&mut Studio, Value, &Editor, &mut Window, &mut Context<Studio>) -> Result<()>>;
type Forecast = Box<dyn Fn(&Value) -> Result<textflow_core::resources::Forecast>>;
type FieldVisibility = Box<dyn Fn(&[Item], &str) -> bool>;
type LiveHint = (&'static str, Box<dyn Fn(&Value) -> String>);
type PreviousStep = Box<dyn Fn(&mut Studio, Value, &mut Window, &mut Context<Studio>)>;
type ChoicePreview = Box<dyn Fn(&[Item]) -> (String, String)>;
pub type Card = (&'static str, &'static str, &'static str, Icon);

pub enum Intent {
    Edit(Commit),
    Read,
}

#[derive(Clone)]
pub enum Kind {
    Line,
    Number(node::Step),
    Combo(Source),
    Checklist(Source, Vec<String>),
    Table(Box<table::Spec>),
    Multi(f32),
    Pick(Vec<(String, String)>),
    Cards(Vec<Card>),
    Info,
    Flag,
}

#[derive(Clone)]
pub struct Item {
    pub(crate) field_role: FieldRole,
    pub key: String,
    pub label: String,
    pub value: String,
    pub kind: Kind,
    pub hint: String,
    choice_hint: Option<fn(&str) -> &'static str>,
    paired_rows: Option<Rc<[[String; 2]]>>,
    comparison: Option<Rc<comparison::Columns>>,
    picture: Option<(std::sync::Arc<RenderImage>, f32)>,
    expandable: bool,
    pub required: bool,
}

impl Item {
    pub fn cards(key: &str, label: &str, selected: &str, options: Vec<Card>) -> Self {
        Self {
            kind: Kind::Cards(options),
            ..Self::line(key, label, selected)
        }
    }
    pub fn line(key: &str, label: &str, value: impl Into<String>) -> Self {
        Self {
            field_role: FieldRole::General,
            key: key.into(),
            label: label.into(),
            value: value.into(),
            kind: Kind::Line,
            hint: String::new(),
            choice_hint: None,
            paired_rows: None,
            comparison: None,
            picture: None,
            expandable: false,
            required: false,
        }
    }
    pub(crate) fn illustration(
        label: &str,
        image: std::sync::Arc<RenderImage>,
        ratio: f32,
    ) -> Self {
        Self {
            picture: Some((image, ratio)),
            ..Self::note(label, "")
        }
    }
    pub fn keyed(mut self, key: &str) -> Self {
        self.key = key.to_owned();
        self
    }
    pub fn note(label: &str, value: impl Into<String>) -> Self {
        Self {
            kind: Kind::Info,
            ..Self::line("", label, value)
        }
    }
    /// Keep matched rows aligned at both dialog sizes, even when one side
    /// wraps. The standard copy button produces two tab-separated columns.
    pub fn paired_note(label: &str, rows: Vec<[String; 2]>) -> Self {
        let value = rows
            .iter()
            .map(|pair| {
                pair.each_ref()
                    .map(|cell| cell.replace(['\r', '\n', '\t'], " "))
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            paired_rows: Some(rows.into()),
            ..Self::note(label, value)
        }
    }

    fn note_body(&self, p: Palette) -> Div {
        if let Some(pair) = &self.comparison {
            return pair.render(p);
        }
        let Some(rows) = &self.paired_rows else {
            return text(self.value.clone(), 13.5, ink(p)).line_height(px(22.));
        };
        let mut body = col().gap(px(5.));
        for (i, pair) in rows.iter().enumerate() {
            if i > 0 {
                body = body.child(hairline(p));
            }
            body = body.child(
                row()
                    .items_start()
                    .w_full()
                    .gap(px(12.))
                    .children(pair.iter().map(|value| {
                        let cell = if i == 0 {
                            bold(value.clone(), 13., p.blue)
                        } else {
                            text(value.clone(), 13., ink(p))
                        };
                        cell.flex_1().min_w_0().line_height(px(19.))
                    })),
            );
        }
        body
    }
    pub fn flag(key: &str, label: &str, value: bool) -> Self {
        Self {
            kind: Kind::Flag,
            ..Self::line(key, label, value.to_string())
        }
    }
    pub fn pick(
        key: &str,
        label: &str,
        value: impl Into<String>,
        options: Vec<(String, String)>,
    ) -> Self {
        Self {
            kind: Kind::Pick(options),
            ..Self::line(key, label, value)
        }
    }
    pub(crate) fn table(key: &str, label: &str, spec: table::Spec) -> Self {
        let value = spec.initial().to_string();
        Self {
            kind: Kind::Table(Box::new(spec)),
            ..Self::line(key, label, value)
        }
    }
    pub fn number(mut self, ui: Option<&Value>, initial: &Value) -> Self {
        self.kind = Kind::Number(node::Step::new(ui, initial));
        self
    }
    pub fn multi(mut self, height: f32) -> Self {
        self.kind = Kind::Multi(height);
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }
    pub fn choice_hint(mut self, explain: fn(&str) -> &'static str) -> Self {
        self.choice_hint = Some(explain);
        self
    }

    fn current_hint(&self) -> &str {
        self.choice_hint
            .map_or(&self.hint, |explain| explain(&self.value))
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

pub struct Form {
    pub forecast: Option<Forecast>,
    pub title: String,
    pub detail: String,
    pub confirm: &'static str,
    pub(crate) guide_on_request: Option<&'static str>,
    pub fields: Vec<Item>,
    pub intent: Intent,
    node: Option<node::Panel>,
    library: Option<Box<library::Library>>,
    field_visibility: Option<FieldVisibility>,
    live_hint: Option<LiveHint>,
    choice_preview: Option<(usize, ChoicePreview)>,
    previous: Option<PreviousStep>,
    dismiss_label: &'static str,
    role: FormRole,
}
impl Form {
    pub fn new(title: impl Into<String>, fields: Vec<Item>) -> Self {
        Self {
            title: title.into(),
            fields,
            forecast: None,
            detail: String::new(),
            confirm: "完成",
            guide_on_request: None,
            intent: Intent::Read,
            node: None,
            library: None,
            field_visibility: None,
            live_hint: None,
            choice_preview: None,
            previous: None,
            dismiss_label: "取消",
            role: FormRole::default(),
        }
    }
    /// The source reader keeps the title and ID separately copyable. In short
    /// windows they can share one row to leave more space for the source.
    pub fn document(title: &str, name: &str, id: &str, body: Item) -> Self {
        Self::new(
            title,
            vec![Item::note("标题", name), Item::note("文档编号", id), body],
        )
        .with_role(FormRole::SourceDocument)
    }

    /// Keep comparison and selection forms unobstructed. A manual coach
    /// request still follows the current field and falls back to this guide.
    pub(crate) fn guide_on_request(mut self, help: &'static str) -> Self {
        self.guide_on_request = Some(help);
        self
    }
    pub fn is_document(&self) -> bool {
        self.has_role(FormRole::SourceDocument)
    }
    /// A shared rule for rendering and validation. Hidden text inputs keep
    /// their draft so toggling a switch back on does not lose an edit.
    pub fn show_fields_when(mut self, rule: impl Fn(&[Item], &str) -> bool + 'static) -> Self {
        self.field_visibility = Some(Box::new(rule));
        self
    }
    /// A read-only, bounded projection of the current draft. Never edit the
    /// form or call the workspace worker from a paint callback.
    pub fn live_hint(
        mut self,
        after: &'static str,
        hint: impl Fn(&Value) -> String + 'static,
    ) -> Self {
        self.live_hint = Some((after, Box::new(hint)));
        self
    }
    fn first_actionable(&self) -> Option<usize> {
        self.fields
            .iter()
            .enumerate()
            .position(|(i, item)| self.visible(i) && !matches!(item.kind, Kind::Info))
    }
    pub fn detail(mut self, s: impl Into<String>) -> Self {
        self.detail = s.into();
        self
    }
    pub fn previous(
        mut self,
        cb: impl Fn(&mut Studio, Value, &mut Window, &mut Context<Studio>) + 'static,
    ) -> Self {
        self.previous = Some(Box::new(cb));
        self
    }
    pub fn dismiss_label(mut self, label: &'static str) -> Self {
        self.dismiss_label = label;
        self
    }
    /// Keep a concise summary above the controls and a copyable, scrollable
    /// breakdown below them. Both reflect the same pending choice.
    pub fn choice_preview(
        mut self,
        label: &str,
        preview: impl Fn(&[Item]) -> (String, String) + 'static,
    ) -> Self {
        let index = self.fields.len();
        self.fields.push(Item::note(label, ""));
        self.choice_preview = Some((index, Box::new(preview)));
        self.refresh_preview();
        self
    }
    pub(crate) fn refresh_preview(&mut self) {
        if let Some((index, preview)) = &self.choice_preview {
            let (detail, text) = preview(&self.fields);
            self.detail = detail;
            self.fields[*index].value = text;
        }
    }
    pub fn forecast(
        mut self,
        estimate: impl Fn(&Value) -> Result<textflow_core::resources::Forecast> + 'static,
    ) -> Self {
        self.forecast = Some(Box::new(estimate));
        self
    }
    pub fn commit(
        mut self,
        verb: &'static str,
        cb: impl Fn(&mut Studio, Value, &mut Window, &mut Context<Studio>) -> Result<()> + 'static,
    ) -> Self {
        self.confirm = verb;
        self.intent = Intent::Edit(Box::new(move |s, values, _, w, cx| cb(s, values, w, cx)));
        self
    }
    /// The second object contains inactive text and choice controls, for
    /// restoring an editor only. It never participates in validation or a forecast.
    pub fn commit_with_drafts(
        mut self,
        verb: &'static str,
        cb: impl Fn(&mut Studio, Value, Value, &mut Window, &mut Context<Studio>) -> Result<()>
        + 'static,
    ) -> Self {
        self.confirm = verb;
        self.intent = Intent::Edit(Box::new(move |s, values, editor, w, cx| {
            let hidden = editor.input_values(cx, true)?;
            cb(s, values, hidden, w, cx)
        }));
        self
    }
}

enum Control {
    Line(Entity<InputState>),
    Multi(Entity<TextareaState>, f32),
    Table(Box<table::Table>),
    Other,
}

struct CoachTarget {
    index: usize,
    requested: usize,
    hint: Option<String>,
    proposal: Option<coach::Prefill>,
    pending: Rc<Cell<bool>>,
}

fn reveal_offset(
    current: Pixels,
    maximum: Pixels,
    viewport: Bounds<Pixels>,
    row: Bounds<Pixels>,
) -> Pixels {
    if row.top() >= viewport.top() && row.bottom() <= viewport.bottom() {
        return current;
    }
    // Keep the label in view even if a table is taller than the viewport.
    let inset = ((viewport.size.height - row.size.height) * 0.5).max(px(6.));
    (current + viewport.top() + inset - row.top()).clamp(-maximum, px(0.))
}

impl CoachTarget {
    fn visible(&self, form: &Form, chooser_open: bool) -> bool {
        !chooser_open && form.visible(self.index)
    }

    fn locate(&self, row: Div, _key: &str, scroll: &ScrollHandle) -> Div {
        // Measure the original field without wrapping it or changing its
        // layout. All visible guidance belongs to the floating assistant.
        #[cfg(not(feature = "capture"))]
        if !self.pending.get() {
            return row;
        }
        #[cfg(feature = "capture")]
        let id = format!("form-coach-{_key}");
        let scroll = scroll.clone();
        let pending = self.pending.clone();
        row.relative().child(
            canvas(
                move |target, w, cx| {
                    #[cfg(feature = "capture")]
                    gpui_liquid_glass::capture::record(&id, &[target], cx);
                    let viewport = scroll.bounds();
                    if viewport.size.height <= px(0.) || !pending.replace(false) {
                        return;
                    }
                    let offset = scroll.offset();
                    let y = reveal_offset(offset.y, scroll.max_offset().y, viewport, target);
                    if offset.y != y {
                        w.defer(cx, move |w, _| {
                            scroll.set_offset(point(offset.x, y));
                            w.refresh();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

pub struct Editor {
    pub form: Form,
    controls: Vec<Control>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    pub error: Option<String>,
    chooser: Option<Chooser>,
    expanded: Option<select::Expanded>,
    guide: Rc<std::cell::RefCell<Option<String>>>,
    coach: Option<CoachTarget>,
    // A switch, added rule or validation message must not move the dialog
    // under the pointer. The body scrolls inside this fixed frame.
    node_height: Option<f32>,
    image_zoom: f32,
}

impl Editor {
    fn table_mut(&mut self, i: usize) -> Option<&mut table::Table> {
        match self.controls.get_mut(i)? {
            Control::Table(t) => Some(t),
            _ => None,
        }
    }

    fn observe_input<T: 'static>(input: &Entity<T>, watch: bool, cx: &mut Context<Studio>) {
        // Text fields own their drafts. A guide or forecast reading those
        // drafts must also update when the input, not just Studio, changes.
        cx.observe(input, move |s, _, cx| {
            if watch || s.practice_visible() {
                cx.notify();
            }
        })
        .detach();
    }

    fn make_control(item: &Item, watch: bool, w: &mut Window, cx: &mut Context<Studio>) -> Control {
        match &item.kind {
            Kind::Multi(height) => {
                let input = cx.new(|cx| {
                    TextareaState::new(w, cx)
                        .rows(4)
                        .default_value(item.value.clone())
                });
                Self::observe_input(&input, watch, cx);
                Control::Multi(input, *height)
            }
            Kind::Line | Kind::Combo(_) | Kind::Number(_) => {
                let input = cx.new(|cx| InputState::new(w, cx).default_value(item.value.clone()));
                let watch =
                    watch || item.has_value_caption() || matches!(item.kind, Kind::Number(_));
                Self::observe_input(&input, watch, cx);
                Control::Line(input)
            }
            Kind::Table(spec) => Control::Table(Box::new(table::Table::new(spec, w, cx))),
            _ => Control::Other,
        }
    }
    fn new(form: Form, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let focus = cx.focus_handle();
        let controls: Vec<_> = form
            .fields
            .iter()
            .map(|item| {
                Self::make_control(
                    item,
                    form.forecast.is_some() || form.live_hint.is_some(),
                    w,
                    cx,
                )
            })
            .collect();
        // Only focus a text input if it is the first usable control. Skipping
        // over pickers can put a caret behind the footer in short windows.
        let initial = if let Some(library) = &form.library {
            library.search_input().map(|input| input.focus_handle(cx))
        } else if form.node.is_some() {
            None
        } else {
            form.first_actionable().and_then(|i| match &controls[i] {
                Control::Line(input) => Some(input.focus_handle(cx)),
                Control::Multi(input, _) => Some(input.focus_handle(cx)),
                _ => None,
            })
        };
        w.focus(initial.as_ref().unwrap_or(&focus), cx);
        let mut editor = Self {
            form,
            controls,
            scroll: ScrollHandle::new(),
            focus,
            error: None,
            chooser: None,
            expanded: None,
            guide: Default::default(),
            coach: None,
            node_height: None,
            image_zoom: 1.,
        };
        if editor.form.node.is_some() {
            editor.node_height = Some(editor.preferred_height());
        }
        editor
    }
    pub(crate) fn identity(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn focus(&self, w: &mut Window, cx: &mut Context<Studio>) {
        w.focus(&self.focus, cx)
    }
    fn reveal(&mut self, index: usize, w: &mut Window, cx: &mut Context<Studio>) -> bool {
        let Some(target) = self.form.coach_target(index) else {
            return false;
        };
        self.expanded = None;
        self.guide.take();
        if let Some(library) = self.form.library.as_mut() {
            library.reveal_field(target.index);
        }
        let focus = match &self.controls[target.index] {
            _ if let Some(search) = self.library_input(target.index) => search.focus_handle(cx),
            Control::Line(input) => input.focus_handle(cx),
            Control::Multi(input, _) => input.focus_handle(cx),
            _ => self.focus.clone(),
        };
        self.coach = Some(target);
        w.focus(&focus, cx);
        cx.notify();
        true
    }
    fn select_option(&mut self, i: usize, value: String, w: &mut Window, cx: &mut Context<Studio>) {
        self.error = None;
        self.form.fields[i].value = value;
        self.form.refresh_preview();
        if let Some(target) = &mut self.coach
            && target.index == i
        {
            if target.requested == i {
                target.hint = None;
                return;
            }
            let next = target.requested;
            let proposal = target.proposal.take();
            if self.reveal(next, w, cx)
                && let Some(value) = proposal
            {
                let key = self.form.fields[next].key.clone();
                self.coach_prefill(&key, value, w, cx);
            }
        }
    }
    pub(crate) fn coach_prefill(
        &mut self,
        key: &str,
        value: coach::Prefill,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        use coach::Prefill;
        let Some(target) = self.coach.as_mut() else {
            return;
        };
        let index = target.requested;
        let item = &mut self.form.fields[index];
        if item.key != key {
            target.hint = Some("这个参数由组合表格管理，请在对应字段手动填写。".into());
            cx.notify();
            return;
        }
        if index != target.index {
            // Keep the prerequisite untouched. The proposal belongs to this
            // focus target and expires on cancel, reset, or another search.
            if let Some(hint) = &mut target.hint {
                hint.push_str(&format!("调整后会预填「{}」。", value.label()));
            }
            target.proposal = Some(value);
            return;
        }
        let before = match (&value, &item.kind, &self.controls[index]) {
            (Prefill::Number(raw), Kind::Number(_), Control::Line(input)) => {
                let before = input.read(cx).value().to_string();
                input.update(cx, |state, cx| state.set_value(raw.clone(), w, cx));
                before
            }
            (Prefill::Switch(_), Kind::Flag, _) => {
                let before = Prefill::Switch(item.value == "true").label().to_owned();
                item.value = value.value().into();
                before
            }
            (Prefill::Choice { key, .. }, Kind::Pick(options), _)
                if options.iter().any(|(k, _)| k == key) =>
            {
                let before = options
                    .iter()
                    .find(|(k, _)| k == &item.value)
                    .map_or_else(|| item.value.clone(), |(_, title)| title.clone());
                item.value.clone_from(key);
                before
            }
            _ => {
                target.hint = Some("这个字段需要手动填写，请核对选项。".into());
                cx.notify();
                return;
            }
        };
        let original = if before.is_empty() { "空值" } else { &before };
        target.hint = Some(format!(
            "原值为 {original}，已预填 {}。核对后点「应用修改」。",
            value.label()
        ));
        self.form.refresh_preview();
        cx.notify();
    }
    fn values(&self, cx: &App) -> Result<Value> {
        self.input_values(cx, false)
    }
    fn input_values(&self, cx: &App, hidden: bool) -> Result<Value> {
        let mut v = json!({});
        if !hidden && self.form.node.as_ref().is_some_and(|n| n.restore) {
            v["_reset_to_defaults"] = json!(true);
        }
        for (i, (item, c)) in self.form.fields.iter().zip(&self.controls).enumerate() {
            if matches!(item.kind, Kind::Info) || self.form.active(i) == hidden {
                continue;
            }
            if let Control::Table(t) = c {
                if !hidden {
                    v[&item.key] = t.value(cx)?;
                }
                continue;
            }
            if let Kind::Checklist(_, picked) = &item.kind {
                v[&item.key] = json!(picked);
                continue;
            }
            let value = match c {
                Control::Line(input) => input.read(cx).value().to_string(),
                Control::Multi(input, _) => input.read(cx).value().to_string(),
                _ => item.value.clone(),
            };
            ensure!(
                hidden || !item.required || !value.trim().is_empty(),
                "请填写{}",
                item.label
            );
            v[&item.key] = if matches!(&item.kind, Kind::Flag) {
                json!(value == "true")
            } else {
                json!(value)
            };
        }
        Ok(v)
    }
    fn ordinary_fields(
        &self,
        compact: bool,
        p: Palette,
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Div {
        let controls = GlassForm::new(p);
        let node = self.form.node.as_ref();
        let compact_cards = compact
            && self
                .form
                .fields
                .iter()
                .all(|item| matches!(item.kind, Kind::Cards(_)));
        let mut body = controls
            .stack()
            .gap(px(if node.is_some() || compact { 11. } else { 15. }))
            .px(px(24.))
            .py(px(if compact { 10. } else { 15. }));
        if !self.form.detail.is_empty() && !compact_cards && !node.is_some_and(|n| n.details) {
            body = body.child(controls.hint(self.form.detail.clone()))
        }
        let mut companion = None;
        for (i, (item, c)) in self.form.fields.iter().zip(&self.controls).enumerate() {
            if !self.form.visible(i) {
                continue;
            }
            if let Some(title) = self.form.section(i) {
                body = body.child(
                    row()
                        .w_full()
                        .gap(px(9.))
                        .pt(px(3.))
                        .child(bold(title, 13., p.blue))
                        .child(div().flex_1().child(hairline(p))),
                );
            }
            let label = item.label.clone();
            let descriptor = bold(label.clone(), 13.5, p.ink).line_height(px(19.));
            let mut content = col().gap(px(6.)).flex_shrink_0();
            content = match c {
                Control::Line(input) if matches!(item.kind, Kind::Number(_)) => {
                    self.number(input, item, p, studio, cx)
                }
                Control::Line(input) if matches!(item.kind, Kind::Combo(_)) => {
                    content.child(self.combobox(i, input, item, p, studio, cx))
                }
                Control::Table(t) => {
                    content
                        .child(descriptor)
                        .child(t.render(i, p, &self.scroll, cx))
                }
                Control::Line(input) => content.child(descriptor).child(
                    self.mark_probe(
                        studio,
                        col()
                            .w_full()
                            .flex_shrink_0()
                            .child(Input::new(input).h(px(35.)).aria_label(label)),
                        format!("form-input-{}", item.key),
                    ),
                ),
                Control::Multi(input, h) => content.child(descriptor).child(
                    self.mark_probe(
                        studio,
                        col()
                            .w_full()
                            .flex_shrink_0()
                            .child(Textarea::new(input).h(px(*h)).aria_label(label)),
                        format!("form-input-{}", item.key),
                    ),
                ),
                Control::Other => match &item.kind {
                    Kind::Checklist(source, picked) => {
                        content.child(self.checklist(i, item, source, picked, studio, cx))
                    }
                    Kind::Cards(choices) => {
                        let mut grid = col()
                            .gap(px(if compact_cards { 5. } else { 8. }))
                            .w_full()
                            .when(!compact_cards, |d| d.child(descriptor));
                        for (r, pair) in choices.chunks(2).enumerate() {
                            let mut pair_row = row().w_full().gap(px(8.)).flex_shrink_0();
                            for (column, &(value, title, subtitle, glyph)) in
                                pair.iter().enumerate()
                            {
                                let on = value == item.value;
                                let accent = if on { p.blue } else { p.muted };
                                let card = tap(format!("form-card-{i}-{value}"))
                                    .aria_label(title)
                                    .aria_description(subtitle)
                                    .aria_selected(on)
                                    .relative()
                                    .min_w_0()
                                    .flex_1()
                                    .h(px(if compact_cards { 50. } else { 63. }))
                                    .gap(px(10.))
                                    .px(px(12.))
                                    .rounded(p.radius(8., 15.))
                                    .border_1()
                                    .border_color(if on { rgb(accent) } else { p.stroke() })
                                    .bg(if on { rgb(p.selected) } else { p.control() })
                                    .with_feedback(p.row_feedback())
                                    .child(icon(glyph, 18., accent))
                                    .child(
                                        col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(if compact_cards { 0. } else { 3. }))
                                            .child(
                                                bold(title, 13.5, if on { accent } else { p.ink })
                                                    .truncate(),
                                            )
                                            .child(tiny(subtitle, p)),
                                    )
                                    .when(on, |d| d.child(icon(Icon::Check, 15., accent)))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(editor) = s.editor.as_mut() {
                                            editor.form.fields[i].value = value.to_owned();
                                            editor.form.refresh_preview();
                                            editor.error = None;
                                        }
                                        cx.notify();
                                    }));
                                pair_row = pair_row.child(self.mark_probe(
                                    studio,
                                    row().flex_1().child(card),
                                    format!("form-option-{}-{}", item.key, r * 2 + column),
                                ));
                            }
                            grid = grid.child(pair_row);
                        }
                        content.child(grid)
                    }
                    Kind::Flag => {
                        let toggle = Checkbox::new(
                            ("form-toggle", i),
                            label,
                            item.value == "true",
                            cx.listener(move |this, &checked: &bool, w, cx| {
                                if let Some(e) = this.editor.as_mut() {
                                    e.select_option(i, checked.to_string(), w, cx);
                                }
                                cx.notify()
                            }),
                        );
                        // Keep the hit area as wide as the checkbox and label.
                        // The remaining row and its hint are not controls.
                        content.child(row().w_full().child(self.mark_probe(
                            studio,
                            col().child(toggle),
                            format!("form-switch-{}", item.key),
                        )))
                    }
                    Kind::Pick(choices) if item.expandable => {
                        self.expanded_select(i, choices, studio, p, cx)
                    }
                    Kind::Pick(choices) => {
                        let options = choices
                            .iter()
                            .map(|(v, s)| Choice::new(s.clone(), item.value == *v, v.clone()))
                            .collect();
                        content.child(
                            row()
                                .w_full()
                                .justify_between()
                                .gap(px(8.))
                                .child(descriptor)
                                .child(
                                    self.mark_control(
                                        studio,
                                        div().flex_shrink_0().child(
                                            Picker::new(
                                                format!("form-select-{i}"),
                                                "",
                                                options,
                                                cx.listener(move |this, value: &String, w, cx| {
                                                    if let Some(e) = this.editor.as_mut() {
                                                        e.select_option(i, value.clone(), w, cx);
                                                    }
                                                    cx.notify()
                                                }),
                                            )
                                            .style(PickerStyle::End)
                                            .probe(format!("form-select-{}", item.key))
                                            .track_scroll(&self.scroll),
                                        ),
                                        format!("form-select-{}", item.key),
                                    ),
                                ),
                        )
                    }
                    _ if item.picture.is_some() => {
                        let (image, ratio) = item.picture.as_ref().unwrap();
                        let scene = gpui_liquid_glass::ImageView::new(
                            "form-illustration",
                            item.label.clone(),
                            image.clone(),
                        )
                        .radius(0.)
                        .zoom(
                            self.image_zoom,
                            cx.listener(|s, level: &f32, _, cx| {
                                if let Some(e) = s.editor.as_mut() {
                                    e.image_zoom = *level;
                                    cx.notify();
                                }
                            }),
                        );
                        content.child(
                            studio.orb_resting_control(
                                div()
                                    .w_full()
                                    .aspect_ratio(*ratio)
                                    .relative()
                                    .child(div().absolute().inset_0().child(scene)),
                            ),
                        )
                    }
                    _ => {
                        let raw = item.value.clone();
                        content
                            .child(row().w_full().child(descriptor).child(gap()).child(
                                mini(("copy-field", i), Icon::Copy, "复制内容", p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy(raw.clone(), cx);
                                    }),
                                ),
                            ))
                            .child(
                                item.note_body(p)
                                    .w_full()
                                    .p(px(12.))
                                    .rounded(px(10.))
                                    .bg(rgb(wash(p)))
                                    .overflow_hidden(),
                            )
                    }
                },
            };
            let hint = item.current_hint();
            if !hint.is_empty() && !matches!(item.kind, Kind::Number(_)) {
                content = content.child(
                    controls
                        .hint(hint.to_owned())
                        .line_height(px(18.))
                        .when(matches!(item.kind, Kind::Flag), |d| d.pl(px(35.))),
                )
            }
            if let Some((after, preview)) = &self.form.live_hint
                && *after == item.key
                && let Ok(values) = self.values(cx)
            {
                let hint = preview(&values);
                if !hint.is_empty() {
                    content = content.child(controls.hint(hint).line_height(px(19.)));
                }
            }
            if let Some(target) = self.coach.as_ref().filter(|t| t.index == i) {
                content = target.locate(content, &item.key, &self.scroll);
            }
            let field = self.form.orb_mark_field(i, content, studio);
            if compact && self.form.is_document() && i == 0 {
                companion = Some(field.min_w_0().flex_1());
            } else if let Some(first) = companion.take() {
                body = body.child(
                    row()
                        .w_full()
                        .items_start()
                        .flex_shrink_0()
                        .gap(px(14.))
                        .child(first)
                        .child(field.min_w_0().w(px(156.)).flex_shrink_0()),
                );
            } else {
                body = body.child(field);
            }
        }
        scroll("form-body", &self.scroll, body)
    }

    pub fn render(&self, w: &Window, p: Palette, studio: &Studio, cx: &Context<Studio>) -> Div {
        if let Some(chooser) = &self.chooser {
            return chooser.render(w, p, studio, &self.form, cx);
        }
        let forecast = self.form.forecast.as_ref().map(|compute| {
            let gate = self
                .values(cx)
                .and_then(|v| compute(&v))
                .and_then(|f| Ok(f.decide(studio.live_budget()?)));
            match gate {
                Ok(d) => {
                    let color = if d.mode == textflow_core::resources::Mode::Blocked {
                        p.minus
                    } else if d.tight() || d.mode != textflow_core::resources::Mode::Normal {
                        p.amber
                    } else {
                        teal(p)
                    };
                    let hint = format!("{}{}", d.summary(), d.advice());
                    let memory = textflow_core::resources::bytes(d.estimated_bytes);
                    row()
                        .id("form-memory")
                        .gap(px(6.))
                        .child(dot(color))
                        .child(text(format!("预计 {memory} · {}", d.label()), 12., color))
                        .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                }
                Err(_) => row()
                    .id("form-memory")
                    .child(tiny("请检查参数和预留设置", p)),
            }
        });
        let node = self.form.node.as_ref();
        let controls = GlassForm::new(p);
        let library = self.form.library.as_deref();
        let viewport = w.viewport_size();
        let library_size = library.map(|l| l.dimensions(viewport.width.as_f32()));
        let illustration = self
            .form
            .fields
            .iter()
            .find_map(|f| f.picture.as_ref().map(|(_, r)| *r));
        let (width, max_h) = if let Some((width, _, _)) = library_size {
            (width, (viewport.height.as_f32() - 36.).clamp(236., 744.))
        } else if illustration.is_some() {
            (
                (viewport.width.as_f32() - 48.).min(1120.),
                (viewport.height.as_f32() - 44.).clamp(236., 990.),
            )
        } else {
            (
                (if node.is_some() { 688f32 } else { 610f32 }).min(viewport.width.as_f32() - 56.),
                (viewport.height.as_f32() - 68.).clamp(236., 744.),
            )
        };
        let compact = max_h < 572.;
        let edit = matches!(&self.form.intent, Intent::Edit(_));
        let height = library_size
            .map(|(_, h, _)| h)
            .or_else(|| illustration.map(|r| (width - 48.) / r + 196.))
            .or(self.node_height)
            .unwrap_or_else(|| {
                self.preferred_height() + if self.error.is_some() { 48. } else { 0. }
            })
            + self
                .expanded
                .as_ref()
                .map_or(0., |list| list.height(&self.form));
        let sheet = frosted_sheet(p)
            .id("form")
            .track_focus(&self.focus)
            .when(library.is_some(), |d| {
                d.capture_key_down(cx.listener(Studio::node_library_key))
            })
            .when(self.expanded.is_some(), |d| {
                d.capture_key_down(cx.listener(Studio::expanded_select_key))
            })
            .role(Role::Dialog)
            .aria_label(self.form.title.clone())
            .w(px(width))
            .h(px(height.clamp(236., max_h)));
        let sheet = if let Some(lib) = library {
            sheet.child(lib.body(self, studio, p, cx))
        } else {
            let body = self.ordinary_fields(compact, p, studio, cx);
            sheet
                .child(
                    row()
                        .h(px(if compact { 49. } else { 58. }))
                        .flex_shrink_0()
                        .px(px(22.))
                        .gap(px(8.))
                        .child(
                            studio.orb_form_title(
                                bold(self.form.title.clone(), 18., p.ink)
                                    .flex_1()
                                    .truncate(),
                            ),
                        )
                        .when(illustration.is_some(), |d| {
                            let expanded = self.image_zoom > 1.;
                            d.child(
                                self.mark_probe(
                                    studio,
                                    col().flex_shrink_0().child(
                                        ActionButton::new(
                                            "image-scale",
                                            if expanded { "还原" } else { "放大" },
                                            cx.listener(|s, _, _, cx| {
                                                if let Some(e) = s.editor.as_mut() {
                                                    e.image_zoom =
                                                        if e.image_zoom > 1. { 1. } else { 2. };
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .small()
                                        .style(ButtonStyle::Gray),
                                    ),
                                    "image-scale",
                                ),
                            )
                        })
                        .when(self.form.searchable(), |d| {
                            d.child(probe(
                                col()
                                    .flex_shrink_0()
                                    .capture_any_mouse_down(|_, w, _| w.prevent_default())
                                    .child(
                                        ActionButton::new(
                                            "form-find",
                                            "定位字段  ·  F2",
                                            cx.listener(|s, _, w, cx| s.find_fields(w, cx)),
                                        )
                                        .symbol_only(Icon::TextSearch)
                                        .small(),
                                    ),
                                "form-find",
                            ))
                        })
                        .child(
                            self.mark_probe(
                                studio,
                                col().flex_shrink_0().child(
                                    ActionButton::new(
                                        "form-x",
                                        "关闭",
                                        cx.listener(|this, _, w, cx| this.dismiss(w, cx)),
                                    )
                                    .symbol_only(Icon::X)
                                    .small()
                                    .style(ButtonStyle::Gray),
                                ),
                                "form-x",
                            ),
                        ),
                )
                .child(hairline(p))
                .when_some(node, |d, n| {
                    let d = d.child(n.tabs(p, studio, cx));
                    if let Some(levels) = n.levels(&self.form, p, studio, cx) {
                        d.child(levels)
                    } else {
                        d
                    }
                })
                .child(body)
                .when_some(self.error.clone(), |d, error| {
                    d.child(
                        div()
                            .id("form-error")
                            .max_h(px(if compact { 72. } else { 104. }))
                            .overflow_y_scroll()
                            .child(field_message(p, error, true))
                            .px(px(24.))
                            .py(px(6.))
                            .flex_shrink_0(),
                    )
                })
                .child(hairline(p))
                .child(
                    row()
                        .on_children_prepainted({
                            #[cfg(feature = "capture")]
                            let previous = self.form.previous.is_some();
                            move |_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                if previous && let Some(back) = _bounds.first() {
                                    gpui_liquid_glass::capture::record("form-back", &[*back], _cx)
                                }
                                #[cfg(feature = "capture")]
                                if let Some(button) = _bounds.last() {
                                    gpui_liquid_glass::capture::record(
                                        "form-submit",
                                        &[*button],
                                        _cx,
                                    )
                                }
                            }
                        })
                        .h(px(if compact { 52. } else { 60. }))
                        .flex_shrink_0()
                        .px(px(22.))
                        .gap(px(10.))
                        .when(self.form.is_document(), |d| {
                            let offset = self.scroll.offset().y;
                            let max = self.scroll.max_offset().y;
                            let caption = if max <= px(0.5) {
                                "Esc 返回"
                            } else if max + offset > px(1.) {
                                "向下滚动读完原文"
                            } else {
                                "已到原文末尾  ·  Esc 返回"
                            };
                            let scroll = self.scroll.clone();
                            d.child(
                                col()
                                    .child(probe(
                                        col().child(text(caption, 13., p.blue)),
                                        "reader-position",
                                    ))
                                    .on_children_prepainted(move |_, w, _| {
                                        if scroll.max_offset().y != max
                                            || scroll.offset().y != offset
                                        {
                                            w.refresh();
                                        }
                                    }),
                            )
                        })
                        .when(self.form.previous.is_some(), |d| {
                            d.child(controls.secondary("form-previous", "上一步").on_click(
                                cx.listener(|s, _, w, cx| {
                                    if let Some(mut editor) = s.editor.take()
                                        && let Some(previous) = editor.form.previous.take()
                                    {
                                        let values = editor.values(cx).unwrap_or_default();
                                        previous(s, values, w, cx);
                                    }
                                }),
                            ))
                        })
                        .when(
                            edit && forecast.is_none()
                                && node.is_none()
                                && self.form.previous.is_none(),
                            |d| {
                                d.child(tiny(
                                    if self.form.choice_preview.is_some() {
                                        "向下滚动核对明细"
                                    } else {
                                        "Ctrl + Enter 确认"
                                    },
                                    p,
                                ))
                            },
                        )
                        .when_some(node, |d, n| d.child(n.footer(p, cx)))
                        .children(forecast)
                        .child(gap())
                        .when(edit, |d| {
                            let dismiss = controls
                                .secondary("form-cancel", self.form.dismiss_label)
                                .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx)));
                            d.child(studio.orb_mark(
                                div().relative().flex_shrink_0().child(dismiss),
                                crate::coach::Subject::Control("form-cancel".into()),
                            ))
                        })
                        .child(
                            studio.orb_form_commit(
                                button("form-commit", Icon::Check, self.form.confirm, true, cx)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.commit_form(w, cx)),
                                    ),
                            ),
                        ),
                )
        };
        let sheet = sheet.tab_group().focus_trap("form", &self.focus);
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .when_some(library_size, |d, (_, _, shift)| d.pr(px(shift)))
            .bg(tint(
                0x071629,
                if p.dark {
                    125
                } else if library.is_some() {
                    48
                } else {
                    74
                },
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(sheet)
    }
}

impl Studio {
    /// Call immediately after opening a form. Node parameters use catalog IDs,
    /// other forms use their Item keys. A hidden parameter can first lead to
    /// its controlling option. The user chooses whether to change that option.
    pub(crate) fn coach_field(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.editor.as_mut().filter(|e| e.chooser.is_none()) else {
            return false;
        };
        let Some(index) = editor.form.coach_index(key) else {
            return false;
        };
        editor.reveal(index, w, cx)
    }

    pub fn show(&mut self, form: Form, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() && matches!(form.intent, Intent::Edit(_)) {
            self.notice.attention("等待当前任务完成后即可编辑");
            cx.notify();
            return;
        }
        self.editor = Some(Editor::new(form, w, cx));
        cx.notify()
    }
    pub fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        w.focus(&self.focus, cx);
        cx.notify()
    }
    pub fn commit_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.chooser_active() {
            self.close_choices(true, w, cx);
            return;
        }
        if let Some(mut e) = self.editor.take() {
            w.focus(&self.focus, cx);
            if let Intent::Edit(cb) = &e.form.intent {
                self.rejected = None;
                let result = e.values(cx).and_then(|values| {
                    ensure!(self.busy.is_none(), "请等待当前操作完成");
                    cb(self, values, &e, w, cx)?;
                    if let Some(message) = self.rejected.take() {
                        anyhow::bail!("{message}")
                    }
                    Ok(())
                });
                if let Err(err) = result {
                    e.error = Some(format!("{err:#}"));
                    w.focus(&e.focus, cx);
                    self.editor = Some(e);
                } else if self.busy.is_some() {
                    self.pending = Some(e)
                }
            }
        }
        cx.notify()
    }
    pub fn details(
        &mut self,
        title: impl Into<String>,
        v: &Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(Self::details_form(title, v), w, cx)
    }

    pub(crate) fn details_form(title: impl Into<String>, v: &Value) -> Form {
        let fields = if let Some(map) = v.as_object() {
            let keys = document_fields(v);
            keys.into_iter()
                .filter_map(|key| map.get(key).map(|value| (key, value)))
                .map(|(key, value)| {
                    if let Some(note) = results::frequency_note(v, key) {
                        return note;
                    }
                    Item::fact(
                        FieldRole::column(key),
                        if key == "id" && v.get("doc_id").is_some() && v.get("raw_text").is_some() {
                            "原始编号（id）"
                        } else {
                            results::column_name(key)
                        },
                        if value.is_object() || value.is_array() {
                            serde_json::to_string_pretty(value).unwrap_or_default()
                        } else {
                            string(value)
                        },
                    )
                })
                .collect()
        } else {
            vec![Item::note(
                "内容",
                serde_json::to_string_pretty(v).unwrap_or_default(),
            )]
        };
        Form::new(title, fields)
    }
}

fn document_fields(value: &Value) -> Vec<&str> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };
    let mut keys = map.keys().map(String::as_str).collect::<Vec<_>>();
    if map.contains_key("raw_text") && map.contains_key("doc_id") {
        // Lead with readable evidence. Preserve every source field below it.
        const FIRST: [&str; 7] = [
            "title",
            "raw_text",
            "doc_id",
            "year",
            "institution",
            "source",
            "id",
        ];
        keys.sort_by_key(|key| FIRST.iter().position(|k| k == key).unwrap_or(FIRST.len()));
    }
    keys
}

impl Editor {
    fn library_input(&self, index: usize) -> Option<&Entity<InputState>> {
        self.form
            .library
            .as_ref()
            .filter(|_| index == 0)?
            .search_input()
    }
    fn visible_target(&self) -> Option<&CoachTarget> {
        self.coach
            .as_ref()
            .filter(|target| target.visible(&self.form, self.chooser.is_some()))
    }

    pub(crate) fn coach_index(&self) -> Option<usize> {
        Some(self.visible_target()?.index)
    }

    pub(crate) fn coach_suggest(&mut self, hint: String) {
        if let Some(target) = self.coach.as_mut().filter(|t| t.index == t.requested) {
            target.hint = Some(hint);
        }
    }
    pub(crate) fn coach_hint(&self) -> Option<&str> {
        self.visible_target()?.hint.as_deref()
    }
    /// Read back the active, focused control after the normal reveal path.
    /// The second value distinguishes a prerequisite from the requested item.
    pub(crate) fn coach_destination(&self, w: &Window, cx: &App) -> Option<(&Item, bool)> {
        let target = self.visible_target()?;
        let i = target.index;
        let focused = match &self.controls[i] {
            _ if let Some(search) = self.library_input(i) => search.focus_handle(cx).is_focused(w),
            Control::Line(input) => input.focus_handle(cx).is_focused(w),
            Control::Multi(input, _) => input.focus_handle(cx).is_focused(w),
            Control::Other | Control::Table(_) => self.focus.is_focused(w),
        };
        focused.then_some((&self.form.fields[i], target.requested != i))
    }
}

#[cfg(feature = "capture")]
impl Editor {
    pub(crate) fn choice_count(&self) -> Option<usize> {
        self.chooser.as_ref()?.count()
    }
    pub(crate) fn visible_keys(&self) -> Vec<&str> {
        self.form
            .fields
            .iter()
            .enumerate()
            .filter(|(i, _)| self.form.visible(*i))
            .map(|(_, f)| f.key.as_str())
            .collect()
    }
    #[cfg(feature = "capture")]
    pub(super) fn viewport(&self) -> Bounds<Pixels> {
        self.scroll.bounds()
    }

    pub fn scroll_to(&self, offset: f32) {
        self.scroll.set_offset(point(px(0.), px(-offset)));
    }

    pub(crate) fn exercise_text(&self, key: &str, cx: &App) -> Option<String> {
        let i = self.form.fields.iter().position(|f| f.key == key)?;
        match &self.controls[i] {
            Control::Line(input) => Some(input.read(cx).value().to_string()),
            Control::Multi(input, _) => Some(input.read(cx).value().to_string()),
            _ => None,
        }
    }

    pub fn line_input(&self, key: &str) -> Option<&Entity<InputState>> {
        if key == "node-search" {
            return self.form.library.as_ref()?.search_input();
        }
        let i = self.form.fields.iter().position(|item| item.key == key)?;
        match self.controls.get(i)? {
            Control::Line(input) => Some(input),
            _ => None,
        }
    }

    pub fn fill(
        &mut self,
        key: &str,
        value: String,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Result<()> {
        if key == "node-search" {
            let input = self
                .line_input(key)
                .ok_or_else(|| anyhow::anyhow!("node search is closed"))?;
            input.update(cx, |s, cx| s.set_value(value, w, cx));
            return Ok(());
        }
        let i = self
            .form
            .fields
            .iter()
            .position(|f| f.key == key)
            .ok_or_else(|| anyhow::anyhow!("no field {key} in {}", self.form.title))?;
        match &self.controls[i] {
            Control::Line(input) => input.update(cx, |s, cx| s.set_value(value, w, cx)),
            Control::Multi(input, _) => input.update(cx, |s, cx| s.set_value(value, w, cx)),
            Control::Table(_) => anyhow::bail!("edit table {key} through its controls"),
            Control::Other => {
                // Match the successful picker commit, including error reset.
                self.error = None;
                let item = &mut self.form.fields[i];
                if let Kind::Checklist(_, selected) = &mut item.kind {
                    *selected = serde_json::from_str(&value)?;
                }
                item.value = value;
                self.form.refresh_preview();
            }
        }
        cx.notify();
        Ok(())
    }
}
#[cfg(test)]
mod initial_focus_tests {
    use super::{Form, Item};

    #[test]
    fn initial_focus_respects_the_first_visible_picker_or_toggle() {
        let form = Form::new(
            "设置",
            vec![
                Item::note("说明", "核对预设"),
                Item::flag("advanced", "高级", false),
                Item::line("clusters", "聚类数", "3"),
            ],
        );
        assert_eq!(form.first_actionable(), Some(1));
        let filtered = form.show_fields_when(|_, key| key != "advanced");
        assert_eq!(filtered.first_actionable(), Some(2));
        assert_eq!(
            Form::new("说明", vec![Item::note("版本", "1")]).first_actionable(),
            None
        );
    }
}

#[cfg(test)]
mod document_details_tests {
    use super::document_fields;
    use serde_json::json;
    #[test]
    fn show_text_before_metadata_without_removing_identifier_fields() {
        let doc = json!({"doc_id":"A08","id":"A08","title":"标题","language":"zh","year":2020,"raw_text":"正文"});
        assert_eq!(
            document_fields(&doc),
            ["title", "raw_text", "doc_id", "year", "id", "language"]
        );
        let other = json!({"year":2020,"title":"表格"});
        assert_eq!(
            document_fields(&other),
            other
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
        );
    }
}
