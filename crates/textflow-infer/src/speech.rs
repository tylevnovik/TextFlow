//! Offline Chinese speech. The worker accepts text, never paths or modules.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CString,
    io::{self, Read, Write},
    process::ExitCode,
};
use textflow_models::{ModelStore, SPEECH_ID};
use textflow_neural::speech::*;
use wasmi::{Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder};

mod kokoro;
struct Pronouncer {
    store: Store<StoreLimits>,
    instance: Instance,
    memory: Memory,
}
impl Pronouncer {
    fn new(code: &[u8], model: &[u8]) -> Result<Self> {
        let mut config = wasmi::Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, code)?;
        let mut store = Store::new(
            &engine,
            StoreLimitsBuilder::new().memory_size(32 << 20).build(),
        );
        store.limiter(|limits| limits);
        store.set_fuel(100_000_000)?;
        let instance = wasmi::Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
        let memory = instance
            .get_memory(&store, "memory")
            .context("拼音模块缺少内存")?;
        let mut me = Self {
            store,
            instance,
            memory,
        };
        me.reset("wasm_reset_all")?;
        let ptr = me.upload(model)?;
        let load = instance.get_typed_func::<(i32, i32), i32>(&me.store, "g2p_load")?;
        ensure!(
            load.call(&mut me.store, (ptr, model.len() as i32))? == 1,
            "拼音模型加载失败"
        );
        Ok(me)
    }
    fn reset(&mut self, name: &str) -> Result<()> {
        self.instance
            .get_typed_func::<(), ()>(&self.store, name)?
            .call(&mut self.store, ())?;
        Ok(())
    }
    fn upload(&mut self, data: &[u8]) -> Result<i32> {
        let alloc = self
            .instance
            .get_typed_func::<i32, i32>(&self.store, "wasm_alloc")?;
        let ptr = alloc.call(&mut self.store, data.len() as i32)?;
        ensure!(ptr > 0, "拼音内存不足");
        self.memory.write(&mut self.store, ptr as usize, data)?;
        Ok(ptr)
    }
    fn reading(&mut self, s: &str) -> Result<String> {
        self.store.set_fuel(10_000_000)?;
        self.reset("wasm_reset")?;
        let ptr = self.upload(CString::new(s)?.as_bytes_with_nul())?;
        let len = self
            .instance
            .get_typed_func::<i32, i32>(&self.store, "g2p_convert")?
            .call(&mut self.store, ptr)?;
        ensure!((0..=8192).contains(&len), "拼音结果过长");
        let out = self
            .instance
            .get_typed_func::<(), i32>(&self.store, "g2p_out_ptr")?
            .call(&mut self.store, ())?;
        let mut bytes = vec![0; len as usize];
        self.memory.read(&self.store, out as usize, &mut bytes)?;
        Ok(String::from_utf8(bytes)?)
    }
}

fn sentences(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut line = String::new();
    let mut count = 0;
    for ch in text.chars() {
        line.push(ch);
        count += 1;
        if count >= 72
            || matches!(ch, '\n' | '。' | '？' | '！' | '?' | '!')
            || (count >= 28 && matches!(ch, '，' | '；' | ',' | ';'))
        {
            parts.push(std::mem::take(&mut line));
            count = 0;
        }
    }
    if !line.is_empty() {
        parts.push(line)
    }
    parts
}

#[allow(unsafe_code)]
mod kernel {
    use super::*;
    unsafe extern "C" {
        fn lv_load(data: *const u8, len: i32) -> bool;
        fn lv_say(
            reading: *const std::ffi::c_char,
            speed: f32,
            narration: bool,
            pcm: *mut f32,
            capacity: i32,
        ) -> i32;
    }
    pub(super) struct Voice(Vec<f32>, std::marker::PhantomData<*const ()>);
    impl Voice {
        pub(super) fn load(bytes: &[u8]) -> Result<Self> {
            // SAFETY: Only the SHA-256 verified LVD2 bytes from ModelStore reach
            // this decoder. It copies weights into worker-thread-owned storage.
            ensure!(
                unsafe { lv_load(bytes.as_ptr(), bytes.len().try_into()?) },
                "绿豆语音模型加载失败"
            );
            Ok(Self(Vec::new(), std::marker::PhantomData))
        }
        pub(super) fn render(
            &mut self,
            reading: &str,
            speed: f32,
            narration: bool,
        ) -> Result<&[f32]> {
            let input = CString::new(reading)?;
            self.0.resize(MAX_FRAME / 2, 0.);
            // SAFETY: same worker thread, NUL-terminated bounded reading, validated speed.
            // The kernel checks capacity before copying and retains no caller pointers.
            let n = unsafe {
                lv_say(
                    input.as_ptr(),
                    speed,
                    narration,
                    self.0.as_mut_ptr(),
                    self.0.len() as i32,
                )
            };
            ensure!(
                n > 0 && n as usize <= self.0.len(),
                "语音合成失败，请检查文本"
            );
            Ok(&self.0[..n as usize])
        }
    }
}

// As in the reference player, normalize on voiced frames only.
fn pcm(samples: &[f32]) -> Result<Vec<u8>> {
    let energy = samples
        .as_chunks::<256>()
        .0
        .iter()
        .map(|c| c.iter().map(|x| x * x).sum::<f32>() / 256.);
    let peak = energy.clone().fold(0f32, f32::max);
    let (total, n) = energy
        .filter(|x| *x > peak * 0.01)
        .fold((0., 0), |(s, n), x| (s + x, n + 1));
    let rms = (total / n as f32).sqrt();
    ensure!(rms.is_finite() && rms > 1e-5, "未生成可听语音");
    let gain = 0.17 / rms;
    Ok(samples
        .iter()
        .flat_map(|s| (((s * gain).tanh() * 32767.).round() as i16).to_le_bytes())
        .collect())
}

// The network already includes a phrase boundary. Add only the remaining
// breath, and avoid treating a forced split inside a clause as a full stop.
fn pause_ms(sentence: &str, speed: f64) -> usize {
    let ms = match sentence.chars().last() {
        Some('？' | '?' | '！' | '!') => 155.,
        Some('。' | '\n') => 120.,
        Some('，' | ',' | '；' | ';') => 60.,
        _ => 15.,
    };
    (ms / speed).round() as usize
}

fn synthesize(emit_meta: bool) -> Result<()> {
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_REQUEST + 1) as u64)
        .read_to_end(&mut input)?;
    ensure!(input.len() <= MAX_REQUEST, "语音请求过长");
    let req: Request = serde_json::from_slice(&input)?;
    ensure!(req.valid(), "语音文本或语速无效");
    if !req.voice.legacy() {
        return kokoro::synthesize(&req, emit_meta);
    }
    ensure!(
        req.backend == SpeechBackend::Cpu,
        "绿豆 TTS 仅支持 CPU，Vulkan GPU 加速适用于 Kokoro 1.1 和 Kokoro 1.0"
    );
    let files = ModelStore::new(textflow_models::default_root()?)
        .load_verified(SPEECH_ID)
        .context("请在模型中心安装或校验绿豆 TTS")?;
    let mut g2p = Pronouncer::new(&files["g2p.wasm"], &files["g2p.zg2u"])?;
    let mut voice = kernel::Voice::load(&files["lvdou.lvd"])?;
    let mut out = io::stdout().lock();
    out.write_all(textflow_models::model(SPEECH_ID)?.fingerprint().as_bytes())?;
    let mut written = 0;
    let mut pause = 0;
    for sentence in sentences(&req.text) {
        let reading = g2p.reading(&sentence)?;
        if !reading.bytes().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let audio = pcm(voice.render(&reading, req.speed as f32, req.narration)?)?;
        let gap = RATE as usize * pause / 1000 * 2;
        pause = if req.narration {
            pause_ms(&sentence, req.speed)
        } else {
            180
        };
        written += gap + audio.len();
        ensure!(written <= MAX_PCM, "语音超过 256 MiB，请分批合成");
        if gap > 0 {
            out.write_all(&(gap as u32).to_le_bytes())?;
            out.write_all(&vec![0; gap])?;
        }
        out.write_all(&(audio.len() as u32).to_le_bytes())?;
        out.write_all(&audio)?;
        out.flush()?;
    }
    ensure!(written > 0, "没有可朗读的文字");
    out.write_all(&0u32.to_le_bytes())?;
    if emit_meta {
        let meta = serde_json::to_vec(&SpeechMeta {
            kernel: "lvdou-cpu".to_owned(),
            precision: "F32".to_owned(),
            device: None,
        })?;
        out.write_all(&(meta.len() as u32).to_le_bytes())?;
        out.write_all(&meta)?;
        out.flush()?;
    }
    Ok(())
}
pub(super) fn run(live: bool, emit_meta: bool) -> ExitCode {
    match if live {
        kokoro::session(emit_meta)
    } else {
        synthesize(emit_meta)
    } {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
#[test]
fn chunk_and_mix() {
    assert_eq!(sentences("你好！好的。").len(), 2);
    assert!(pause_ms("举例，", 1.2) < pause_ms("继续。", 1.2));
    assert!(pause_ms("继续。", 1.2) < pause_ms("继续？", 1.2));
    assert!(pause_ms("继续。", 1.2) < pause_ms("继续。", 1.));
    assert_eq!(sentences(&"好".repeat(150)).len(), 3);
    assert!(pcm(&[0.; 256]).is_err());
    assert_eq!(pcm(&[0.1; 256]).unwrap().len(), 512);
}
