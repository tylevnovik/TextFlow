use super::*;
use anyhow::{Result, ensure};

type Commit = Box<dyn Fn(&mut Studio, Value, &mut Window, &mut Context<Studio>) -> Result<()>>;
pub type Card = (&'static str, &'static str, &'static str, Icon);

pub enum Intent {
    Edit(Commit),
    Read,
}

#[derive(Clone)]
pub enum Kind {
    Line,
    Multi(f32),
    Pick(Vec<(String, String)>),
    Cards(Vec<Card>),
    Info,
    Flag,
}

#[derive(Clone)]
pub struct Item {
    pub key: String,
    pub label: String,
    pub value: String,
    pub kind: Kind,
    pub hint: String,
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
            key: key.into(),
            label: label.into(),
            value: value.into(),
            kind: Kind::Line,
            hint: String::new(),
            required: false,
        }
    }
    pub fn note(label: &str, value: impl Into<String>) -> Self {
        Self {
            kind: Kind::Info,
            ..Self::line("", label, value)
        }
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
    pub fn multi(mut self, height: f32) -> Self {
        self.kind = Kind::Multi(height);
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

pub struct Form {
    pub title: String,
    pub detail: String,
    pub confirm: &'static str,
    pub fields: Vec<Item>,
    pub intent: Intent,
}
impl Form {
    pub fn new(title: impl Into<String>, fields: Vec<Item>) -> Self {
        Self {
            title: title.into(),
            fields,
            detail: String::new(),
            confirm: "完成",
            intent: Intent::Read,
        }
    }
    pub fn detail(mut self, s: impl Into<String>) -> Self {
        self.detail = s.into();
        self
    }
    pub fn commit(
        mut self,
        verb: &'static str,
        cb: impl Fn(&mut Studio, Value, &mut Window, &mut Context<Studio>) -> Result<()> + 'static,
    ) -> Self {
        self.confirm = verb;
        self.intent = Intent::Edit(Box::new(cb));
        self
    }
}

enum Control {
    Line(Entity<InputState>),
    Multi(Entity<TextareaState>, f32),
    Other,
}

pub struct Editor {
    pub form: Form,
    controls: Vec<Control>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    pub error: Option<String>,
}

impl Editor {
    fn new(form: Form, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut controls = vec![];
        let focus = cx.focus_handle();
        let mut initial = None;
        for item in &form.fields {
            controls.push(match item.kind {
                Kind::Multi(height) => {
                    let input = cx.new(|cx| {
                        TextareaState::new(w, cx)
                            .rows(4)
                            .default_value(item.value.clone())
                    });
                    initial.get_or_insert_with(|| input.focus_handle(cx));
                    Control::Multi(input, height)
                }
                Kind::Line => {
                    let input =
                        cx.new(|cx| InputState::new(w, cx).default_value(item.value.clone()));
                    initial.get_or_insert_with(|| input.focus_handle(cx));
                    Control::Line(input)
                }
                _ => Control::Other,
            });
        }
        w.focus(initial.as_ref().unwrap_or(&focus), cx);
        Self {
            form,
            controls,
            scroll: ScrollHandle::new(),
            focus,
            error: None,
        }
    }
    pub fn focus(&self, w: &mut Window, cx: &mut Context<Studio>) {
        w.focus(&self.focus, cx)
    }
    fn values(&self, cx: &App) -> Result<Value> {
        let mut v = json!({});
        for (item, c) in self.form.fields.iter().zip(&self.controls) {
            if matches!(item.kind, Kind::Info) {
                continue;
            }
            let value = match c {
                Control::Line(input) => input.read(cx).value().to_string(),
                Control::Multi(input, _) => input.read(cx).value().to_string(),
                _ => item.value.clone(),
            };
            ensure!(
                !item.required || !value.trim().is_empty(),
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
    pub fn render(&self, w: &Window, p: Palette, cx: &Context<Studio>) -> Div {
        let width = 610f32.min(f32::from(w.viewport_size().width) - 56.);
        let max_h = (f32::from(w.viewport_size().height) - 68.).min(744.);
        let compact_cards = max_h < 572.
            && self
                .form
                .fields
                .iter()
                .all(|item| matches!(item.kind, Kind::Cards(_)));
        let mut body = col().gap(px(15.)).px(px(24.)).py(px(15.));
        if !self.form.detail.is_empty() && !compact_cards {
            body = body.child(text(self.form.detail.clone(), 13., muted(p)).line_height(px(21.)))
        }
        for (i, (item, c)) in self.form.fields.iter().zip(&self.controls).enumerate() {
            let label = item.label.clone();
            let descriptor = bold(label.clone(), 13., ink(p)).line_height(px(19.));
            let mut content = col().gap(px(6.)).flex_shrink_0();
            content = match c {
                Control::Line(input) => content
                    .child(descriptor)
                    .child(Input::new(input).h(px(35.)).aria_label(label)),
                Control::Multi(input, h) => content
                    .child(descriptor)
                    .child(Textarea::new(input).h(px(*h)).aria_label(label)),
                Control::Other => match &item.kind {
                    Kind::Cards(choices) => {
                        let mut grid = col()
                            .gap(px(if compact_cards { 5. } else { 8. }))
                            .w_full()
                            .when(!compact_cards, |d| d.child(descriptor));
                        for pair in choices.chunks(2) {
                            let mut pair_row = row().w_full().gap(px(8.)).flex_shrink_0();
                            for &(value, title, subtitle, glyph) in pair {
                                let on = value == item.value;
                                let accent = if on { brand(p) } else { teal(p) };
                                pair_row = pair_row.child(
                                    tap(format!("form-card-{i}-{value}"))
                                        .aria_label(title)
                                        .min_w_0()
                                        .flex_1()
                                        .h(px(if compact_cards { 50. } else { 63. }))
                                        .gap(px(10.))
                                        .px(px(12.))
                                        .rounded(px(12.))
                                        .border_1()
                                        .border_color(rgb(if on { accent } else { line(p) }))
                                        .when(on, |d| d.bg(tint(accent, 20)))
                                        .when(!on, |d| d.hover(move |s| s.bg(rgb(wash(p)))))
                                        .child(icon(glyph, 18., accent))
                                        .child(
                                            col()
                                                .flex_1()
                                                .min_w_0()
                                                .gap(px(if compact_cards { 0. } else { 3. }))
                                                .child(
                                                    bold(
                                                        title,
                                                        13.5,
                                                        if on { accent } else { ink(p) },
                                                    )
                                                    .truncate(),
                                                )
                                                .child(tiny(subtitle, p)),
                                        )
                                        .when(on, |d| d.child(icon(Icon::Check, 15., accent)))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if let Some(editor) = s.editor.as_mut() {
                                                editor.form.fields[i].value = value.to_owned();
                                            }
                                            cx.notify();
                                        })),
                                );
                            }
                            grid = grid.child(pair_row);
                        }
                        content.child(grid)
                    }
                    Kind::Flag => {
                        let on = item.value == "true";
                        content.child(
                            tap(("form-toggle", i))
                                .aria_label(label)
                                .rounded(px(8.))
                                .justify_between()
                                .h(px(30.))
                                .child(descriptor)
                                .child(
                                    row()
                                        .w(px(36.))
                                        .h(px(21.))
                                        .p(px(3.))
                                        .bg(rgb(if on { brand(p) } else { p.faint }))
                                        .rounded_full()
                                        .when(on, |d| d.justify_end())
                                        .child(
                                            div().size(px(15.)).rounded_full().bg(rgb(0xffffff)),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.editor.as_mut() {
                                        e.form.fields[i].value = (!on).to_string()
                                    }
                                    cx.notify()
                                })),
                        )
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
                                    Picker::new(
                                        format!("form-select-{i}"),
                                        "选择",
                                        options,
                                        cx.listener(move |this, value: &String, _, cx| {
                                            if let Some(e) = this.editor.as_mut() {
                                                e.form.fields[i].value = value.clone();
                                            }
                                            cx.notify()
                                        }),
                                    )
                                    .style(PickerStyle::End)
                                    .track_scroll(&self.scroll),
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
                                text(item.value.clone(), 13.5, ink(p))
                                    .w_full()
                                    .line_height(px(22.))
                                    .p(px(12.))
                                    .rounded(px(10.))
                                    .bg(rgb(wash(p)))
                                    .overflow_hidden(),
                            )
                    }
                },
            };
            if !item.hint.is_empty() {
                content = content.child(text(item.hint.clone(), 12., muted(p)).line_height(px(18.)))
            }
            body = body.child(content);
        }
        let edit = matches!(&self.form.intent, Intent::Edit(_));
        let approx=self.form.fields.iter().map(|f|match f.kind{
            Kind::Cards(ref cards)=>34.+71.*(cards.len().div_ceil(2) as f32),
            Kind::Line=>78.,Kind::Multi(h)=>h+47.,Kind::Info=>74.+24.*((f.value.chars().count()/38+f.value.lines().count())as f32),_=>51.
        }+if f.hint.is_empty(){0.}else{27.}).sum::<f32>()+if self.form.detail.is_empty(){152.}else{209.};
        let sheet = col()
            .id("form")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label(self.form.title.clone())
            .w(px(width))
            .h(px(
                (approx + if self.error.is_some() { 48. } else { 0. }).clamp(236., max_h)
            ))
            .rounded(px(21.))
            .shadow(p.floating_shadow(true))
            .bg(rgb(area(p)))
            .overflow_hidden()
            .child(
                row()
                    .h(px(58.))
                    .flex_shrink_0()
                    .px(px(22.))
                    .child(page_title(self.form.title.clone(), p))
                    .child(gap())
                    .child(
                        mini("form-x", Icon::X, "关闭", p)
                            .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx))),
                    ),
            )
            .child(hairline(p))
            .child(scroll("form-body", &self.scroll, body))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    text(error, 13., p.minus)
                        .px(px(24.))
                        .py(px(6.))
                        .line_height(px(19.)),
                )
            })
            .child(hairline(p))
            .child(
                row()
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        if let Some(button) = _bounds.last() {
                            gpui_liquid_glass::capture::record("form-submit", &[*button], _cx)
                        }
                    })
                    .h(px(60.))
                    .flex_shrink_0()
                    .px(px(22.))
                    .gap(px(10.))
                    .when(edit, |d| d.child(tiny("Ctrl + Enter 确认", p)))
                    .child(gap())
                    .when(edit, |d| {
                        d.child(
                            link("form-cancel", "取消", p)
                                .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx))),
                        )
                    })
                    .child(
                        button("form-commit", Icon::Check, self.form.confirm, true, cx)
                            .on_click(cx.listener(|this, _, w, cx| this.commit_form(w, cx))),
                    ),
            );
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(tint(0x071629, if p.dark { 125 } else { 74 }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(sheet)
    }
}

impl Studio {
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
        if let Some(mut e) = self.editor.take() {
            w.focus(&self.focus, cx);
            if let Intent::Edit(cb) = &e.form.intent {
                self.rejected = None;
                let result = e.values(cx).and_then(|values| {
                    ensure!(self.busy.is_none(), "请等待当前操作完成");
                    cb(self, values, w, cx)?;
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
        let fields = if let Some(map) = v.as_object() {
            map.iter()
                .map(|(key, value)| {
                    Item::note(
                        results::column_name(key),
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
        self.show(Form::new(title, fields), w, cx)
    }
}
#[cfg(feature = "capture")]
impl Editor {
    pub fn fill(
        &mut self,
        key: &str,
        value: String,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Result<()> {
        let i = self
            .form
            .fields
            .iter()
            .position(|f| f.key == key)
            .ok_or_else(|| anyhow::anyhow!("no field {key} in {}", self.form.title))?;
        match &self.controls[i] {
            Control::Line(input) => input.update(cx, |s, cx| s.set_value(value, w, cx)),
            Control::Multi(input, _) => input.update(cx, |s, cx| s.set_value(value, w, cx)),
            Control::Other => self.form.fields[i].value = value,
        }
        cx.notify();
        Ok(())
    }
}
