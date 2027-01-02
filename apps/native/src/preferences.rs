use super::*;
use gpui_liquid_glass::Form as GlassForm;
use serde::{Deserialize, Serialize};
use textflow_core::semantic::{Backend, backend_label};

/// Keep a retired choice across unrelated saves. Only an explicit selection
/// in Settings can make it a default for newly created inference nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value")]
pub enum BackendPreference {
    #[serde(rename = "directml")]
    Retired,
    #[serde(untagged)]
    Selected(Backend),
}
impl Default for BackendPreference {
    fn default() -> Self {
        Self::Selected(Backend::default())
    }
}
impl From<Value> for BackendPreference {
    fn from(value: Value) -> Self {
        let name = value.as_str().unwrap_or_default();
        if Backend::is_retired(name) {
            return Self::Retired;
        }
        // A future preference must not invalidate unrelated settings.
        Self::Selected(Backend::parse(name).unwrap_or_default())
    }
}
impl BackendPreference {
    pub fn name(self) -> &'static str {
        match self {
            Self::Retired => "directml",
            Self::Selected(value) => value.name(),
        }
    }
    pub fn selected(self) -> anyhow::Result<Backend> {
        match self {
            Self::Retired => anyhow::bail!(
                "默认引擎 DirectML 已退役。请先到「设置 → 本机计算 → 推理引擎」选择 Vulkan GPU、RTen CPU 或其他可用引擎。"
            ),
            Self::Selected(value) => Ok(value),
        }
    }
}

pub(crate) fn backend_note(engine: Backend) -> &'static str {
    match engine {
        Backend::Rten => "RTen CPU 可直接使用，无需加速包。",
        Backend::RtenParallel => "在 CPU 上并行处理多个批次，适合较多文档。",
        Backend::Specialized => "专用 CPU 引擎仍在实验阶段，建议先用少量文档对比。",
        Backend::SpecializedQ8 => "Q8 会额外量化部分模型，可能改变排序或分类结果。",
        Backend::SpecializedGpu => "Vulkan 需 Windows x64 和兼容驱动，结果可能与 CPU 不同。",
        Backend::Ort => "请在模型中心安装独立的 ONNX Runtime CPU 包（ort-cpu-x64）。",
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(default)]
pub struct VoicePreferences {
    pub automatic: bool,
    pub speaker: textflow_core::speech::Voice,
    pub volume: u8,
    pub speed: u8,
    #[serde(
        default,
        skip_serializing_if = "textflow_core::speech::SpeechBackend::is_default"
    )]
    pub backend: textflow_core::speech::SpeechBackend,
}
impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            automatic: false,
            speaker: textflow_core::speech::Voice::KokoroFemale,
            volume: 25,
            speed: 120,
            backend: textflow_core::speech::SpeechBackend::Cpu,
        }
    }
}

#[derive(Default, Debug, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Preferences {
    pub mode: u8,
    pub surface: u8,
    pub motion: u8,
    pub compact: bool,
    pub nav_width: f32,
    pub welcome_seen: bool,
    // The old narration_muted=false was saved even if the user never
    // touched the switch. Only an explicit opt-in to this preference counts.
    pub voice: VoicePreferences,
    /// This preference never goes in a project. Only stable interface IDs
    /// are recorded, without field values, project IDs or imported text.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub introductions: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manual_introductions: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub orb_hidden: bool,
    /// Logical position within the draggable area, independent of window size and DPI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orb_position: Option<[f32; 2]>,
    #[serde(
        default,
        deserialize_with = "coach::read_histories",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub lessons: std::collections::BTreeMap<String, coach::CourseHistory>,
    /// Warm-ups are ordinary blank projects. Rebuild the next instruction
    /// from the live data without persisting any text or temporary statistics.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub short_lessons: std::collections::BTreeSet<String>,
    // Older preferences used a reference boolean or numbered engine
    // selector. Preserve only the acknowledgement across unrelated edits.
    #[serde(rename = "execution", skip_serializing)]
    retired_mode: Value,
    #[serde(alias = "reference", skip_serializing_if = "std::ops::Not::not")]
    pending_upgrade: bool,
    pub inference_backend: BackendPreference,
    pub threads: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve_mib: Option<u64>,
}
impl Preferences {
    fn save(&self, directory: &std::path::Path) -> anyhow::Result<()> {
        anyhow::ensure!(directory.is_absolute(), "无法确定工作区目录");
        let path = directory.join("native-preferences.json");
        // A lesson saves after every successful step. Never truncate the last
        // usable preferences when the new snapshot cannot be written.
        let mut next = tempfile::NamedTempFile::new_in(directory)?;
        std::io::Write::write_all(next.as_file_mut(), &serde_json::to_vec_pretty(self)?)?;
        next.persist(path)?;
        Ok(())
    }

    fn normalize(&mut self) {
        let default_voice = VoicePreferences::default();
        if self.voice.volume > 100 {
            self.voice.volume = default_voice.volume;
        }
        if !super::speech::SPEEDS.contains(&self.voice.speed) {
            self.voice.speed = default_voice.speed;
        }
        let old = self.retired_mode.take();
        self.pending_upgrade |= matches!(old.as_u64(), Some(2 | 3))
            || matches!(old.as_str(), Some("compatibility" | "reference"));
        if ![0, 1, 2, 4, 6, 8, 12, 16, 32].contains(&self.threads) {
            self.threads = 0;
        }
        self.reserve_mib = self
            .reserve_mib
            .filter(|&v| v > 0 && v.checked_mul(1 << 20).is_some());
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
        if let Err(e) = self.prefs.save(&self.workspace_dir) {
            let message = format!("无法保存设置，更改仅在当前会话生效。{e}");
            if let Some(panel) = &mut self.monitor.panel {
                panel.error = Some(message);
            } else {
                self.notice.error(message);
            }
        }
        cx.notify()
    }
    pub(crate) fn configure(&mut self, k: usize, v: u8, w: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn set_inference_backend(&mut self, value: Backend, cx: &mut Context<Self>) {
        self.prefs.inference_backend = BackendPreference::Selected(value);
        self.save_preferences(cx);
    }

    pub fn preferences(&self, p: Palette, cx: &Context<Self>) -> Div {
        let a = appearance::current(cx);
        let form = GlassForm::new(p);
        let mut appearance = form.card().gap(px(13.)).child(form.section("外观与交互"));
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
            let choice = form
                .actions()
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
                ));
            appearance = appearance.child(self.setting_control(id, choice, p));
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
            "按内容核对文档、向量和中间表。改图表或导出格式时可沿用本次会话的分析。运行详情会列出来源。"
        } else {
            "当前流程将从语料重新计算。含文本向量的步骤会重新推理。已保存的历史记录会保留。"
        };
        let thread_override = std::env::var("TEXTFLOW_THREADS")
            .ok()
            .and_then(|v| v.parse::<u8>().ok())
            .is_some_and(|v| (1..=32).contains(&v));
        let thread_text = if thread_override {
            format!(
                "当前由 TEXTFLOW_THREADS 指定，上限 {} 个线程。这里的选择会保存，取消该环境变量并重启后生效。",
                textflow_core::thread_limit()
            )
        } else {
            format!(
                "当前上限 {} 个线程。自动模式按可用处理器数选择，最多 16 个。小任务按需串行。更改后重启应用生效。",
                textflow_core::thread_limit()
            )
        };
        let run_line = form
            .actions()
            .justify_between()
            .child(form.section("本机计算"))
            .when(has_workflow, |line| {
                line.child(Tabs::labels(
                    "run-mode",
                    p,
                    [("完整复算", false), ("增量运行", true)]
                        .into_iter()
                        .map(|(name, v)| (name, self.graph.incremental == v, v)),
                    false,
                    cx.listener(|this, v: &bool, _, cx| {
                        this.graph.incremental = *v;
                        cx.notify()
                    }),
                ))
            });
        let engine = self.prefs.inference_backend.selected();
        let picker = Picker::new(
            "inference-backend",
            "",
            Backend::ALL
                .into_iter()
                .map(|v| {
                    Choice::new(
                        backend_label(v.name()),
                        engine.as_ref().is_ok_and(|e| *e == v),
                        v,
                    )
                })
                .collect(),
            cx.listener(|s, value: &Backend, _, cx| s.set_inference_backend(*value, cx)),
        )
        .style(PickerStyle::End)
        .probe("inference-backend")
        .track_scroll(&self.scroll);
        let engine_line = form
            .actions()
            .justify_between()
            .child(bold("推理引擎", 14., ink(p)))
            .child(picker);
        let threads = Tabs::labels(
            "thread-limit",
            p,
            [
                ("自动", 0),
                ("1", 1),
                ("2", 2),
                ("4", 4),
                ("6", 6),
                ("8", 8),
                ("12", 12),
                ("16", 16),
                ("32", 32),
            ]
            .into_iter()
            .map(|(s, v)| (s, self.prefs.threads == v, v)),
            false,
            cx.listener(|this, v: &u8, _, cx| {
                this.prefs.threads = *v;
                this.save_preferences(cx)
            }),
        );
        let thread_line = form
            .actions()
            .justify_between()
            .child(bold("计算线程", 14., ink(p)))
            .child(threads);
        let monitor = link("settings-monitor", "资源监控与预留设置", p)
            .on_click(cx.listener(|s, _, w, cx| s.open_monitor(w, cx)));
        let run_controls = if has_workflow {
            form.stack()
                .child(self.setting_control("run-mode", run_line, p))
                .child(form.hint(run_hint))
                .child(form.hint("运行方式仅在本次会话的当前工作流中生效。"))
        } else {
            form.stack().child(run_line).child(self.setting_control(
                "run-mode",
                form.hint(run_hint),
                p,
            ))
        };
        let compute = form
            .card()
            .gap(px(12.))
            .child(run_controls)
            .when(self.prefs.pending_upgrade, |body| {
                body.child(form.callout("旧版计算偏好已停用。首次运行前会提示算法变化。", p.amber))
            })
            .child(hairline(p))
            .child(self.setting_control("inference-backend", engine_line, p))
            .child(form.hint("仅设置新建语义方案和模型节点的默认推理引擎。已有流程请在画布上双击模型节点修改。复用向量时沿用原节点设置。"))
            .child(form.hint(format!("{}清洗、分词和统计的优化自动生效。", engine.map_or_else(|e| e.to_string(), |e| backend_note(e).to_owned()))))
            .child(hairline(p))
            .child(self.setting_control("thread-limit", thread_line, p))
            .child(form.hint(thread_text))
            .child(hairline(p))
            .child(
                form.actions()
                    .gap(px(8.))
                    .child(bold("系统预留内存", 14., ink(p)))
                    .child(tiny(self.reserve_label(), p))
                    .child(gap())
                    .child(self.setting_control("settings-monitor", monitor, p)),
            )
            .child(form.hint(
                "预留之外的可用内存都可用于计算。优先保持当前并行度，内存不足时再减少线程。",
            ));
        let folder = button("folder", Icon::FolderOpen, "打开目录", false, cx)
            .on_click(cx.listener(|this, _, _, cx| cx.open_with_system(&this.workspace_dir)));
        let reload = button("reload", Icon::RefreshCw, "刷新项目", false, cx)
            .on_click(cx.listener(|this, _, w, cx| this.send(Op::LoadWorkspace, json!({}), w, cx)));
        let body = form
            .stack()
            .p(px(if self.compact { 14. } else { 24. }))
            .gap(px(16.))
            .child(appearance.child(hairline(p)).child(form.hint(info)))
            .child(compute)
            .child(
                form.card()
                    .gap(px(12.))
                    .child(form.section("语音与朗读"))
                    .child(self.voice_controls(false, p, cx))
                    .child(form.hint(
                        "音量只影响本机朗读和试听。引导语速从下一段生效，不改变节点导出的 WAV。",
                    )),
            )
            .child(self.plugin_card(p, cx))
            .child(self.model_card(p, cx))
            .child(
                form.card()
                    .gap(px(12.))
                    .child(form.section("本地工作区"))
                    .child(
                        text(
                            self.workspace_dir.to_string_lossy().into_owned(),
                            13.,
                            muted(p),
                        )
                        .line_height(px(21.)),
                    )
                    .child(
                        form.actions()
                            .gap(px(10.))
                            .child(self.setting_control("folder", folder, p))
                            .child(self.setting_control("reload", reload, p)),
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
                form.card()
                    .gap(px(12.))
                    .child(self.setting_control("shortcuts", form.section("键盘快捷键"), p))
                    .children(
                        [
                            ("当前页面的使用指南", "F1"),
                            ("操作精灵与分步练习，编辑时定位字段", "F2"),
                            ("切换页面", "Ctrl + 1 … 9"),
                            ("收起或展开侧栏", "Ctrl + B"),
                            ("资源监控与预留设置", "Ctrl + Shift + M"),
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
    use super::{Backend, Preferences};

    #[test]
    fn voice_is_explicitly_opt_in_across_upgrades() {
        for source in [
            r#"{}"#,
            r#"{"narration_muted":false}"#,
            r#"{"narration_muted":true}"#,
        ] {
            let voice = serde_json::from_str::<Preferences>(source).unwrap().voice;
            assert!(!voice.automatic);
            assert_eq!(voice.speaker, textflow_core::speech::Voice::KokoroFemale);
            assert_eq!((voice.volume, voice.speed), (25, 120));
        }
        let mut prefs: Preferences = serde_json::from_str(
            r#"{"voice":{"volume":0,"automatic":true,"speed":135},"welcome_seen":true}"#,
        )
        .unwrap();
        prefs.normalize();
        let loaded: Preferences =
            serde_json::from_value(serde_json::to_value(&prefs).unwrap()).unwrap();
        assert!(loaded.voice.automatic && loaded.welcome_seen);
        assert_eq!((loaded.voice.volume, loaded.voice.speed), (0, 135));
        prefs.voice.volume = 255;
        prefs.voice.speed = 0;
        prefs.normalize();
        assert_eq!((prefs.voice.volume, prefs.voice.speed), (25, 120));
    }

    #[test]
    fn engine_preferences_use_stable_ids_and_ignore_unknown_values_locally() {
        assert_eq!(
            Preferences::default().inference_backend.selected().unwrap(),
            Backend::Rten
        );
        for engine in Backend::ALL {
            let prefs = Preferences {
                inference_backend: super::BackendPreference::Selected(engine),
                ..Default::default()
            };
            let saved = serde_json::to_value(&prefs).unwrap();
            assert_eq!(saved["inference_backend"], engine.name());
            let restored: Preferences = serde_json::from_value(saved).unwrap();
            assert_eq!(restored.inference_backend.selected().unwrap(), engine);
        }
        let default_voice = serde_json::to_value(super::VoicePreferences::default()).unwrap();
        assert!(default_voice.get("backend").is_none());
        let gpu_voice = super::VoicePreferences {
            backend: textflow_core::speech::SpeechBackend::SpecializedGpu,
            ..Default::default()
        };
        let saved_gpu = serde_json::to_value(gpu_voice).unwrap();
        assert_eq!(saved_gpu["backend"], "specialized_gpu");
        let restored_gpu: super::VoicePreferences = serde_json::from_value(saved_gpu).unwrap();
        assert_eq!(
            restored_gpu.backend,
            textflow_core::speech::SpeechBackend::SpecializedGpu
        );
        for raw in [
            r#"{"threads":6}"#,
            r#"{"threads":6,"inference_backend":"future"}"#,
            r#"{"threads":6,"inference_backend":17}"#,
        ] {
            let prefs: Preferences = serde_json::from_str(raw).unwrap();
            assert_eq!(prefs.inference_backend.selected().unwrap(), Backend::Rten);
            assert_eq!(prefs.threads, 6);
        }
    }
    #[test]
    fn retired_preference_blocks_new_defaults_until_reselected() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"threads":6,"inference_backend":"directml"}"#).unwrap();
        assert_eq!(prefs.threads, 6);
        assert!(
            prefs
                .inference_backend
                .selected()
                .unwrap_err()
                .to_string()
                .contains("设置")
        );
        assert_eq!(
            serde_json::to_value(&prefs).unwrap()["inference_backend"],
            "directml"
        );
    }
    #[test]
    fn example_progress_requires_explicit_track_and_workflow() -> anyhow::Result<()> {
        let prefs: Preferences = serde_json::from_value(serde_json::json!({
            "lessons": {
                "missing-track":{"tracks":[{"course":0,"index":0,"workflow":"w"}]},
                "missing-workflow":{"tracks":[{"track":"Example","course":1,"index":2}]},
                "empty-workflow":{"tracks":[{"track":"Example","index":3,"workflow":" "}]},
                "current":{"tracks":[{"track":"Example","course":0,"index":0,"workflow":"w"}]}
            }
        }))?;
        assert_eq!(prefs.lessons.len(), 1);
        assert!(prefs.lessons.contains_key("current"));
        Ok(())
    }

    #[test]
    fn unreadable_lessons_do_not_destroy_other_progress_or_settings() -> anyhow::Result<()> {
        let original = serde_json::json!({
            "mode":2,"threads":6,"welcome_seen":true,
            "lessons":{"one":{"tracks":[{"track":"Personal","index":3},{"track":{"Workshop":"Unknown"}}]},
                "other":{"tracks":[{"index":490},{"course":6,"index":2}]},"bad":false}
        });
        let mut prefs: Preferences = serde_json::from_value(original)?;
        assert_eq!(prefs.lessons.len(), 1);
        assert!(prefs.lessons["one"].caption().unwrap().contains("4 / 14"));
        let tmp = tempfile::tempdir()?;
        prefs.save(tmp.path())?;
        prefs.threads = 12;
        prefs.save(tmp.path())?;
        let restored: Preferences =
            serde_json::from_slice(&std::fs::read(tmp.path().join("native-preferences.json"))?)?;
        assert_eq!(
            (restored.mode, restored.threads, restored.welcome_seen),
            (2, 12, true)
        );
        assert_eq!(restored.lessons.len(), 1);
        assert_eq!(std::fs::read_dir(tmp.path())?.count(), 1);
        Ok(())
    }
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
