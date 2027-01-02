//! Same renderer for narration, table sinks and the standalone CLI.
use super::RunControl;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use textflow_files::{Sheet, audio};
use textflow_language::speech::{self, MAX_TEXT, RATE};

pub use textflow_language::speech::{SpeechBackend, Voice};
pub fn parse_voice(name: &str) -> Result<Voice> {
    Voice::parse(name).context("未知语音音色，请从绿豆、Kokoro 1.1 或 Kokoro 1.0 中选择")
}
pub fn parse_backend(name: &str) -> Result<SpeechBackend> {
    SpeechBackend::parse(name).context("未知语音计算设备，可选 cpu 或 specialized_gpu")
}
pub fn stream(
    text: String,
    speed: f64,
    voice: Voice,
    control: &RunControl,
    play: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    stream_with_backend(text, speed, voice, SpeechBackend::Cpu, control, play)
}
pub fn stream_with_backend(
    text: String,
    speed: f64,
    voice: Voice,
    backend: SpeechBackend,
    control: &RunControl,
    mut play: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    ensure!(
        !(voice.legacy() && backend == SpeechBackend::SpecializedGpu),
        "绿豆 TTS 仅支持 CPU，Vulkan GPU 加速适用于 Kokoro 1.1 和 Kokoro 1.0"
    );
    if voice.legacy() {
        return play(&render(
            speech::Request {
                text,
                speed,
                voice,
                narration: true,
                backend: SpeechBackend::Cpu,
            },
            control,
        )?);
    }
    speech::synthesize(
        speech::Request {
            text,
            speed,
            voice,
            narration: true,
            backend,
        },
        control.model_root(),
        || control.check(),
        |frame| {
            control.check()?;
            play(&audio::wave(RATE, frame)?)
        },
    )?;
    Ok(())
}
pub fn check_wave(wav: &[u8]) -> Result<()> {
    ensure!(wav.len() <= speech::MAX_PCM + 44, "音频超过播放上限");
    audio::check_wave(RATE, wav)
}
pub fn preview(text: String, speed: f64, control: &RunControl) -> Result<Vec<u8>> {
    render(
        speech::Request {
            text,
            speed,
            voice: Voice::Lvdou,
            narration: false,
            backend: SpeechBackend::Cpu,
        },
        control,
    )
}

/// Guide playback only. Never changes archived audio or CLI output.
pub fn narrate(text: String, speed: f64, control: &RunControl) -> Result<Vec<u8>> {
    render(
        speech::Request {
            text,
            speed,
            voice: Voice::Lvdou,
            narration: true,
            backend: SpeechBackend::Cpu,
        },
        control,
    )
}

fn render(request: speech::Request, control: &RunControl) -> Result<Vec<u8>> {
    let mut samples = Vec::new();
    speech::synthesize(
        request,
        control.model_root(),
        || control.check(),
        |frame| {
            ensure!(
                samples.len() + frame.len() <= 16 << 20,
                "试听内容过长，请缩短文本"
            );
            samples.extend_from_slice(frame);
            Ok(())
        },
    )?;
    audio::wave(RATE, &samples)
}

pub fn save(text: String, speed: f64, path: &Path, control: &RunControl) -> Result<Value> {
    save_voice_with_backend(text, speed, Voice::Lvdou, SpeechBackend::Cpu, path, control)
}
pub fn save_voice(
    text: String,
    speed: f64,
    voice: Voice,
    path: &Path,
    control: &RunControl,
) -> Result<Value> {
    save_voice_with_backend(text, speed, voice, SpeechBackend::Cpu, path, control)
}
pub fn save_voice_with_backend(
    text: String,
    speed: f64,
    voice: Voice,
    backend: SpeechBackend,
    path: &Path,
    control: &RunControl,
) -> Result<Value> {
    ensure!(
        !(voice.legacy() && backend == SpeechBackend::SpecializedGpu),
        "绿豆 TTS 仅支持 CPU，Vulkan GPU 加速适用于 Kokoro 1.1 和 Kokoro 1.0"
    );
    let model = speech::model_id(voice);
    let fingerprint = speech::fingerprint_for(voice)?;
    let mut meta = speech::SpeechMeta::default();
    let samples = audio::save(path, RATE, |out| {
        meta = speech::synthesize(
            speech::Request {
                text,
                speed,
                voice,
                narration: false,
                backend,
            },
            control.model_root(),
            || control.check(),
            |data| Ok(out.write_all(data)?),
        )?;
        Ok(())
    })?;
    let mut receipt = json!({"model":model,"model_sha256":fingerprint,"engine":"lvdou-v1","sample_rate_hz":RATE,"samples":samples,"speed":speed});
    if !voice.legacy() {
        receipt["engine"] = json!("kokoro-tfk1-v1");
        receipt["voice"] = json!(voice);
        let kernel = if meta.kernel.is_empty() {
            speech::kokoro_kernel().to_owned()
        } else {
            meta.kernel
        };
        let precision = if meta.precision.is_empty() {
            if speech::kokoro_vocoder_w8a8(&kernel) {
                "W8-F32+vocoder-W8A8"
            } else {
                "W8-F32"
            }
            .to_owned()
        } else {
            meta.precision
        };
        receipt["kernel"] = json!(kernel);
        receipt["precision"] = json!(precision);
        if backend == SpeechBackend::SpecializedGpu {
            receipt["backend"] = json!(backend.name());
            if let Some(device) = meta.device {
                receipt["device"] = json!(device);
            }
        }
        receipt["speaker"] = json!(speech::speaker(voice)?);
    }
    Ok(receipt)
}

fn configured_voice(config: &Value) -> Result<Voice> {
    match config.get("speech_voice") {
        Some(v) => parse_voice(v.as_str().context("请选择音色")?),
        None => Ok(Voice::Lvdou),
    }
}
fn configured_backend(config: &Value) -> Result<SpeechBackend> {
    match config.get("speech_backend") {
        Some(v) => parse_backend(v.as_str().context("请选择计算设备")?),
        None => Ok(SpeechBackend::Cpu),
    }
}
pub fn options(config: &Value) -> Result<(&str, f64)> {
    let voice = configured_voice(config)?;
    let backend = configured_backend(config)?;
    ensure!(
        !(voice.legacy() && backend == SpeechBackend::SpecializedGpu),
        "绿豆 TTS 仅支持 CPU，Vulkan GPU 加速适用于 Kokoro 1.1 和 Kokoro 1.0"
    );
    let column = config["speech_column"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("请选择要朗读的文本列")?;
    let speed = config
        .get("speech_speed")
        .map_or(Some(1.), Value::as_f64)
        .context("请填写语速倍数")?;
    ensure!((0.5..=2.).contains(&speed), "语速应为 0.5 至 2 倍");
    Ok((column, speed))
}

pub fn export(
    sheet: &Sheet<'_>,
    config: &Value,
    path: &Path,
    control: &RunControl,
) -> Result<Value> {
    let (column, speed) = options(config)?;
    ensure!(
        sheet.fields.iter().any(|f| f == column),
        "上游表没有「{column}」列"
    );
    let mut text = String::new();
    let mut indices = Vec::new();
    for i in 0..sheet.count {
        control.check()?;
        let row = sheet.row(i)?;
        let cell = &row[column];
        let value = match cell {
            Value::Null => continue,
            Value::String(v) => v.trim(),
            _ => anyhow::bail!("「{column}」第 {} 行不是文本，请先转换为文本列", i + 1),
        };
        if value.is_empty() {
            continue;
        }
        ensure!(
            text.len() + value.len() + usize::from(!text.is_empty()) <= MAX_TEXT,
            "语音输入超过 64 KiB，请分批处理"
        );
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(value);
        indices.push(i + 1);
    }
    ensure!(!text.is_empty(), "「{column}」列没有可朗读的内容");
    let mut receipt = save_voice_with_backend(
        text,
        speed,
        configured_voice(config)?,
        configured_backend(config)?,
        path,
        control,
    )?;
    receipt["table"] = json!(sheet.key);
    receipt["column"] = json!(column);
    receipt["source_rows"] = json!(indices);
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_backend_options_reject_lvdou_gpu() {
        let ok_cpu =
            json!({"speech_column": "text", "speech_voice": "lvdou", "speech_backend": "cpu"});
        assert!(options(&ok_cpu).is_ok());
        let ok_default = json!({"speech_column": "text", "speech_voice": "kokoro_female"});
        assert!(options(&ok_default).is_ok());
        let ok_gpu = json!({"speech_column": "text", "speech_voice": "kokoro_female", "speech_backend": "specialized_gpu"});
        assert!(options(&ok_gpu).is_ok());
        let bad_lvdou_gpu = json!({"speech_column": "text", "speech_voice": "lvdou", "speech_backend": "specialized_gpu"});
        assert!(options(&bad_lvdou_gpu).is_err());
        let bad_default_lvdou_gpu =
            json!({"speech_column": "text", "speech_backend": "specialized_gpu"});
        assert!(options(&bad_default_lvdou_gpu).is_err());
        let bad_name = json!({"speech_column": "text", "speech_voice": "kokoro_female", "speech_backend": "cuda"});
        assert!(options(&bad_name).is_err());
    }
}
