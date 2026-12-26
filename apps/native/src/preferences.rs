use super::*;
use serde::{Deserialize, Serialize};
#[derive(Default, Debug, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Preferences {
    pub mode: u8,
    pub surface: u8,
    pub motion: u8,
    pub compact: bool,
    pub nav_width: f32,
    // Older preferences used a reference boolean or numbered engine
    // selector. Preserve only the acknowledgement across unrelated edits.
    #[serde(rename = "execution", skip_serializing)]
    retired_mode: Value,
    #[serde(alias = "reference", skip_serializing_if = "std::ops::Not::not")]
    pending_upgrade: bool,
    pub threads: u8,
}
impl Preferences {
    fn normalize(&mut self) {
        let old = self.retired_mode.take();
        self.pending_upgrade |= matches!(old.as_u64(), Some(2 | 3))
            || matches!(old.as_str(), Some("compatibility" | "reference"));
        if ![0, 1, 2, 4, 8, 16].contains(&self.threads) {
            self.threads = 0;
        }
    }
    pub fn run_warning(&self, workflow: &Workflow) -> Option<&'static str> {
        if !workflow.native_profile() && self.pending_upgrade {
            Some(
                "旧版计算偏好已停用。旧流程将使用本机算法，分词、关键词和聚类结果可能与历史记录不同。可先另存为原生副本。",
            )
        } else if !workflow.native_profile() {
            Some(
                "旧版流程将使用本机算法，分词、关键词和聚类结果可能与历史记录不同。可先在工作流设置里另存为原生副本。",
            )
        } else if self.pending_upgrade {
            Some(
                "旧版计算偏好已停用。现在使用 Rust 本机计算，分词、关键词和聚类结果可能与历史记录不同。",
            )
        } else {
            None
        }
    }
    pub fn acknowledge_upgrade(&mut self) -> bool {
        std::mem::take(&mut self.pending_upgrade)
    }
    pub fn settings(&self) -> Settings {
        Settings {
            mode: match self.mode {
                1 => Mode::Light,
                2 => Mode::Dark,
                _ => Mode::System,
            },
            surface: match self.surface {
                1 => Surface::Solid,
                2 => Surface::Mica,
                _ => Surface::Glass,
            },
            motion: match self.motion {
                1 => Motion::Reduced,
                2 => Motion::Full,
                _ => Motion::System,
            },
        }
    }
}
pub fn load() -> Preferences {
    let mut prefs: Preferences = engine::default_workspace()
        .ok()
        .and_then(|dir| std::fs::read(dir.join("native-preferences.json")).ok())
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or_default();
    prefs.normalize();
    prefs
}
impl Studio {
    pub fn save_preferences(&mut self, cx: &mut Context<Self>) {
        if !self.workspace_dir.is_absolute() {
            self.notice
                .error("无法确定工作区目录，本次设置仅在当前会话生效".to_owned());
            cx.notify();
            return;
        }
        let path = self.workspace_dir.join("native-preferences.json");
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.prefs)
            && let Err(e) = std::fs::write(path, bytes)
        {
            self.notice.error(format!("无法保存设置 · {e}"))
        }
        cx.notify()
    }
    fn configure(&mut self, k: usize, v: u8, w: &mut Window, cx: &mut Context<Self>) {
        match k {
            0 => self.prefs.mode = v,
            1 => self.prefs.surface = v,
            _ => self.prefs.motion = v,
        }
        let next = self.prefs.settings();
        appearance::set_mode(next.mode, w, cx);
        appearance::set_material(next.surface, w, cx);
        appearance::set_motion(next.motion, w, cx);
        self.save_preferences(cx)
    }
    pub fn preferences(&self, p: Palette, cx: &Context<Self>) -> Div {
        let a = appearance::current(cx);
        let mut appearance = paper(p)
            .p(px(20.))
            .gap(px(13.))
            .child(heading("外观与交互", p));
        for (i, (id, label, options, index)) in [
            (
                "themes",
                "主题",
                ["跟随系统", "浅色", "深色"],
                self.prefs.mode,
            ),
            (
                "materials",
                "窗口材质",
                ["流动玻璃", "纯色", "云母"],
                self.prefs.surface,
            ),
            (
                "motion",
                "界面动效",
                ["跟随系统", "减弱", "完整"],
                self.prefs.motion,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            appearance = appearance.child(
                row()
                    .justify_between()
                    .child(text(label, 14., ink(p)))
                    .child(Tabs::labels(
                        id,
                        p,
                        options
                            .into_iter()
                            .enumerate()
                            .map(|(j, name)| (name, j == index as usize, j as u8)),
                        false,
                        cx.listener(move |this, v: &u8, w, cx| this.configure(i, *v, w, cx)),
                    )),
            );
        }
        let info = if a.glass {
            "流动玻璃已启用 · GPUI / Direct3D 11"
        } else if a.mica {
            "云母材质已启用"
        } else if a.reason.is_some() {
            "系统限制了透明效果，正在使用纯色界面"
        } else {
            "纯色界面已启用"
        };
        let has_workflow = self.ws.workflow().is_some();
        let run_hint = if !has_workflow {
            "打开项目后，可为当前工作流选择完整复算或增量运行。"
        } else if self.graph.incremental {
            "当前流程会复用未变化的文档和向量。会话中输入与参数完全相同时，还可复用整批结果。"
        } else {
            "当前流程将从语料重新计算。含文本向量的步骤会重新推理。已保存的历史记录会保留。"
        };
        let thread_text = if std::env::var("TEXTFLOW_THREADS")
            .ok()
            .and_then(|v| v.parse::<u8>().ok())
            .is_some_and(|v| (1..=32).contains(&v))
        {
            format!(
                "当前由 TEXTFLOW_THREADS 指定，上限 {} 个线程。",
                textflow_core::thread_limit()
            )
        } else {
            format!(
                "当前上限 {} 个线程。自动模式最多使用 6 个，小任务按需串行处理。更改后重启应用生效。",
                textflow_core::thread_limit()
            )
        };
        let body =
            col()
                .p(px(24.))
                .gap(px(16.))
                .child(appearance.child(hairline(p)).child(tiny(info, p)))
                .child(
                    paper(p)
                        .p(px(20.))
                        .gap(px(12.))
                        .child(
                            row()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(heading("本机计算", p))
                                .child(gap())
                                .when(has_workflow, |line| {
                                    line.child(Tabs::labels(
                                        "run-mode",
                                        p,
                                        [("完整复算", false), ("增量运行", true)].into_iter().map(
                                            |(name, v)| (name, self.graph.incremental == v, v),
                                        ),
                                        false,
                                        cx.listener(|this, v: &bool, _, cx| {
                                            this.graph.incremental = *v;
                                            cx.notify()
                                        }),
                                    ))
                                }),
                        )
                        .child(text(run_hint, 13., muted(p)).line_height(px(21.)))
                        .when(has_workflow, |body| {
                            body.child(tiny("运行方式仅在本次会话的当前工作流中生效。", p))
                        })
                        .when(self.prefs.pending_upgrade, |body| {
                            body.child(
                                text(
                                    "旧版计算偏好已停用。首次运行前会提示算法变化。",
                                    13.,
                                    p.amber,
                                )
                                .line_height(px(21.)),
                            )
                        })
                        .child(hairline(p))
                        .child(
                            row()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(bold("计算线程", 14., ink(p)))
                                .child(gap())
                                .child(Tabs::labels(
                                    "thread-limit",
                                    p,
                                    [
                                        ("自动", 0),
                                        ("1", 1),
                                        ("2", 2),
                                        ("4", 4),
                                        ("8", 8),
                                        ("16", 16),
                                    ]
                                    .into_iter()
                                    .map(|(s, v)| (s, self.prefs.threads == v, v)),
                                    false,
                                    cx.listener(|this, v: &u8, _, cx| {
                                        this.prefs.threads = *v;
                                        this.save_preferences(cx)
                                    }),
                                )),
                        )
                        .child(text(thread_text, 13., muted(p)).line_height(px(21.))),
                )
                .child(self.plugin_card(p, cx))
                .child(self.model_card(p, cx))
                .child(
                    paper(p)
                        .p(px(20.))
                        .gap(px(12.))
                        .child(heading("本地工作区", p))
                        .child(
                            text(
                                self.workspace_dir.to_string_lossy().into_owned(),
                                13.,
                                muted(p),
                            )
                            .line_height(px(21.)),
                        )
                        .child(
                            row()
                                .gap(px(10.))
                                .child(
                                    button("folder", Icon::FolderOpen, "打开目录", false, cx)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.open_with_system(&this.workspace_dir)
                                        })),
                                )
                                .child(
                                    button("reload", Icon::RefreshCw, "刷新项目", false, cx)
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.send(Op::LoadWorkspace, json!({}), w, cx)
                                        })),
                                ),
                        )
                        .child(tiny(
                            format!(
                                "{} 个可用节点  ·  {} 个项目  ·  本地处理",
                                self.ws.node_definitions.len(),
                                self.ws.recent_projects.len()
                            ),
                            p,
                        ))
                        .children(
                            self.ws
                                .index_warnings
                                .iter()
                                .map(|message| text(message.clone(), 13., p.minus)),
                        )
                        .children(
                            self.ws
                                .plugin_errors
                                .iter()
                                .map(|err| text(string(err), 13., p.minus)),
                        ),
                )
                .child(
                    paper(p)
                        .p(px(20.))
                        .gap(px(12.))
                        .child(heading("键盘快捷键", p))
                        .children(
                            [
                                ("当前页面的使用指南", "F1"),
                                ("切换页面", "Ctrl + 1 … 9"),
                                ("收起或展开侧栏", "Ctrl + B"),
                                ("搜索当前列表", "Ctrl + F"),
                                ("查找页面、结果表、词表或节点", "Ctrl + P"),
                                ("粘贴文件到概览或语料库", "Ctrl + V"),
                                ("从分析结果查语境", "Ctrl + E"),
                                ("复制结果行和列名", "Ctrl + C"),
                                ("复制完整记录为 JSON", "Ctrl + Shift + C"),
                                ("添加语料", "Ctrl + I"),
                                ("检查原生流程", "Ctrl + K"),
                                ("复制分析并调整参数", "Ctrl + D"),
                                ("保存流程", "Ctrl + S"),
                                ("运行流程", "F5"),
                                ("确认编辑", "Ctrl + Enter"),
                            ]
                            .map(|(a, b)| {
                                row()
                                    .justify_between()
                                    .child(text(a, 13., ink(p)))
                                    .child(bold(b, 13., muted(p)))
                            }),
                        ),
                )
                .child(tiny(
                    format!(
                        "TextFlow Studio {}   ·   Rust  /  GPUI Liquid Glass",
                        env!("CARGO_PKG_VERSION")
                    ),
                    p,
                ));
        scroll("settings-content", &self.scroll, body)
    }
}
#[cfg(test)]
mod tests {
    use super::Preferences;
    #[test]
    fn previous_preferences_retain_appearance_and_warn_until_acknowledged() {
        let mut workflow = super::Workflow::default();
        workflow.mark_native().unwrap();
        for field in [
            r#""reference":true"#,
            r#""execution":2"#,
            r#""execution":3"#,
            r#""execution":"reference""#,
        ] {
            let mut prefs: Preferences = serde_json::from_str(&format!(
                r#"{{{field},"mode":2,"threads":4,"compact":true}}"#
            ))
            .unwrap();
            prefs.normalize();
            assert!(prefs.run_warning(&workflow).is_some());
            let combined = prefs.run_warning(&super::Workflow::default()).unwrap();
            assert!(combined.contains("旧版计算偏好") && combined.contains("旧流程"));
            let saved = serde_json::to_value(&prefs).unwrap();
            assert!(saved.get("execution").is_none() && saved.get("reference").is_none());
            let mut reopened: Preferences = serde_json::from_value(saved).unwrap();
            reopened.normalize();
            assert_eq!(
                (reopened.mode, reopened.threads, reopened.compact),
                (2, 4, true)
            );
            assert!(reopened.acknowledge_upgrade());
            assert!(reopened.run_warning(&workflow).is_none());
            assert!(!reopened.acknowledge_upgrade());
            assert!(
                serde_json::to_value(reopened)
                    .unwrap()
                    .get("pending_upgrade")
                    .is_none()
            );
        }
    }

    #[test]
    fn unmarked_workflows_always_explain_the_change_of_algorithms() {
        let mut flow = super::Workflow::default();
        for mode in [0, 1] {
            let mut prefs: Preferences =
                serde_json::from_value(serde_json::json!({"execution":mode,"threads":97})).unwrap();
            prefs.normalize();
            assert_eq!(prefs.threads, 0);
            assert!(prefs.run_warning(&flow).is_some());
            assert!(!prefs.acknowledge_upgrade());
        }
        flow.mark_native().unwrap();
        assert!(Preferences::default().run_warning(&flow).is_none());
    }
}
