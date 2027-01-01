//! Only the explanation actually painted this frame can start narration.
//! The UI never waits for a decoder, an archive read or the audio device.
use super::*;
use anyhow::{Context as _, Result, ensure};
use engine::RunControl;
#[cfg(windows)]
use std::time::Instant;
use std::{cell::RefCell, time::Duration};

#[derive(Default)]
pub(crate) struct Playback {
    caption: RefCell<Option<String>>,
    shown: Option<String>,
    project: Option<String>,
    control: Option<RunControl>,
    generation: u64,
    error: Option<String>,
    listening: Option<(Page, String)>,
}
impl Playback {
    pub fn describe(&self, title: &str, body: &str) {
        self.caption.replace(Some(format!("{title}。\n{body}")));
    }
    pub fn has_caption(&self) -> bool {
        self.caption.borrow().is_some()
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
        if self.speech.changed(project) && !self.prefs.narration_muted {
            self.narrate(cx);
        }
    }
    fn narrate(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.speech.shown.clone() else {
            return;
        };
        // The product name otherwise becomes fourteen isolated letter names.
        let text = text
            .replace("TextFlow Studio", "文本工作台")
            .replace("TextFlow", "文本流");
        self.play_audio(None, cx, move |control| {
            textflow_core::speech::preview(text, 1., control)
        });
    }
    pub(crate) fn change_narration(&mut self, replay: bool, cx: &mut Context<Self>) {
        self.speech.stop();
        if !replay {
            self.prefs.narration_muted = !self.prefs.narration_muted;
            self.save_preferences(cx);
        }
        if replay || !self.prefs.narration_muted {
            self.narrate(cx);
        }
        cx.notify();
    }
    pub(crate) fn narration_tools(&self, p: Palette, cx: &Context<Self>) -> Div {
        let muted = self.prefs.narration_muted;
        let tip = if muted {
            "开启自动朗读"
        } else {
            "关闭自动朗读"
        };
        let (glyph, label) = if let Some(error) = &self.speech.error {
            (Icon::Info, format!("朗读不可用，点击重试。{error}"))
        } else {
            (Icon::RotateCcw, "重播当前讲解".to_owned())
        };
        row()
            .flex_shrink_0()
            .child(
                mini(
                    "speech-toggle",
                    if muted { Icon::VolumeX } else { Icon::Volume2 },
                    tip,
                    p,
                )
                .size(px(25.))
                .on_click(cx.listener(|s, _, _, cx| s.change_narration(false, cx))),
            )
            .child(
                mini("speech-replay", glyph, label, p)
                    .size(px(25.))
                    .on_click(cx.listener(|s, _, _, cx| s.change_narration(true, cx))),
            )
    }
    fn play_audio(
        &mut self,
        run: Option<String>,
        cx: &mut Context<Self>,
        make: impl FnOnce(&RunControl) -> Result<Vec<u8>> + Send + 'static,
    ) {
        self.speech.stop();
        let serial = self.speech.generation;
        let control = RunControl::watched().with_model_store(self.model_root(), false);
        control.start();
        self.speech.control = Some(control.clone());
        let listen = run.is_some();
        self.speech.listening = run.map(|id| (self.page, id));
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    if !listen {
                        std::thread::sleep(Duration::from_millis(125));
                    }
                    control.check()?;
                    let audio = make(&control)?;
                    control.check()?;
                    play(&audio, &control)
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
                            "{} · {} · {:.1} 倍",
                            file,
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
                        "绿豆 TTS · 仅限非商业用途",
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
                    s.play_audio(Some(run_id.clone()), cx, move |control| {
                        textflow_core::preview_voice(&root, &run, &name, control)
                    });
                }
                Ok(())
            });
            s.show(form, w, cx)
        }))
    }
}

fn play(wav: &[u8], control: &RunControl) -> Result<()> {
    // The platform player only sees the canonical, bounded PCM layout.
    textflow_core::speech::check_wave(wav)?;
    #[cfg(feature = "capture")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--verify")) {
        // Replays run unattended. Exercise real synthesis without filling the room.
        return control.check();
    }
    output(wav, control)
}

#[cfg(windows)]
fn output(wav: &[u8], control: &RunControl) -> Result<()> {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // PlaySound has one process-wide channel. A cancelled job must stop and
    // release its buffer before any newer job can claim it.
    static DEVICE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = DEVICE
        .lock()
        .map_err(|_| anyhow::anyhow!("音频通道不可用"))?;
    control.check()?;
    let duration =
        Duration::from_secs_f64((wav.len() - 44) as f64 / 48000.) + Duration::from_millis(180);
    // SAFETY: the validated PCM buffer remains live until PlaySound is stopped.
    let ok = unsafe {
        PlaySoundW(
            wav.as_ptr().cast(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        )
    };
    ensure!(ok != 0, "无法播放，请检查默认音频设备");
    let start = Instant::now();
    while start.elapsed() < duration && !control.is_stopping() {
        std::thread::sleep(Duration::from_millis(15));
    }
    // SAFETY: a null sound pointer stops the asynchronous sound before return.
    unsafe {
        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn output(wav: &[u8], control: &RunControl) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
    file.write_all(wav)?;
    let mut child = std::process::Command::new("/usr/bin/afplay")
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
fn output(_wav: &[u8], _control: &RunControl) -> Result<()> {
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
        super::play(&wav, &control)
    }
}
