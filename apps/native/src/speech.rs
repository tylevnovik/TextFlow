//! Only the explanation actually painted this frame can start narration.
//! The UI never waits for a decoder, an archive read or the audio device.
use super::*;
use anyhow::{Context as _, Result, ensure};
use engine::RunControl;
use gpui_liquid_glass::Slider;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
pub(crate) const SPEEDS: [u8; 4] = [90, 100, 120, 135];
use std::cell::RefCell;
#[cfg(target_os = "macos")]
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Playback {
    caption: RefCell<Option<String>>,
    shown: Option<String>,
    project: Option<String>,
    control: Option<RunControl>,
    generation: u64,
    error: Option<String>,
    listening: Option<(Page, String)>,
    volume: Arc<AtomicU8>,
    pub(crate) panel: bool,
    picker: std::cell::OnceCell<FocusHandle>,
    anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
}
impl Playback {
    pub fn describe(&self, title: &str, body: &str) {
        self.caption.replace(Some(format!("{title}。\n{body}")));
    }
    pub(crate) fn picker_focused(&self, w: &Window, cx: &App) -> bool {
        self.panel && self.picker.get().is_some_and(|f| f.contains_focused(w, cx))
    }
    pub fn has_caption(&self) -> bool {
        self.caption.borrow().is_some()
    }
    #[cfg(feature = "capture")]
    pub(crate) fn idle(&self) -> bool {
        self.control.is_none() && self.error.is_none()
    }
    #[cfg(feature = "capture")]
    pub(crate) fn rendered(&self) -> Result<bool> {
        ensure!(self.shown.is_some(), "缺少当前讲解");
        if let Some(error) = &self.error {
            anyhow::bail!("朗读失败。{error}");
        }
        Ok(self.control.is_none())
    }
    pub fn begin_frame(&self) {
        self.caption.take();
    }
    fn stop(&mut self) {
        if let Some(task) = self.control.take() {
            task.request_stop();
        }
        self.generation = self.generation.wrapping_add(1);
        self.listening = None;
        self.error = None;
    }
    fn changed(&mut self, project: Option<String>) -> bool {
        let caption = self.caption.take();
        if self.project == project && self.shown == caption {
            return false;
        }
        self.panel = false;
        self.project = project;
        self.shown = caption;
        self.stop();
        true
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Studio {
    pub(crate) fn sync_speech(&mut self, cx: &mut Context<Self>) {
        if let Some((page, id)) = &self.speech.listening
            && (self.page != *page
                || self
                    .voice_run(*page == Page::History)
                    .is_none_or(|run| run["run_id"] != *id))
        {
            self.speech.stop();
        }
        let project = self.project().map(|pr| pr.id.clone());
        if self.speech.changed(project) && self.prefs.voice.automatic && self.prefs.voice.volume > 0
        {
            self.narrate(cx);
        }
    }
    fn narrate(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.speech.shown.clone() else {
            return;
        };
        let voice = self.prefs.voice.speaker;
        let backend = if voice.legacy() {
            textflow_core::speech::SpeechBackend::Cpu
        } else {
            self.prefs.voice.backend
        };
        let text = if voice.english() {
            text
        } else {
            text.replace("TextFlow Studio", "文本工作台")
                .replace("TextFlow", "文本流")
        };
        let speed = f64::from(self.prefs.voice.speed) / 100.;
        self.play_audio(None, cx, move |control, volume| {
            let mut player = None;
            let res = textflow_core::speech::stream_with_backend(
                text,
                speed,
                voice,
                backend,
                control,
                |wav| {
                    textflow_core::speech::check_wave(wav)?;
                    if verify_mode() {
                        return control.check();
                    }
                    let p = match player.as_mut() {
                        Some(existing) => existing,
                        None => player.insert(Player::open(volume)?),
                    };
                    p.push(wav, control, volume)
                },
            );
            if let Some(p) = player
                && res.is_ok()
            {
                p.finish(control)?;
            }
            res
        });
    }
    pub(crate) fn change_narration(&mut self, once: bool, cx: &mut Context<Self>) {
        let playing = self.speech.control.is_some() && self.speech.listening.is_none();
        self.speech.stop();
        if !once {
            self.prefs.voice.automatic = !self.prefs.voice.automatic;
            self.save_preferences(cx);
        }
        if (once && !playing) || (!once && self.prefs.voice.automatic) {
            if self.prefs.voice.volume > 0 {
                self.narrate(cx);
            } else if once {
                self.speech.panel = true;
            }
        }
        cx.notify();
    }
    pub(crate) fn set_volume(&mut self, value: u8, cx: &mut Context<Self>) {
        let value = value.min(100);
        if self.prefs.voice.volume == value {
            return;
        }
        self.prefs.voice.volume = value;
        self.speech.volume.store(value, Ordering::Relaxed);
        if value == 0 {
            self.speech.stop();
        }
        self.save_preferences(cx);
    }
    fn speech_options(&self) -> &[Value] {
        self.ws
            .definition("save_wav")
            .and_then(|entry| entry.parameter("speech_voice"))
            .map_or(&[], |param| &param.options)
    }
    pub(crate) fn voice_controls(&self, inline: bool, p: Palette, cx: &Context<Self>) -> Div {
        let voice = self.prefs.voice;
        let volume = Slider::new(
            if inline {
                "guide-volume"
            } else {
                "settings-volume"
            },
            format!("播放音量 {}%", voice.volume),
            f32::from(voice.volume) / 100.,
            cx.listener(|s, v: &f32, _, cx| s.set_volume((v * 100.).round() as u8, cx)),
        )
        .width(if inline { 154. } else { 192. })
        .step(0.05);
        use textflow_core::speech::Voice;
        let models = Tabs::labels(
            if inline {
                "guide-voice-model"
            } else {
                "settings-voice-model"
            },
            p,
            [
                ("绿豆", voice.speaker.legacy(), Voice::Lvdou),
                (
                    "Kokoro 1.1",
                    !voice.speaker.legacy() && !voice.speaker.original(),
                    Voice::KokoroFemale,
                ),
                (
                    "Kokoro 1.0",
                    voice.speaker.original(),
                    Voice::parse("kokoro_v1_zf_xiaobei").unwrap(),
                ),
            ],
            false,
            cx.listener(|s, v: &Voice, _, cx| {
                if s.prefs.voice.speaker.legacy() != v.legacy()
                    || s.prefs.voice.speaker.original() != v.original()
                {
                    s.prefs.voice.speaker = *v;
                    s.save_preferences(cx)
                }
            }),
        );
        let speaker = |d: Div| {
            let id = if inline {
                "guide-voice"
            } else {
                "settings-voice"
            };
            let options = self
                .speech_options()
                .iter()
                .filter_map(|item| {
                    let v = Voice::parse(item["value"].as_str()?)?;
                    if v.legacy() || v.original() != voice.speaker.original() {
                        return None;
                    }
                    let label = item["label"].as_str()?.splitn(3, ' ').nth(2)?;
                    Some(Choice::new(label, v == voice.speaker, v))
                })
                .collect();
            let picker = Picker::new(
                id,
                "",
                options,
                cx.listener(|s, v: &Voice, _, cx| {
                    s.prefs.voice.speaker = *v;
                    s.save_preferences(cx)
                }),
            )
            .style(PickerStyle::End)
            .probe(id);
            let picker = if inline {
                picker
            } else {
                picker.track_scroll(&self.scroll)
            };
            d.child(
                row()
                    .justify_between()
                    .child(text("音色", 14., ink(p)))
                    .child(
                        div()
                            .when(inline, |d| {
                                d.track_focus(
                                    self.speech
                                        .picker
                                        .get_or_init(|| cx.focus_handle().tab_stop(false)),
                                )
                            })
                            .child(picker),
                    ),
            )
        };
        let speed = Tabs::labels(
            if inline {
                "guide-speed"
            } else {
                "settings-speed"
            },
            p,
            SPEEDS
                .into_iter()
                .zip(["0.9×", "1×", "1.2×", "1.35×"])
                .map(|(v, label)| (label, v == voice.speed, v)),
            false,
            cx.listener(|s, v: &u8, _, cx| {
                s.prefs.voice.speed = *v;
                s.save_preferences(cx)
            }),
        );
        let automatic = Switch::new(
            if inline {
                "guide-auto"
            } else {
                "settings-auto"
            },
            "自动朗读新讲解",
            voice.automatic,
            cx.listener(|s, _, _, cx| s.change_narration(false, cx)),
        );
        let device = Tabs::labels(
            if inline {
                "guide-voice-backend"
            } else {
                "settings-voice-backend"
            },
            p,
            [
                (
                    "CPU",
                    voice.backend == textflow_core::speech::SpeechBackend::Cpu,
                    textflow_core::speech::SpeechBackend::Cpu,
                ),
                (
                    "Vulkan GPU",
                    voice.backend == textflow_core::speech::SpeechBackend::SpecializedGpu,
                    textflow_core::speech::SpeechBackend::SpecializedGpu,
                ),
            ],
            false,
            cx.listener(|s, b: &textflow_core::speech::SpeechBackend, _, cx| {
                if s.prefs.voice.backend != *b {
                    s.prefs.voice.backend = *b;
                    s.save_preferences(cx)
                }
            }),
        );
        col()
            .gap(px(10.))
            .child(models)
            .when(!voice.speaker.legacy(), speaker)
            .when(!voice.speaker.legacy(), |d| {
                d.child(
                    row()
                        .justify_between()
                        .child(text("计算设备", 14., ink(p)))
                        .child(device),
                )
            })
            .child(
                row()
                    .justify_between()
                    .child(text(format!("音量  {}%", voice.volume), 14., ink(p)))
                    .child(
                        div()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("voice-rail", &_bounds, _cx);
                            })
                            .child(volume),
                    ),
            )
            .child(
                row()
                    .justify_between()
                    .child(text("语速", 14., ink(p)))
                    .child(speed),
            )
            .child(
                row()
                    .justify_between()
                    .child(text("自动朗读新讲解", 14., ink(p)))
                    .child(automatic.accessory()),
            )
    }
    pub(crate) fn narration_tools(&self, p: Palette, cx: &Context<Self>) -> Div {
        let volume = self.prefs.voice.volume;
        let (glyph, label) = if let Some(error) = &self.speech.error {
            (Icon::Info, format!("朗读不可用，点击重试。{error}"))
        } else if self.speech.control.is_some() && self.speech.listening.is_none() {
            (Icon::Pause, "停止朗读".to_owned())
        } else {
            (Icon::Play, "只朗读当前讲解".to_owned())
        };
        let anchor = self.speech.anchor.clone();
        row()
            .flex_shrink_0()
            .relative()
            .on_children_prepainted(move |_bounds, _, _cx| {
                if let Some(bounds) = _bounds.get(1) {
                    anchor.set(*bounds);
                }
                #[cfg(feature = "capture")]
                gpui_liquid_glass::capture::record("speech-buttons", &_bounds, _cx);
            })
            .child(
                mini("speech-play", glyph, label, p)
                    .size(px(25.))
                    .on_click(cx.listener(|s, _, _, cx| s.change_narration(true, cx))),
            )
            .child(
                mini(
                    "speech-options",
                    if volume == 0 {
                        Icon::VolumeX
                    } else {
                        Icon::Volume2
                    },
                    format!("音量 {volume}% · 语速与自动朗读"),
                    p,
                )
                .size(px(25.))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.speech.panel = !s.speech.panel;
                    cx.notify();
                })),
            )
            .when(self.speech.panel, |d| {
                let content = gpui_liquid_glass::surfaces::panel(p)
                    .w(px(318.))
                    .p(px(14.))
                    .gap(px(10.))
                    .occlude()
                    .on_mouse_down_out(cx.listener(|s, e: &MouseDownEvent, w, cx| {
                        if !s.speech.picker_focused(w, cx)
                            && !s.speech.anchor.get().contains(&e.position)
                        {
                            s.speech.panel = false;
                            cx.notify();
                        }
                    }))
                    .child(
                        row()
                            .justify_between()
                            .child(bold("语音与朗读", 15., ink(p)))
                            .child(
                                mini("voice-close", Icon::X, "关闭语音设置", p)
                                    .size(px(24.))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.speech.panel = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(self.voice_controls(true, p, cx))
                    .child(tiny(
                        if volume == 0 {
                            "当前已静音，调高音量后可播放。"
                        } else {
                            "音色与语速从下次播放生效。"
                        },
                        p,
                    ));
                d.child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .attach(self.speech.anchor.get(), Anchor::BottomRight)
                            .offset(point(px(0.), px(6.)))
                            .snap_to_window_with_margin(px(10.))
                            .child(content),
                    )
                    .with_priority(gpui_liquid_glass::gpui::base::POPUP_PRIORITY - 1),
                )
            })
    }
    fn play_audio(
        &mut self,
        run: Option<String>,
        cx: &mut Context<Self>,
        make: impl FnOnce(&RunControl, &AtomicU8) -> Result<()> + Send + 'static,
    ) {
        self.speech.stop();
        let volume = self.speech.volume.clone();
        volume.store(self.prefs.voice.volume, Ordering::Relaxed);
        if self.prefs.voice.volume == 0 {
            if run.is_some() {
                self.notice
                    .error("音量为 0，请到设置的「语音与朗读」调高音量".to_string());
            }
            cx.notify();
            return;
        }
        let serial = self.speech.generation;
        let control = RunControl::watched().with_model_store(self.model_root(), false);
        control.start();
        self.speech.control = Some(control.clone());
        let listen = run.is_some();
        self.speech.listening = run.map(|id| (self.page, id));
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    control.check()?;
                    make(&control, &volume)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if serial != s.speech.generation {
                    return;
                }
                s.speech.control = None;
                s.speech.listening = None;
                if let Err(e) = done {
                    if listen {
                        s.notice.error(format!("试听失败。{e:#}"));
                    } else {
                        s.speech.error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn voice_run(&self, history: bool) -> Option<&Value> {
        let project = self.project()?;
        if history {
            project.run_history.get(self.history.index)
        } else {
            project.latest()
        }
    }
    pub(crate) fn has_voice(&self, history: bool) -> bool {
        self.voice_run(history).is_some_and(|run| {
            rows(&run["artifacts"])
                .iter()
                .any(|a| a["output_format"] == "wav")
        })
    }
    pub(crate) fn voice_results(
        &self,
        history: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (icon, tip) = if self.speech.listening.is_some() {
            (Icon::Pause, "停止试听")
        } else {
            (Icon::Volume2, "语音 · 试听与导出 WAV")
        };
        mini("speech-results", icon, tip, p).on_click(cx.listener(move |s, _, w, cx| {
            if s.speech.listening.is_some() {
                s.speech.stop();
                cx.notify();
                return;
            }
            let Some(run) = s.voice_run(history) else {
                return;
            };
            let mut choices = Vec::new();
            for a in rows(&run["artifacts"])
                .iter()
                .filter(|a| a["output_format"] == "wav")
            {
                for name in rows(&a["output_files"]).iter().filter_map(Value::as_str) {
                    let file = name.split_once("/outputs/").map_or(name, |v| v.1);
                    choices.push((
                        name.to_owned(),
                        format!(
                            "{} · {} · {} · {:.1} 倍",
                            file,
                            s.speech_options()
                                .iter()
                                .find(|v| v["value"] == a["speech"]["voice"])
                                .and_then(|v| v["label"].as_str())
                                .unwrap_or_else(|| a["speech"]["voice"]
                                    .as_str()
                                    .unwrap_or("绿豆 TTS")),
                            field(&a["speech"], "column"),
                            a["speech"]["speed"].as_f64().unwrap_or(1.)
                        ),
                    ));
                }
            }
            let Some((first, _)) = choices.first().cloned() else {
                return;
            };
            let run_id = field(run, "run_id").to_owned();
            let form = Form::new(
                "语音合成结果",
                vec![
                    Item::pick("recording", "音频文件", first, choices),
                    Item::pick(
                        "action",
                        "操作",
                        "listen",
                        vec![
                            ("listen".into(), "试听所选音频".into()),
                            ("copy".into(), "导出本次运行的全部 WAV".into()),
                        ],
                    ),
                    Item::note(
                        "原始音频 · 绿豆 TTS 仅限非商业用途",
                        "只使用本次运行保存的原件。试听时再次点击语音按钮可停止。",
                    ),
                ],
            )
            .commit("确定", move |s, v, w, cx| {
                let run = s.voice_run(history).context("运行已切换")?;
                ensure!(run["run_id"] == run_id, "运行已切换，请重新选择");
                if v["action"] == "copy" {
                    s.send(
                        Op::ExportProject,
                        json!({"scope":"speech","formats":["wav"],"run_id":run_id}),
                        w,
                        cx,
                    );
                } else {
                    let name = field(&v, "recording").to_owned();
                    let root =
                        s.ws.active_summary()
                            .context("找不到当前项目")?
                            .path
                            .clone();
                    let run = run.clone();
                    s.play_audio(Some(run_id.clone()), cx, move |control, volume| {
                        let wav = textflow_core::preview_voice(&root, &run, &name, control)?;
                        control.check()?;
                        play(&wav, control, volume)
                    });
                }
                Ok(())
            });
            s.show(form, w, cx)
        }))
    }
}

fn verify_mode() -> bool {
    #[cfg(feature = "capture")]
    {
        std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--verify"))
    }
    #[cfg(not(feature = "capture"))]
    {
        false
    }
}

fn play(wav: &[u8], control: &RunControl, volume: &AtomicU8) -> Result<()> {
    // The platform player only sees the canonical, bounded PCM layout.
    textflow_core::speech::check_wave(wav)?;
    if verify_mode() {
        // Replays run unattended. Exercise real synthesis without filling the room.
        return control.check();
    }
    output(wav, control, volume)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Player, output};
#[cfg(target_os = "macos")]
struct Player;
#[cfg(target_os = "macos")]
impl Player {
    fn open(_volume: &AtomicU8) -> Result<Self> {
        Ok(Self)
    }
    fn push(&mut self, wav: &[u8], control: &RunControl, volume: &AtomicU8) -> Result<()> {
        output(wav, control, volume)
    }
    fn finish(self, _control: &RunControl) -> Result<()> {
        Ok(())
    }
}
#[cfg(target_os = "macos")]
fn output(wav: &[u8], control: &RunControl, volume: &AtomicU8) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
    file.write_all(wav)?;
    let mut child = std::process::Command::new("/usr/bin/afplay")
        .arg("-v")
        .arg((f32::from(volume.load(Ordering::Relaxed)) / 100.).to_string())
        .arg(file.path())
        .spawn()?;
    while child.try_wait()?.is_none() {
        if control.is_stopping() {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    ensure!(child.wait()?.success(), "无法播放，请检查默认音频设备");
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos")))]
struct Player;
#[cfg(not(any(windows, target_os = "macos")))]
impl Player {
    fn open(_volume: &AtomicU8) -> Result<Self> {
        anyhow::bail!("当前系统不支持本机播放")
    }
    fn push(&mut self, _wav: &[u8], _control: &RunControl, _volume: &AtomicU8) -> Result<()> {
        anyhow::bail!("当前系统不支持本机播放")
    }
    fn finish(self, _control: &RunControl) -> Result<()> {
        Ok(())
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn output(_wav: &[u8], _control: &RunControl, _volume: &AtomicU8) -> Result<()> {
    anyhow::bail!("当前系统不支持本机播放")
}
#[cfg(test)]
mod tests {
    use super::{Playback, RunControl};
    #[test]
    fn redraw_does_not_restart_and_hiding_cancels() {
        let mut state = Playback::default();
        state.describe("导入", "选择文本列");
        assert!(state.changed(None));
        let running = RunControl::watched();
        running.start();
        state.control = Some(running.clone());
        state.describe("导入", "选择文本列");
        assert!(!state.changed(None));
        assert!(!running.is_stopping());
        assert!(state.changed(None));
        assert!(running.is_stopping());
        state.describe("导入", "选择文本列");
        assert!(state.changed(Some("new".into())));
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires an active Windows audio endpoint"]
    fn windows_playback() -> anyhow::Result<()> {
        let control = RunControl::watched();
        control.start();
        let wav = textflow_core::speech::preview("欢迎。".into(), 1., &control)?;
        let volume = super::AtomicU8::new(25);
        super::play(&wav, &control, &volume)?;
        textflow_core::speech::stream(
            "你好。再见。".into(),
            1.2,
            textflow_core::speech::Voice::KokoroFemale,
            &control,
            |frame| super::play(frame, &control, &volume),
        )?;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                volume.store(10, super::Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(120));
                control.request_stop();
            });
            super::play(&wav, &control, &volume)
        })?;
        assert!(control.is_stopping());
        Ok(())
    }
}
