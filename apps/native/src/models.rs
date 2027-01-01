//! Local inference assets are shared across projects. Only the explicit confirmation
//! below can issue an install. Browsing, seeing the preview and F5 are offline.
use super::*;
use coach::tasks::{ACCELERATOR, BGE, Task};
use gpui_liquid_glass::Form as GlassForm;
use shell::Confirm;
use textflow_models::{Model, State, Status, Task as ModelTask, catalog, model as spec};

const SMALL: &str = "bge-small-zh-v1.5-int8";

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filter {
    #[default]
    All,
    Embedding,
    Analysis,
    Speech,
    Runtime,
    Installed,
}

pub(crate) fn filters() -> Vec<(&'static str, Filter)> {
    let mut groups = vec![
        ("全部", Filter::All),
        ("文本向量", Filter::Embedding),
        ("分析模型", Filter::Analysis),
        ("语音", Filter::Speech),
    ];
    if catalog().iter().any(|m| m.task == ModelTask::Acceleration) {
        groups.push(("加速包", Filter::Runtime));
    }
    groups.push(("本机已有", Filter::Installed));
    groups
}

impl Filter {
    fn matches(self, task: ModelTask, state: State) -> bool {
        match self {
            Self::All => true,
            Self::Embedding => task == ModelTask::Embedding,
            Self::Runtime => task == ModelTask::Acceleration,
            Self::Speech => task == ModelTask::Speech,
            Self::Analysis => !matches!(
                task,
                ModelTask::Embedding | ModelTask::Acceleration | ModelTask::Speech
            ),
            Self::Installed => state != State::Missing,
        }
    }

    fn exposing(self, task: ModelTask, state: State) -> Self {
        if self.matches(task, state) {
            return self;
        }
        match task {
            ModelTask::Embedding => Self::Embedding,
            ModelTask::Speech => Self::Speech,
            ModelTask::Acceleration => Self::Runtime,
            _ => Self::Analysis,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModelButton {
    Details,
    Verify,
    Remove,
    Offline,
    Download,
}

#[derive(Default)]
pub struct Center {
    pub(crate) filter: Filter,
    latest: Option<Vec<Status>>,
    root: Option<PathBuf>,
    available: Option<u64>,
    verifying: Option<String>,
    checked: Option<String>,
    failed: Option<String>,
}

impl Center {
    pub(crate) fn verified(&self, id: &str) -> bool {
        self.checked.as_deref() == Some(id)
    }
    pub fn reset_inventory(&mut self) {
        *self = Self {
            filter: self.filter,
            ..Default::default()
        }
    }
    pub fn failed_check(&mut self) {
        self.failed = self.verifying.take();
        self.checked = None;
    }
}

fn task_info(task: ModelTask) -> (&'static str, Icon) {
    match task {
        ModelTask::Embedding => ("文本向量", Icon::Network),
        ModelTask::Speech => ("语音合成", Icon::Activity),
        ModelTask::Sentiment => ("情感分析", Icon::Activity),
        ModelTask::Ner => ("实体识别", Icon::TextSearch),
        ModelTask::ZeroShot => ("零样本分类", Icon::Layers),
        ModelTask::Rerank => ("检索重排", Icon::GitCompare),
        ModelTask::Acceleration => ("推理加速", Icon::Cpu),
    }
}

fn mb(bytes: u64) -> String {
    if bytes == 0 {
        "0 MB".to_owned()
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

fn license(m: &Model) -> String {
    if m.task == ModelTask::Acceleration {
        return format!("{} · 安装目录中附有 ORT 许可文件与第三方声明。", m.license);
    }
    let name = match m.license.as_str() {
        "mit" => "MIT",
        "apache-2.0" => "Apache-2.0",
        other => other,
    };
    format!("原模型许可  ·  {name}")
}

fn source_urls(m: &Model) -> String {
    let mut text = format!(
        "{}  ·  {}\n{}\n{}\nSHA-256  {}\n",
        m.name,
        m.id,
        license(m),
        m.url(),
        m.fingerprint()
    );
    if m.offline_only() {
        let source = &m.files[0];
        text.push_str(&format!(
            "\n转换前的归档\n{}\nSHA-256  {}\n\n离线导入文件\n",
            source.url(),
            source.revision
        ));
        for file in &m.files {
            if file.url() != source.url() {
                text.push_str(&format!("{}\n", file.url()));
            }
            text.push_str(&format!(
                "{}  ({} bytes)\nSHA-256  {}\n",
                file.name, file.size, file.sha256
            ));
        }
        return text;
    }
    for file in m.downloads() {
        text.push_str(&format!(
            "\n{}  ({} bytes)\n{}\nSHA-256  {}\n",
            file.name,
            file.size,
            file.url(),
            file.sha256
        ));
    }
    if !m.archives.is_empty() {
        text.push_str("\n安装文件\n");
        for file in &m.files {
            text.push_str(&format!(
                "{}  ({} bytes)\nSHA-256  {}\n",
                file.name, file.size, file.sha256
            ));
        }
    }
    text
}

fn volume(m: &Model) -> String {
    if m.archives.is_empty() {
        format!("{} 个文件  ·  {}", m.files.len(), mb(m.bytes()))
    } else {
        format!(
            "安装包 {}  ·  安装后占用 {}",
            mb(m.download_bytes()),
            mb(m.bytes())
        )
    }
}

fn disk_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        mb(bytes)
    }
}

// The inventory reports the active source for each model. An installed
// override occupies the user library, never the application's storage budget.
fn usage(inventory: &[Status], bundled: bool) -> (usize, u64) {
    inventory
        .iter()
        .filter(|s| s.bundled == bundled && s.state != State::Missing)
        .fold((0, 0), |(n, bytes), s| (n + 1, bytes + s.bytes))
}

fn location_note(status: &Status, state: State) -> Item {
    let (label, hint) = match (status.bundled, state) {
        (true, State::Corrupt) => (
            "内置文件异常",
            "请先校验。若未通过，请重新解压完整便携包或重新安装 Studio。",
        ),
        (true, _) => (
            "内置模型 · 只读",
            "可直接离线使用。切换用户库不会移动或删除内置文件。",
        ),
        (false, State::Missing) => ("安装位置", "确认下载或离线导入后才会写入用户库。"),
        (false, _) => ("用户库", "同名模型优先使用用户库中的副本。"),
    };
    Item::note(label, format!("{hint}\n{}", status.path.display()))
}

fn contract(m: &Model) -> String {
    if m.id == textflow_models::KOKORO_ID {
        return "中英 · Kokoro 1.1 · 6 音色 · 24 kHz 单声道".into();
    }
    if m.id == textflow_models::KOKORO_V1_ID {
        return "中英 · Kokoro 1.0 · 36 音色 · 24 kHz 单声道".into();
    }
    if m.task == ModelTask::Speech {
        return "中文 · 绿豆 LVD2 · 拼音转换 · 24 kHz 单声道".into();
    }
    if m.task == ModelTask::Acceleration {
        return format!(
            "{}  ·  {}",
            m.languages,
            m.archives
                .iter()
                .map(|a| format!("{} {}", a.repository, a.revision))
                .collect::<Vec<_>>()
                .join(" + ")
        );
    }
    let mut desc = format!(
        "{}  ·  {}  ·  {}  ·  最长 {} tokens",
        m.languages,
        m.architecture.to_ascii_uppercase(),
        m.precision.to_ascii_uppercase(),
        m.max_tokens
    );
    if m.task == ModelTask::Embedding {
        desc.push_str(&format!("  ·  {} 维", m.dimensions))
    }
    desc
}

impl Studio {
    pub fn open_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.models.filter = Filter::All;
        self.go(Page::Models, w, cx)
    }
    fn model_destination(&self, task: Task) -> Option<(&'static Model, ModelButton)> {
        use ModelButton::*;
        let button = match task {
            Task::ModelInfo => return Some((spec(BGE).ok()?, Details)),
            Task::VerifyModel => return Some((spec(BGE).ok()?, Verify)),
            Task::Accelerator => return Some((spec(ACCELERATOR).ok()?, Download)),
            Task::OfflineAccelerator => return Some((spec(ACCELERATOR).ok()?, Offline)),
            Task::ChooseModelInfo => Details,
            Task::VerifyOtherModel => Verify,
            Task::RemoveUserModel => Remove,
            Task::OfflineModel => Offline,
            Task::RepairModel => Download,
            _ => return None,
        };
        // Show an eligible example in the current filter when possible. The
        // user still chooses which model to act on, including in the picker.
        let model = catalog()
            .iter()
            .filter(|m| task.eligible_model(self, &m.id))
            .min_by_key(|m| {
                let state = self.model_state(&m.id);
                (
                    !self.models.filter.matches(m.task, state),
                    matches!(button, Offline | Download) && state != State::Corrupt,
                    matches!(button, Details | Verify) && m.id == BGE,
                    m.task == ModelTask::Acceleration,
                )
            })?;
        Some((model, button))
    }

    pub(crate) fn expose_model(&mut self, task: Task) {
        if task.blocked(self).is_none()
            && let Some((model, _)) = self.model_destination(task)
        {
            self.models.filter = self
                .models
                .filter
                .exposing(model.task, self.model_state(&model.id));
        }
    }
    fn inventory(&self) -> &[Status] {
        self.models.latest.as_deref().unwrap_or(&self.ws.models)
    }
    fn model_status(&self, id: &str) -> Option<&Status> {
        self.inventory().iter().find(|s| s.id == id)
    }
    pub(crate) fn bundled_model(&self, id: &str) -> bool {
        self.model_status(id).is_some_and(|s| s.bundled)
    }
    pub fn model_state(&self, id: &str) -> State {
        let state = self.model_status(id).map_or(State::Missing, |s| s.state);
        if state == State::Missing {
            return state;
        }
        if self.models.failed.as_deref() == Some(id) {
            State::Corrupt
        } else if self.models.verified(id) {
            State::Ready
        } else {
            state
        }
    }
    pub fn model_root(&self) -> PathBuf {
        if let Some(root) = &self.models.root {
            root.clone()
        } else if self.ws.model_root.as_os_str().is_empty() {
            self.workspace_dir.join("models")
        } else {
            self.ws.model_root.clone()
        }
    }
    fn available_space(&self) -> Option<u64> {
        if self.models.latest.is_some() {
            self.models.available
        } else {
            self.ws.model_space
        }
    }
    pub fn model_reply(&mut self, op: Op, mut v: Value) {
        let Ok(inventory) = serde_json::from_value(v["models"].take()) else {
            self.notice.error("无法读取模型清单，请按 F5 刷新");
            return;
        };
        self.models.reset_inventory();
        self.models.latest = Some(inventory);
        self.models.available = v["available"].as_u64();
        self.models.root = v["root"].as_str().map(PathBuf::from);
        let id = field(&v, "model_id");
        let name = spec(id).map_or(id, |m| m.name.as_str());
        let message = match op {
            Op::VerifyModel => {
                self.models.checked = Some(id.to_owned());
                format!("{name} 已通过 SHA-256 校验")
            }
            Op::InstallModel => format!("已安装 {name}"),
            Op::RemoveModel if self.bundled_model(id) => {
                format!("已移除用户副本，{name} 已切回内置版本")
            }
            Op::RemoveModel => format!("已移除 {name}"),
            Op::SetModelRoot => "模型库已切换，原目录的文件保持不变".to_owned(),
            _ => "已刷新本地模型".to_owned(),
        };
        self.refresh_model_target();
        self.notice.done(message)
    }

    pub(crate) fn pick_model_root(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_files(
            files::Kind::ModelRoot,
            |s, paths, w, cx| {
                if let Some(selected) = paths.into_iter().next() {
                    s.review_model_root(Some(selected), w, cx)
                }
            },
            w,
            cx,
        );
    }
    pub fn review_model_root(
        &mut self,
        directory: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.model_root();
        let next = directory
            .clone()
            .unwrap_or_else(|| self.workspace_dir.join("models"));
        let fields = vec![
            Item::note("当前用户库", current.display().to_string()),
            Item::note("切换至", next.display().to_string()),
            Item::note(
                "已有项目",
                "优先读取新位置中的模型，其次使用内置版本。缺少的模型可从原目录离线导入，也可以随时切回。",
            ),
        ];
        self.show(
            Form::new("切换用户模型库", fields)
                .detail("此设置对当前工作区的所有项目生效，重启后保留。已有文件不会移动或删除。")
                .commit("确认切换", move |s, _, w, cx| {
                    s.send(
                        Op::SetModelRoot,
                        json!({"root":current,"path":directory}),
                        w,
                        cx,
                    );
                    Ok(())
                }),
            w,
            cx,
        )
    }

    pub fn model_nav(&self, p: Palette, cx: &Context<Self>) -> Div {
        let selected = self.page == Page::Models;
        let color = if selected { brand(p) } else { ink(p) };
        row()
            .flex_shrink_0()
            .on_children_prepainted(|_bounds, _, _cx| {
                #[cfg(feature = "capture")]
                gpui_liquid_glass::capture::record("models-open", &_bounds, _cx)
            })
            .child(
                tap("models-nav")
                    .aria_label("模型中心")
                    .w_full()
                    .h(px(33.))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(px(12.))
                    .gap(px(10.))
                    .hover(move |s| s.bg(tint(p.muted, 19)))
                    .when(selected, |d| d.bg(tint(p.blue, 26)))
                    .child(icon(Icon::Cpu, 17., color))
                    .when(!self.compact, |d| {
                        d.px(px(12.))
                            .child(text("模型中心", 14., color))
                            .child(gap())
                    })
                    .tooltip(|w, cx| Tooltip::new("模型中心").build(w, cx))
                    .on_click(cx.listener(|s, _, w, cx| s.open_models(w, cx))),
            )
    }

    pub fn model_commands(&self, p: Palette, cx: &Context<Self>) -> Div {
        row()
            .gap(px(9.))
            .child(
                self.setting_control(
                    "reload-models",
                    tool(
                        "reload-models",
                        Icon::RefreshCw,
                        "刷新本地清单  ·  F5",
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.send(Op::ListModels, json!({}), w, cx))),
                    p,
                ),
            )
            .when(self.project().is_some(), |d| {
                d.child(
                    button("models-to-graph", Icon::Workflow, "工作流", false, cx)
                        .on_click(cx.listener(|s, _, w, cx| s.go(Page::Workflow, w, cx))),
                )
            })
    }

    pub fn model_card(&self, p: Palette, cx: &Context<Self>) -> Div {
        paper(p)
            .p(px(18.))
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                row()
                    .gap(px(10.))
                    .child(tag_icon(Icon::Cpu, brand(p), 34.))
                    .child(heading("本地推理", p))
                    .child(gap())
                    .child(
                        button("open-models", Icon::Box, "模型中心", false, cx)
                            .on_click(cx.listener(|s, _, w, cx| s.open_models(w, cx))),
                    ),
            )
            .child(
                text(
                    "所有项目共享本地模型。内置模型可直接离线使用，也可在模型中心管理用户库。",
                    13.,
                    muted(p),
                )
                .line_height(px(21.)),
            )
    }

    pub fn model_page(&self, p: Palette, cx: &Context<Self>) -> Div {
        let form = GlassForm::new(p);
        let narrow = self.panel_width < 815.;
        let pad = if narrow { 14. } else { 21. };
        let root = self.model_root().display().to_string();
        let (bundled, included) = usage(self.inventory(), true);
        let (installed, occupied) = usage(self.inventory(), false);
        let free = self
            .available_space()
            .map(|b| format!(" · 可用 {}", disk_size(b)))
            .unwrap_or_default();
        let guide = self.guided_model_task();
        let unavailable =
            guide.and_then(|(task, id)| task.blocked(self).map(|reason| (id, reason)));
        let destination = guide
            .filter(|_| unavailable.is_none())
            .and_then(|(task, id)| {
                self.model_destination(task)
                    .map(|(model, button)| (model, id, button))
            });
        let mut rows = paper(p).flex_shrink_0();
        let mut count = 0;
        let mut available = catalog()
            .iter()
            .filter(|m| self.models.filter.matches(m.task, self.model_state(&m.id)))
            .collect::<Vec<_>>();
        // Keep the same first ready embedding as the semantic wizard. With
        // no local model, surface the small download first.
        available.sort_by_key(|m| {
            let pending = m.task == ModelTask::Embedding && self.model_state(&m.id) != State::Ready;
            (
                m.task != ModelTask::Embedding,
                pending,
                pending && m.id != SMALL,
            )
        });
        for (i, m) in available.into_iter().enumerate() {
            if i > 0 {
                rows = rows.child(div().px(px(16.)).child(hairline(p)))
            }
            let target = destination
                .filter(|(model, _, _)| model.id == m.id)
                .map(|(_, id, button)| (id, button));
            rows = rows.child(
                self.model_row(i, m, target, p, cx)
                    .when(i == 0, |d| self.orb_region(d.relative(), "models-entry")),
            );
            count += 1;
        }
        if count == 0 {
            rows = rows.child(blank(
                Icon::Folder,
                "尚未安装模型",
                "切换到「全部」，选择一个模型下载或离线导入。",
                p,
            ))
        }
        let header = row()
            .gap(px(12.))
            .flex_shrink_0()
            .child(tag_icon(
                Icon::Database,
                teal(p),
                if narrow { 38. } else { 44. },
            ))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(heading("本地模型库", p))
                    .child(tiny(
                        if bundled > 0 {
                            "内置模型可离线使用，同名模型优先读取用户库。"
                        } else {
                            "所有项目共享，可下载或离线导入。"
                        },
                        p,
                    )),
            )
            .child(
                col()
                    .items_end()
                    .child(bold(
                        format!("使用内置 {bundled} 项  ·  {}", disk_size(included)),
                        14.,
                        ink(p),
                    ))
                    .child(tiny(
                        format!("用户库 {installed} 项 · {}{free}", disk_size(occupied)),
                        p,
                    )),
            );
        let folder = row()
            .gap(px(7.))
            .flex_shrink_0()
            .child(icon(Icon::Folder, 14., muted(p)))
            .child(tiny("用户库", p))
            .child(tiny(root.clone(), p).min_w_0().flex_1())
            .child(
                tool(
                    "copy-model-path",
                    Icon::Copy,
                    "复制用户模型库路径",
                    false,
                    cx,
                )
                .on_click(cx.listener(move |s, _, _, cx| s.copy(root.clone(), cx))),
            )
            .when(textflow_models::has_override(), |d| {
                d.child(badge("TEXTFLOW_MODEL_DIR", muted(p)))
            })
            .when(
                !textflow_models::has_override() && self.busy.is_none(),
                |d| {
                    d.when(
                        self.model_root() != self.workspace_dir.join("models"),
                        |d| {
                            d.child(
                                self.setting_control(
                                    "default-model-path",
                                    form.link("default-model-path", "恢复默认")
                                        .flex_shrink_0()
                                        .on_click(cx.listener(|s, _, w, cx| {
                                            s.review_model_root(None, w, cx)
                                        })),
                                    p,
                                ),
                            )
                        },
                    )
                    .child(
                        self.setting_control(
                            "choose-model-path",
                            form.secondary("choose-model-path", "更改位置")
                                .on_click(cx.listener(|s, _, w, cx| s.pick_model_root(w, cx))),
                            p,
                        ),
                    )
                },
            );
        let tabs = Tabs::labels(
            "model-tabs",
            p,
            filters()
                .into_iter()
                .map(|(name, g)| (name, self.models.filter == g, g)),
            false,
            cx.listener(|s, g: &Filter, _, cx| {
                s.models.filter = *g;
                reset(&s.scroll);
                cx.notify()
            }),
        );
        let body = col()
            .px(px(pad))
            .pt(px(if narrow { 8. } else { 14. }))
            .pb(px(22.))
            .gap(px(if narrow { 10. } else { 14. }))
            .child(
                paper(p)
                    .flex_shrink_0()
                    .px(px(17.))
                    .pt(px(14.))
                    .pb(px(6.))
                    .gap(px(5.))
                    .child(self.orb_region(header.relative(), "models-status"))
                    .child(self.orb_region(folder.relative(), "models-library"))
                    .when_some(unavailable, |d, (id, reason)| {
                        d.child(self.setting_control(id, form.callout(reason, p.amber), p))
                    }),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(self.setting_control("model-tabs", tabs, p))
                    .child(gap())
                    .when(!narrow, |d| d.child(tiny(format!("{count} 项"), p)))
                    .map(|d| self.orb_region(d.relative(), "models-filter")),
            )
            .child(rows);
        scroll("model-page", &self.scroll, body)
    }

    fn model_row(
        &self,
        i: usize,
        m: &'static Model,
        target: Option<(&'static str, ModelButton)>,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let form = GlassForm::new(p);
        let narrow = self.panel_width < 815.;
        let (task, glyph) = task_info(m.task);
        let state = self.model_state(&m.id);
        let bundled = self.bundled_model(&m.id);
        let present = state != State::Missing;
        let color = match m.task {
            ModelTask::Embedding => brand(p),
            ModelTask::Acceleration => p.amber,
            _ => teal(p),
        };
        let mut title = row()
            .gap(px(7.))
            .child(bold(m.name.clone(), 14.5, ink(p)).truncate());
        title = match state {
            State::Corrupt => {
                title.child(badge(if bundled { "内置异常" } else { "待校验" }, p.amber))
            }
            State::Ready => title.child(badge(
                match (bundled, self.models.verified(&m.id)) {
                    (true, false) => "内置",
                    (true, true) => "内置 · 已校验",
                    (false, true) => "用户库 · 已校验",
                    (false, false) => "用户库",
                },
                teal(p),
            )),
            State::Missing if m.id == SMALL => title.child(badge("轻量", brand(p))),
            _ => title,
        };
        let context = if m.task == ModelTask::Embedding {
            format!(
                "{task}  ·  {}  ·  {} 维  ·  {}",
                m.precision.to_ascii_uppercase(),
                m.dimensions,
                mb(m.download_bytes())
            )
        } else if m.task == ModelTask::Acceleration && present {
            format!("{task}  ·  {}  ·  {}", m.languages, mb(m.bytes()))
        } else {
            format!("{task}  ·  {}  ·  {}", m.languages, mb(m.download_bytes()))
        };
        let mark = |kind: ModelButton, control: Stateful<Div>| {
            let control = self.orb_mark(control.relative(), crate::coach::Subject::Action);
            if let Some((id, _)) = target.filter(|(_, button)| *button == kind) {
                self.setting_control(id, control, p).into_any_element()
            } else {
                control.into_any_element()
            }
        };
        let mut actions = row()
            .flex_shrink_0()
            .gap(px(5.))
            .on_children_prepainted(move |_bounds, _, _cx| {
                #[cfg(feature = "capture")]
                if m.id == SMALL {
                    gpui_liquid_glass::capture::record("model-actions", &_bounds, _cx)
                } else if m.id == textflow_models::KOKORO_ID {
                    gpui_liquid_glass::capture::record("kokoro-actions", &_bounds, _cx)
                } else if m.id == textflow_models::KOKORO_V1_ID {
                    gpui_liquid_glass::capture::record("kokoro-v1-actions", &_bounds, _cx)
                } else if m.id == textflow_models::SPEECH_ID {
                    gpui_liquid_glass::capture::record("speech-model-actions", &_bounds, _cx)
                }
            })
            .child(mark(
                ModelButton::Details,
                if bundled && state == State::Corrupt {
                    form.secondary(("model-details", i), "恢复说明")
                } else {
                    tool(
                        ("model-details", i),
                        Icon::Info,
                        "详情与文件来源",
                        false,
                        cx,
                    )
                }
                .on_click(cx.listener(move |s, _, w, cx| s.model_detail(m, w, cx))),
            ));
        if self.busy.is_none() {
            if present {
                actions = actions
                    .when(!bundled, |d| {
                        d.child(mark(
                            ModelButton::Remove,
                            tool(
                                ("model-remove", i),
                                Icon::Trash,
                                "移除用户库副本",
                                false,
                                cx,
                            )
                            .on_click(cx.listener(move |s, _, w, cx| s.remove_model(m, w, cx))),
                        ))
                    })
                    .child(mark(
                        ModelButton::Verify,
                        form.secondary(("model-check", i), "校验")
                            .on_click(cx.listener(move |s, _, w, cx| s.verify_model(m, w, cx))),
                    ));
            }
            if !bundled && state != State::Ready {
                let offline = if m.task == ModelTask::Acceleration {
                    files::Kind::Accelerator
                } else {
                    files::Kind::Model
                };
                actions = actions
                    .child(mark(
                        ModelButton::Offline,
                        form.secondary(("model-import", i), "离线导入")
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.choose_files(
                                    offline,
                                    move |s, paths, w, cx| {
                                        if let Some(source) = paths.into_iter().next() {
                                            s.review_model(m, Some(source), w, cx)
                                        }
                                    },
                                    w,
                                    cx,
                                )
                            })),
                    ))
                    .when(!m.offline_only(), |d| {
                        d.child(mark(
                            ModelButton::Download,
                            button(
                                m.id.as_str(),
                                Icon::Download,
                                if present { "修复" } else { "下载" },
                                m.id == SMALL,
                                cx,
                            )
                            .on_click(
                                cx.listener(move |s, _, w, cx| s.review_model(m, None, w, cx)),
                            ),
                        ))
                    });
            }
        }
        row()
            .px(px(if narrow { 12. } else { 17. }))
            .py(px(if narrow { 12. } else { 14. }))
            .gap(px(12.))
            .flex_shrink_0()
            .child(tag_icon(glyph, color, if narrow { 34. } else { 38. }))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(title)
                    .child(tiny(context, p))
                    .when(!narrow, |d| d.child(tiny(m.description.clone(), p))),
            )
            .child(actions)
    }

    pub(crate) fn model_detail(
        &mut self,
        m: &'static Model,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.model_state(&m.id);
        let bundled = self.bundled_model(&m.id);
        let mut fields = Vec::new();
        if let Some(status) = self.model_status(&m.id) {
            fields.push(location_note(status, state));
        }
        fields.push(Item::note(
            "模型与许可",
            format!("{}\n{}  ·  {}", contract(m), m.repository, license(m)),
        ));
        fields.push(Item::note("版本", format!("{}  ·  {}", m.id, m.revision)));
        if !m.labels.is_empty() {
            fields.push(Item::note(
                if m.task == ModelTask::Speech {
                    "音色"
                } else {
                    "输出标签"
                },
                m.labels.join(" / "),
            ));
        }
        if !bundled && state != State::Ready {
            fields.push(Item::note(
                "离线导入",
                if m.offline_only() {
                    format!("从同版本程序的 bundled-models/{} 目录选择 tokens.txt。原始模型需转换后才能使用。", m.id)
                }else if m.task == ModelTask::Acceleration {
                    format!("{}。点击「离线导入」并选择下列原始 NuGet 包。下载清单含固定版本链接和 SHA-256。", volume(m))
                } else {
                    format!("{}。将下列文件放在同一目录，点击「离线导入」后任选其中一个文件。下载清单含固定版本链接和 SHA-256。", volume(m))
                },
            ));
        }
        for file in m.downloads() {
            fields.push(Item::note(
                &format!("{}  ·  {}", file.name, mb(file.size)),
                if m.offline_only() {
                    format!("SHA-256  {}", file.sha256)
                } else {
                    format!("{}  ·  {}\n{}", file.repository, file.revision, file.remote)
                },
            ));
        }
        let urls = source_urls(m);
        self.show(
            Form::new(&m.name, fields).detail(&m.description).commit(
                if bundled || m.offline_only() {
                    "复制来源清单"
                } else {
                    "复制下载清单"
                },
                move |s, _, _, cx| {
                    s.copy(urls.clone(), cx);
                    Ok(())
                },
            ),
            w,
            cx,
        )
    }

    pub fn review_model(
        &mut self,
        m: &'static Model,
        path: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offline = path.is_some();
        let source = if offline { "offline" } else { "download" };
        let request = json!({"model_id":m.id,"source":source,"path":path,"fingerprint":m.fingerprint(),"root":self.model_root()});
        let verb = if offline {
            "确认导入"
        } else {
            "下载并安装"
        };
        let origin = if let Some(src) = path {
            format!("从 {} 所在目录导入，不联网。", src.display())
        } else {
            let hosts = if !m.archives.is_empty() {
                "NuGet"
            } else if m.task == ModelTask::Speech {
                "GitHub"
            } else {
                "Hugging Face"
            };
            format!("从 {hosts} 获取固定版本，下载时可停止。不会上传项目或语料。")
        };
        let mut sources = m
            .downloads()
            .iter()
            .map(|f| f.repository.as_str())
            .collect::<Vec<_>>();
        sources.sort_unstable();
        sources.dedup();
        let disk = match self.available_space() {
            Some(n) if n < m.staging_bytes() => {
                format!("可用空间仅 {}，请在模型中心更改位置。", disk_size(n))
            }
            Some(n) => format!("当前磁盘可用 {}", disk_size(n)),
            None => "将在安装时检查磁盘空间。".to_owned(),
        };
        let fields = vec![
            Item::note("用途与规格", format!("{}\n{}", m.description, contract(m))),
            Item::note(
                "来源与许可",
                format!("{}\n{}", sources.join("  ·  "), license(m)),
            ),
            Item::note(
                "文件校验",
                format!("{}。安装前逐个比对 SHA-256。", volume(m)),
            ),
            Item::note(
                "安装目录与磁盘空间",
                format!(
                    "{}\n安装时需要约 {}  ·  {disk}",
                    self.model_root().join(&m.id).display(),
                    mb(m.staging_bytes())
                ),
            ),
        ];
        self.show(
            Form::new(
                format!(
                    "{} · {}",
                    if offline {
                        "离线导入"
                    } else {
                        "安装确认"
                    },
                    m.name
                ),
                fields,
            )
            .detail(origin)
            .commit(verb, move |s, _, w, cx| {
                s.send(Op::InstallModel, request.clone(), w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }

    pub fn verify_model(&mut self, m: &'static Model, w: &mut Window, cx: &mut Context<Self>) {
        // The check link disappears while the worker is busy. Keep shortcuts
        // on the model page alive when that control loses its focus handle.
        w.focus(&self.focus, cx);
        self.models.verifying = Some(m.id.clone());
        self.send(Op::VerifyModel, json!({"model_id":m.id}), w, cx)
    }
    pub fn remove_model(&mut self, m: &'static Model, w: &mut Window, cx: &mut Context<Self>) {
        self.ask(
            Question::new(
                "移除用户库副本？",
                format!(
                    "将移除 {}（{}）。所有项目都会切回内置版本，若无内置版本需重新安装。已保存的结果将保留。",
                    m.name,
                    mb(m.bytes())
                ),
                "移除",
            )
            .destructive(),
            Confirm::Submit(
                Op::RemoveModel,
                json!({"model_id":m.id,"fingerprint":m.fingerprint(),"root":self.model_root()}),
            ),
            w,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BGE, Filter, ModelTask, SMALL, State, Status, catalog, contract, filters, location_note,
        source_urls, spec, usage,
    };

    #[test]
    fn locating_a_model_preserves_usable_filters_and_reveals_hidden_targets() {
        let bge = spec(BGE).unwrap();
        assert_ne!(bge.id, SMALL);
        assert!(bge.precision.eq_ignore_ascii_case("fp32"));
        for (_, filter) in filters() {
            for state in [State::Ready, State::Corrupt, State::Missing] {
                let shown = filter.exposing(bge.task, state);
                assert!(shown.matches(bge.task, state));
                if filter.matches(bge.task, state) {
                    assert!(shown == filter);
                } else {
                    assert!(shown == Filter::Embedding);
                }
            }
        }
        assert!(
            Filter::Installed.exposing(ModelTask::Acceleration, State::Missing) == Filter::Runtime
        );
        assert!(Filter::Embedding.exposing(ModelTask::Ner, State::Corrupt) == Filter::Analysis);
    }

    #[test]
    fn user_library_usage_and_repair_advice_exclude_bundled_files() {
        let bundled = Status {
            id: SMALL.into(),
            state: State::Ready,
            bytes: 24_450_743,
            path: "程序/bundled-models/中文模型".into(),
            bundled: true,
        };
        let user = Status {
            id: "chinese-ner".into(),
            state: State::Corrupt,
            bytes: 200,
            path: "用户库/实体".into(),
            bundled: false,
        };
        let missing = Status {
            id: "bge-m3".into(),
            state: State::Missing,
            bytes: 0,
            path: "用户库/多语言".into(),
            bundled: false,
        };
        let note = location_note(&bundled, State::Ready);
        assert!(note.label.contains("只读") && note.value.contains("中文模型"));
        assert!(
            location_note(&bundled, State::Corrupt)
                .value
                .contains("重新解压")
        );
        assert_eq!(location_note(&user, user.state).label, "用户库");
        assert_eq!(location_note(&missing, missing.state).label, "安装位置");
        let inventory = [bundled, user, missing];
        assert_eq!(usage(&inventory, true), (1, 24_450_743));
        assert_eq!(usage(&inventory, false), (1, 200));
    }
    #[test]
    fn tasks_are_discoverable_and_damaged_installs_remain_repairable() {
        for m in catalog() {
            assert!(Filter::All.matches(m.task, State::Missing));
            assert_eq!(
                [
                    Filter::Embedding,
                    Filter::Analysis,
                    Filter::Speech,
                    Filter::Runtime
                ]
                .iter()
                .filter(|f| f.matches(m.task, State::Ready))
                .count(),
                1
            );
            assert!(!Filter::Installed.matches(m.task, State::Missing));
            assert!(Filter::Installed.matches(m.task, State::Corrupt));
            let list = source_urls(m);
            for asset in m.downloads() {
                assert!(list.contains(&asset.url()) && list.contains(&asset.sha256));
            }
            assert!(list.contains(&m.fingerprint()));
            assert!(!contract(m).is_empty());
        }
        assert!(spec(SMALL).unwrap().download_bytes() < 25_000_000);
    }
}
