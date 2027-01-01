//! Same renderer for narration, table sinks and the standalone CLI.
use super::RunControl;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use textflow_files::{Sheet, audio};
use textflow_language::speech::{self, MAX_TEXT, RATE};

pub use textflow_language::speech::Voice;
pub fn parse_voice(name: &str) -> Result<Voice> {
    match name {
        "lvdou" => Ok(Voice::Lvdou),
        "kokoro_female" => Ok(Voice::KokoroFemale),
        "kokoro_male" => Ok(Voice::KokoroMale),
        "kokoro_maple" => Ok(Voice::KokoroMaple),
        "kokoro_sol" => Ok(Voice::KokoroSol),
        _ => anyhow::bail!("未知语音音色，请选择绿豆、Kokoro 中文女声、男声、英语 Maple 或 Sol"),
    }
}
pub fn stream(
    text: String,
    speed: f64,
    voice: Voice,
    control: &RunControl,
    mut play: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    if voice.legacy() {
        return play(&render(
            speech::Request {
                text,
                speed,
                voice,
                narration: true,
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
        },
        control.model_root(),
        || control.check(),
        |frame| {
            control.check()?;
            play(&audio::wave(RATE, frame)?)
        },
    )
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
    save_voice(text, speed, Voice::Lvdou, path, control)
}
pub fn save_voice(
    text: String,
    speed: f64,
    voice: Voice,
    path: &Path,
    control: &RunControl,
) -> Result<Value> {
    let model = speech::model_id(voice);
    let fingerprint = speech::fingerprint_for(voice)?;
    let samples = audio::save(path, RATE, |out| {
        speech::synthesize(
            speech::Request {
                text,
                speed,
                voice,
                narration: false,
            },
            control.model_root(),
            || control.check(),
            |data| Ok(out.write_all(data)?),
        )
    })?;
    let mut receipt = json!({"model":model,"model_sha256":fingerprint,"engine":"lvdou-v1","sample_rate_hz":RATE,"samples":samples,"speed":speed});
    if let Some(index) = voice.kokoro_index() {
        receipt["engine"] = json!("kokoro-tfk1-v1");
        receipt["voice"] = json!(voice);
        let kernel = speech::kokoro_kernel();
        receipt["kernel"] = json!(kernel);
        receipt["precision"] = json!(if kernel == "avx512vnni" {
            "W8-F32+vocoder-W8A8"
        } else {
            "W8-F32"
        });
        receipt["speaker"] = json!(speech::speaker(index)?);
    }
    Ok(receipt)
}

fn configured_voice(config: &Value) -> Result<Voice> {
    match config.get("speech_voice") {
        Some(v) => parse_voice(v.as_str().context("请选择音色")?),
        None => Ok(Voice::Lvdou),
    }
}
pub fn options(config: &Value) -> Result<(&str, f64)> {
    configured_voice(config)?;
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
    let mut receipt = save_voice(text, speed, configured_voice(config)?, path, control)?;
    receipt["table"] = json!(sheet.key);
    receipt["column"] = json!(column);
    receipt["source_rows"] = json!(indices);
    Ok(receipt)
}
