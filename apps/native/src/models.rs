//! Local inference assets are shared across projects. Only the explicit confirmation
//! below can issue an install. Browsing, seeing the preview and F5 are offline.
use super::*;
use shell::Confirm;
use textflow_models::{Model, State, Status, Task as ModelTask, catalog, model as spec};

const SMALL: &str = "bge-small-zh-v1.5-int8";

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Embedding,
    Analysis,
    Runtime,
    Installed,
}

impl Filter {
    fn matches(self, task: ModelTask, state: State) -> bool {
        match self {
            Self::All => true,
            Self::Embedding => task == ModelTask::Embedding,
            Self::Runtime => task == ModelTask::Acceleration,
            Self::Analysis => !matches!(task, ModelTask::Embedding | ModelTask::Acceleration),
            Self::Installed => state != State::Missing,
        }
    }
}

#[derive(Default)]
pub struct Center {
    filter: Filter,
    latest: Option<Vec<Status>>,
    root: Option<PathBuf>,
    available: Option<u64>,
    verifying: Option<String>,
    checked: Option<String>,
    failed: Option<String>,
}

impl Center {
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
        return format!("{}。DirectML 软件许可条款含数据收集说明。", m.license);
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

fn free_space(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        mb(bytes)
    }
}

fn contract(m: &Model) -> String {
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
    fn inventory(&self) -> &[Status] {
        self.models.latest.as_deref().unwrap_or(&self.ws.models)
    }
    pub fn model_state(&self, id: &str) -> State {
        let state = self
            .inventory()
            .iter()
            .find(|s| s.id == id)
            .map_or(State::Missing, |s| s.state);
        if state == State::Missing {
            return state;
        }
        if self.models.failed.as_deref() == Some(id) {
            State::Corrupt
        } else if self.models.checked.as_deref() == Some(id) {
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
            Op::RemoveModel => format!("已移除 {name}"),
            Op::SetModelRoot => "模型库已切换，原目录的文件保持不变".to_owned(),
            _ => "已刷新本地模型".to_owned(),
        };
        self.notice.done(message)
    }

    fn pick_model_root(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择共享模型库".into()),
        });
        cx.spawn_in(w, async move |view, cx| {
            let reply = chosen.await;
            let _ = view.update_in(cx, |s, w, cx| match reply {
                Ok(Ok(Some(paths))) => {
                    if let Some(selected) = paths.into_iter().next() {
                        s.review_model_root(Some(selected), w, cx)
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    s.notice.error("无法打开文件夹选择器");
                    cx.notify()
                }
            });
        })
        .detach();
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
            Item::note("当前模型库", current.display().to_string()),
            Item::note("切换至", next.display().to_string()),
            Item::note(
                "已有项目",
                "切换后只使用新位置的模型。缺少的模型可以从原目录离线导入，也可以随时切回。",
            ),
        ];
        self.show(
            Form::new("切换模型库", fields)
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

    pub fn model_commands(&self, _p: Palette, cx: &Context<Self>) -> Div {
        row()
            .gap(px(9.))
            .child(
                tool(
                    "reload-models",
                    Icon::RefreshCw,
                    "刷新本地清单  ·  F5",
                    false,
                    cx,
                )
                .on_click(cx.listener(|s, _, w, cx| s.send(Op::ListModels, json!({}), w, cx))),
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
                        button("open-models", Icon::Download, "模型中心", false, cx)
                            .on_click(cx.listener(|s, _, w, cx| s.open_models(w, cx))),
                    ),
            )
            .child(
                text(
                    "模型在所有项目间共享。可按需下载或离线导入，文档在本地分析。",
                    13.,
                    muted(p),
                )
                .line_height(px(21.)),
            )
    }

    pub fn model_page(&self, p: Palette, cx: &Context<Self>) -> Div {
        let narrow = self.panel_width < 815.;
        let pad = if narrow { 14. } else { 21. };
        let root = self.model_root().display().to_string();
        let n = self
            .inventory()
            .iter()
            .filter(|s| s.state != State::Missing)
            .count();
        let occupied = mb(self.inventory().iter().map(|s| s.bytes).sum());
        let free = self
            .available_space()
            .map(|b| format!(" · 可用 {}", free_space(b)))
            .unwrap_or_default();
        let mut groups = vec![
            ("全部", Filter::All),
            ("文本向量", Filter::Embedding),
            ("分析模型", Filter::Analysis),
        ];
        if catalog().iter().any(|m| m.task == ModelTask::Acceleration) {
            groups.push(("加速包", Filter::Runtime));
        }
        groups.push(("已安装", Filter::Installed));
        let mut rows = paper(p).flex_shrink_0();
        let mut count = 0;
        let mut available = catalog()
            .iter()
            .filter(|m| self.models.filter.matches(m.task, self.model_state(&m.id)))
            .collect::<Vec<_>>();
        available.sort_by_key(|m| (m.task != ModelTask::Embedding, m.id != SMALL));
        for (i, m) in available.into_iter().enumerate() {
            if i > 0 {
                rows = rows.child(div().h(px(1.)).mx(px(16.)).bg(rgb(line(p))))
            }
            rows = rows.child(self.model_row(i, m, p, cx));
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
                    .child(tiny("所有项目共享，按需安装。文本留在本机。", p)),
            )
            .child(
                col()
                    .items_end()
                    .child(bold(format!("{n} 项  ·  {occupied}"), 15., ink(p)))
                    .child(tiny(format!("已安装{free}"), p)),
            );
        let folder = row()
            .gap(px(7.))
            .flex_shrink_0()
            .child(icon(Icon::Folder, 14., muted(p)))
            .child(tiny(root.clone(), p).min_w_0().flex_1())
            .child(
                mini("copy-model-path", Icon::Copy, "复制模型库路径", p)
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
                            d.child(link("default-model-path", "恢复默认", p).on_click(
                                cx.listener(|s, _, w, cx| s.review_model_root(None, w, cx)),
                            ))
                        },
                    )
                    .child(
                        link("choose-model-path", "更改位置", p)
                            .on_click(cx.listener(|s, _, w, cx| s.pick_model_root(w, cx))),
                    )
                },
            );
        let tabs = Tabs::labels(
            "model-tabs",
            p,
            groups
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
                    .child(header)
                    .child(folder),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(tabs)
                    .child(gap())
                    .when(!narrow, |d| d.child(tiny(format!("{count} 项"), p))),
            )
            .child(rows);
        scroll("model-page", &self.scroll, body)
    }

    fn model_row(&self, i: usize, m: &'static Model, p: Palette, cx: &Context<Self>) -> Div {
        let narrow = self.panel_width < 815.;
        let (task, glyph) = task_info(m.task);
        let state = self.model_state(&m.id);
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
            State::Corrupt => title.child(badge("待校验", p.amber)),
            State::Ready => title.child(badge(
                if self.models.checked.as_deref() == Some(&m.id) {
                    "校验通过"
                } else {
                    "已安装"
                },
                teal(p),
            )),
            State::Missing if m.id == SMALL => title.child(badge("轻量", brand(p))),
            _ => title,
        };
        let context = if m.task == ModelTask::Embedding {
            format!(
                "{task}  ·  {} 维  ·  {}",
                m.dimensions,
                mb(m.download_bytes())
            )
        } else if m.task == ModelTask::Acceleration && present {
            format!("{task}  ·  {}  ·  {}", m.languages, mb(m.bytes()))
        } else {
            format!("{task}  ·  {}  ·  {}", m.languages, mb(m.download_bytes()))
        };
        let mut actions = row().flex_shrink_0().gap(px(5.)).child(
            mini(("model-details", i), Icon::Info, "详情与下载清单", p)
                .on_click(cx.listener(move |s, _, w, cx| s.model_detail(m, w, cx))),
        );
        if self.busy.is_none() {
            if present {
                actions = actions
                    .child(
                        mini(("model-remove", i), Icon::Trash, "移除本地文件", p)
                            .on_click(cx.listener(move |s, _, w, cx| s.remove_model(m, w, cx))),
                    )
                    .child(
                        link(("model-check", i), "校验", p)
                            .on_click(cx.listener(move |s, _, w, cx| s.verify_model(m, w, cx))),
                    );
            }
            if state != State::Ready {
                let offline = if m.task == ModelTask::Acceleration {
                    "选择一个 NuGet 包"
                } else {
                    "选择模型目录中的文件"
                };
                actions = actions
                    .child(
                        link(("model-import", i), "离线导入", p).on_click(cx.listener(
                            move |s, _, w, cx| {
                                s.choose_files(
                                    false,
                                    offline,
                                    move |s, paths, w, cx| {
                                        if let Some(source) = paths.into_iter().next() {
                                            s.review_model(m, Some(source), w, cx)
                                        }
                                    },
                                    w,
                                    cx,
                                )
                            },
                        )),
                    )
                    .child(
                        row()
                            .flex_shrink_0()
                            .on_children_prepainted(move |_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                if m.id == SMALL {
                                    gpui_liquid_glass::capture::record(
                                        "model-download",
                                        &_bounds,
                                        _cx,
                                    )
                                }
                            })
                            .child(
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
                            ),
                    );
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

    fn model_detail(&mut self, m: &'static Model, w: &mut Window, cx: &mut Context<Self>) {
        let mut fields = vec![
            Item::note(
                "模型与许可",
                format!("{}\n{}  ·  {}", contract(m), m.repository, license(m)),
            ),
            Item::note("版本", format!("{}  ·  {}", m.id, m.revision)),
        ];
        if !m.labels.is_empty() {
            fields.push(Item::note("输出标签", m.labels.join(" / ")));
        }
        fields.push(Item::note("离线导入",format!("{}。将下列文件放在同一目录，点击「离线导入」后任选其中一个文件。下载清单含固定版本链接和 SHA-256。",volume(m))));
        for file in m.downloads() {
            fields.push(Item::note(
                &format!("{}  ·  {}", file.name, mb(file.size)),
                format!("{}  ·  {}\n{}", file.repository, file.revision, file.remote),
            ));
        }
        let urls = source_urls(m);
        self.show(
            Form::new(&m.name, fields).detail(&m.description).commit(
                "复制下载清单",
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
                format!("可用空间仅 {}，请在模型中心更改位置。", free_space(n))
            }
            Some(n) => format!("当前磁盘可用 {}", free_space(n)),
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
        self.models.verifying = Some(m.id.clone());
        self.send(Op::VerifyModel, json!({"model_id":m.id}), w, cx)
    }
    pub fn remove_model(&mut self, m: &'static Model, w: &mut Window, cx: &mut Context<Self>) {
        self.ask(
            Question::new(
                "移除本地文件？",
                format!(
                    "将移除 {}（{}）。所有项目都需要重新安装后才能再次使用。已保存的结果将保留。",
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
    use super::{Filter, SMALL, State, catalog, contract, source_urls, spec};
    #[test]
    fn tasks_are_discoverable_and_damaged_installs_remain_repairable() {
        for m in catalog() {
            assert!(Filter::All.matches(m.task, State::Missing));
            assert_eq!(
                [Filter::Embedding, Filter::Analysis, Filter::Runtime]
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
