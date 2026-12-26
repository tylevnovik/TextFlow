//! A transient index of navigable objects. It holds names, IDs and aliases,
//! never corpus text or dictionary rows. Searching does not change page filters.
use super::*;
use gpui_liquid_glass::{Autocomplete, SuggestionAction, gpui::component::input::InputEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Page(Page),
    Project(String),
    Node(String),
    Result(String),
    Dictionary(String, String),
    Action(Command),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Guide,
    Create,
    Import,
    Document,
    Inspect,
    Plan,
    Compare,
}
struct Entry {
    title: String,
    hint: String,
    group: String,
    page: Page,
    target: Target,
    needle: String,
    normalized: String,
}
impl Entry {
    fn new(
        target: Target,
        page: Page,
        group: &str,
        title: &str,
        hint: &str,
        aliases: &str,
    ) -> Self {
        Self {
            target,
            page,
            title: title.into(),
            hint: hint.into(),
            group: group.into(),
            needle: format!("{title} {group} {hint} {aliases}").to_lowercase(),
            normalized: title.to_lowercase(),
        }
    }
}
fn index(s: &Studio) -> Vec<Entry> {
    let mut list = Vec::new();
    for (i, page) in Page::ALL.into_iter().enumerate() {
        if s.project().is_none() && !matches!(page, Page::Settings | Page::Models | Page::Projects)
        {
            continue;
        }
        let aliases = match page {
            Page::Projects => "workspace open 打开 最近",
            Page::Overview => "主页 首页 概况 overview",
            Page::Corpus => "corpus 文档 数据 语料",
            Page::Dictionary => "dictionary 规则 词典 词库",
            Page::Workflow => "workflow DAG 流程 编排 画布",
            Page::Results => "results 统计 输出 表格 图表 结果",
            Page::History => "history 日志 历史 产物",
            Page::Reviews => "reviews 人工 审核",
            Page::Experiments => "experiments 复算 参数 矩阵",
            Page::Models => {
                "models embedding BGE E5 下载 离线 模型 向量 本地 加速 ONNX DirectML 情感 实体"
            }
            Page::Settings => "settings 偏好 主题 颜色 快捷键 线程 引擎 外观 插件 wasm",
        };
        let hotkey = if i < 9 {
            format!("Ctrl + {}", i + 1)
        } else {
            String::new()
        };
        list.push(Entry::new(
            Target::Page(page),
            page,
            "页面",
            page.label(),
            &hotkey,
            aliases,
        ))
    }
    let mut command = |op, page, title: &str, hint: &str, aliases: &str| {
        list.push(Entry::new(
            Target::Action(op),
            page,
            "操作",
            title,
            hint,
            aliases,
        ))
    };
    command(
        Command::Guide,
        s.page,
        "使用指南",
        "F1",
        "搜索帮助 说明 离线 文档 手册 help",
    );
    command(
        Command::Create,
        Page::Projects,
        "新建项目",
        "Ctrl + N",
        "创建 new",
    );
    if let Some(pr) = s.project() {
        command(
            Command::Import,
            Page::Corpus,
            "导入语料",
            "Ctrl + I",
            "文件 Excel TXT CSV JSON XLS XLSX TSV JSONL import",
        );
        command(
            Command::Document,
            Page::Corpus,
            "新建文档",
            "录入正文",
            "文本 document",
        );
        command(
            Command::Inspect,
            Page::Workflow,
            "检查流程",
            "Ctrl + K",
            "输入 预览 编译 检查原生流程",
        );
        if !pr.run_history.is_empty() {
            command(
                Command::Plan,
                Page::History,
                "查看执行计划",
                "最近运行",
                "性能 时间 耗时 运行记录 融合 缓存 plan",
            );
        }
        if pr.run_history.len() > 1 {
            command(
                Command::Compare,
                Page::History,
                "对比运行记录",
                "选择两次运行",
                "差异 对照 compare",
            )
        }
        for key in s.result_choices() {
            let heading = if s.analysis.quick.is_some() {
                "快速统计"
            } else {
                "结果表"
            };
            list.push(Entry::new(
                Target::Result(key.into()),
                Page::Results,
                heading,
                &s.result_title(key),
                "分析结果",
                &format!(
                    "{} {}",
                    key,
                    pr.latest().map_or("", |r| field(
                        &r["execution_plan"]["analysis_outputs"][key],
                        "label"
                    ))
                ),
            ));
        }
        for node in &s.graph.draft.nodes {
            list.push(Entry::new(
                Target::Node(node.node_id.clone()),
                Page::Workflow,
                "流程节点",
                &node.label,
                if node.bypassed() {
                    "已跳过"
                } else {
                    "定位到画布"
                },
                &format!("{} {}", node.node_type, node.node_id),
            ))
        }
        for (kind, c) in &pr.dictionary_set.collections {
            for t in &c.tables {
                list.push(Entry::new(
                    Target::Dictionary(kind.clone(), t.id.clone()),
                    Page::Dictionary,
                    "词表",
                    &t.name,
                    dictionary::dictionary_label(kind),
                    &format!("{kind} {}", c.name),
                ))
            }
        }
    }
    for pr in &s.ws.recent_projects {
        list.push(Entry::new(
            Target::Project(pr.id.clone()),
            Page::Projects,
            "项目",
            &pr.name,
            if s.pid() == pr.id {
                "当前项目"
            } else {
                "打开项目"
            },
            "recent",
        ))
    }
    list
}

fn matches(entries: &[Entry], text: &str) -> Vec<usize> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return (0..entries.len()).collect();
    }
    let words = text.split_whitespace().collect::<Vec<_>>();
    let mut items = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if !words.iter().all(|word| e.needle.contains(word)) {
                return None;
            }
            let score = if e.normalized == text {
                0
            } else if e.normalized.starts_with(&text) {
                1
            } else if e.normalized.contains(&text) {
                2
            } else {
                3
            };
            Some((score, i))
        })
        .collect::<Vec<_>>();
    items.sort_unstable();
    items.into_iter().map(|(_, i)| i).collect()
}
pub struct Finder {
    pub(super) input: Entity<InputState>,
    query: String,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    active: usize,
    scroll: UniformListScrollHandle,
    previous: Option<FocusHandle>,
}

impl Studio {
    pub(super) fn open_finder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ready
            || self.busy.is_some()
            || self.editor.is_some()
            || self.confirm.active()
            || self.find.is_some()
            || self.guide.is_some()
        {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(w, cx).placeholder("查找页面、操作、结果、词表或节点"));
        let entries = index(self);
        let visible = matches(&entries, "");
        let previous = w.focused(cx);
        cx.observe(&input, |s, input, cx| {
            let Some(f) = s.find.as_mut().filter(|f| f.input == input) else {
                return;
            };
            let value = input.read(cx).value();
            if value.as_str() != f.query {
                f.query = value.to_string();
                f.visible = matches(&f.entries, &f.query);
                f.active = 0;
                f.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&input, w, |s, input, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(f) = s.find.as_ref().filter(|f| &f.input == input)
            {
                s.find_pick(f.active, w, cx);
            }
        })
        .detach();
        self.find = Some(Finder {
            query: String::new(),
            input: input.clone(),
            entries,
            visible,
            active: 0,
            scroll: Default::default(),
            previous,
        });
        input.update(cx, |v, cx| v.focus(w, cx));
        cx.notify();
    }
    fn close_finder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let handle = self.find.take().and_then(|f| f.previous);
        w.focus(handle.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }
    pub(super) fn finder_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_mut() else { return };
        let k = e.keystroke.key.as_str();
        let ctrl = e.keystroke.modifiers.control || e.keystroke.modifiers.platform;
        let action = if k == "p" && ctrl {
            Some(SuggestionAction::Dismiss)
        } else if k == "tab" {
            Autocomplete::key(
                if e.keystroke.modifiers.shift {
                    "up"
                } else {
                    "down"
                },
                f.active,
                f.visible.len(),
            )
            .or(Some(SuggestionAction::Highlight(0)))
        } else {
            Autocomplete::key(k, f.active, f.visible.len())
        };
        match action {
            Some(SuggestionAction::Dismiss) => self.close_finder(w, cx),
            Some(SuggestionAction::Highlight(i)) => {
                f.active = i;
                f.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
                cx.notify();
            }
            // The input's own Enter event commits a candidate after IME composition.
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
    }
    fn find_pick(&mut self, at: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self
            .find
            .as_ref()
            .and_then(|f| f.visible.get(at).map(|&i| f.entries[i].target.clone()))
        else {
            return;
        };
        self.find = None;
        w.focus(&self.focus, cx);
        cx.notify();
        match target {
            Target::Page(page) => self.go(page, w, cx),
            Target::Project(id) if id == self.pid() => self.go(Page::Overview, w, cx),
            Target::Project(id) => self.send(Op::OpenProject, json!({"project_id":id}), w, cx),
            Target::Node(id) => {
                self.go(Page::Workflow, w, cx);
                self.graph.center(&id);
            }
            Target::Result(key) => self.choose_result(key, w, cx),
            Target::Dictionary(kind, table) => self.switch_dictionary(kind, table, w, cx),
            Target::Action(action) => match action {
                Command::Guide => self.open_guide(w, cx),
                Command::Create => self.new_project("", w, cx),
                Command::Import => self.pick_corpus(w, cx),
                Command::Document => self.edit_document(None, w, cx),
                Command::Inspect => {
                    self.go(Page::Workflow, w, cx);
                    self.check_graph(true, w, cx);
                }
                Command::Plan => {
                    self.go(Page::History, w, cx);
                    self.history.index = self
                        .project()
                        .map_or(0, |p| p.run_history.len().saturating_sub(1));
                    self.run_tab(5, w, cx);
                }
                Command::Compare => {
                    self.go(Page::History, w, cx);
                    self.compare_form(w, cx)
                }
            },
        }
    }
}
impl Finder {
    pub fn render(&self, w: &Window, p: Palette, cx: &Context<Studio>) -> Div {
        let width = 610f32.min(f32::from(w.viewport_size().width) - 58.);
        let slots =
            (((f32::from(w.viewport_size().height) - 188.) / 46.).floor() as usize).clamp(4, 9);
        let n = self.visible.len();
        let body = if n == 0 {
            col().h(px(184.)).child(blank(
                Icon::TextSearch,
                "没有匹配项",
                "可以试试“词频”“机构”或“导入”。",
                p,
            ))
        } else {
            let list = uniform_list(
                "find-objects",
                n,
                cx.processor(move |s, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|pos| {
                            let f = s.find.as_ref()?;
                            let i = *f.visible.get(pos)?;
                            let item = f.entries.get(i)?;
                            let selected = pos == f.active;
                            let color = match item.page {
                                Page::Dictionary | Page::Corpus => teal(p),
                                Page::Workflow | Page::History => {
                                    if p.dark {
                                        0xb7a4ff
                                    } else {
                                        0x7655c9
                                    }
                                }
                                _ => brand(p),
                            };
                            let label = format!("{}，{}，{}", item.group, item.title, item.hint);
                            Some(
                                row().w_full().h(px(46.)).px(px(10.)).child(
                                    tap(("quick-find", i))
                                        .aria_label(label.clone())
                                        .w_full()
                                        .h(px(43.))
                                        .rounded(px(11.))
                                        .gap(px(10.))
                                        .px(px(11.))
                                        .when(selected, |d| {
                                            d.bg(tint(brand(p), if p.dark { 47 } else { 23 }))
                                        })
                                        .when(!selected, |d| {
                                            d.hover(move |e| e.bg(tint(brand(p), 13)))
                                        })
                                        .child(icon(item.page.glyph(), 17., color))
                                        .child(
                                            text(item.group.clone(), 12., muted(p))
                                                .w(px(56.))
                                                .truncate(),
                                        )
                                        .child(
                                            text(
                                                item.title.clone(),
                                                14.,
                                                if selected { brand(p) } else { ink(p) },
                                            )
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .flex_1()
                                            .min_w_0()
                                            .truncate(),
                                        )
                                        .child(tiny(item.hint.clone(), p).max_w(px(132.)))
                                        .child(div().w(px(17.)).when(selected, |x| {
                                            x.child(icon(Icon::ArrowRight, 15., brand(p)))
                                        }))
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(label.clone()).build(w, cx)
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, w, _| {
                                            w.prevent_default()
                                        })
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            if s.find.as_ref().and_then(|f| f.visible.get(pos))
                                                == Some(&i)
                                            {
                                                s.find_pick(pos, w, cx)
                                            }
                                        })),
                                ),
                            )
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            col()
                .relative()
                .h(px((n.min(slots) as f32) * 46.))
                .child(list)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scroll)),
                )
        };
        let header = row().p(px(15.)).gap(px(9.));
        #[cfg(feature = "capture")]
        let header = header.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("find-header", &bounds, cx)
        });
        let panel = col()
            .id("find-sheet")
            .role(Role::Dialog)
            .aria_label("全局查找")
            .w(px(width))
            .bg(rgb(area(p)))
            .rounded(px(21.))
            .shadow(p.floating_shadow(true))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                header
                    .child(
                        div().flex_1().child(
                            search_field(p, &self.input)
                                .cleanable(false)
                                .aria_label("查找项目与操作")
                                .h(px(40.))
                                .text_size(px(15.)),
                        ),
                    )
                    .child(
                        mini("close-find", Icon::X, "关闭查找  ·  Esc", p)
                            .on_click(cx.listener(|s, _, w, cx| s.close_finder(w, cx))),
                    ),
            )
            .child(body)
            .child(
                row()
                    .px(px(20.))
                    .h(px(46.))
                    .gap(px(12.))
                    .child(tiny(format!("{n} 项"), p))
                    .child(gap())
                    .child(tiny("↑ ↓ 选择      Enter 打开      Esc 关闭", p)),
            );
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .pt(px((f32::from(w.viewport_size().height) * 0.12).min(135.)))
            .bg(tint(0x071629, if p.dark { 136 } else { 72 }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.close_finder(w, cx);
                    cx.stop_propagation()
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Page, Target, matches};
    #[test]
    fn object_search_prioritizes_names_and_combines_words() {
        let row = |group, name, alias| {
            Entry::new(
                Target::Page(Page::Corpus),
                Page::Corpus,
                group,
                name,
                "",
                alias,
            )
        };
        let entries = [
            row("节点", "查看词频", "document"),
            row("结果", "词频统计", "frequency_table"),
            row("页面", "词频", ""),
        ];
        assert_eq!(matches(&entries, "词频"), [2, 1, 0]);
        assert_eq!(matches(&entries, "  结果   词频  "), [1]);
        assert_eq!(matches(&entries, "FrequenCY_"), [1]);
        assert_eq!(matches(&entries, " "), [0, 1, 2]);
        assert!(matches(&entries, "未找到").is_empty());
    }
}
