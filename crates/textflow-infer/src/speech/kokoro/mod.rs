//! Native Kokoro 1.0 and 1.1-zh networks (CPU + optional Vulkan GPU vocoder).
mod decoder;
mod encoder;
mod gpu;
mod gpu_spirv;
mod matrix;
mod text;
use anyhow::{Context, Result, ensure};
use matrix::{Mat, Weights};
use std::io::{self, Write};
use text::Lexicon;
use textflow_models::{KOKORO_ID, KOKORO_V1_ID, ModelStore};
use textflow_neural::speech::{MAX_FRAME, MAX_PCM, Request, SpeechBackend, SpeechMeta};

fn pool() -> Result<rayon::ThreadPool> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    Ok(rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?)
}

fn model_id(req: &Request) -> &'static str {
    if req.voice.original() {
        KOKORO_V1_ID
    } else {
        KOKORO_ID
    }
}

pub(super) fn synthesize(req: &Request, emit_meta: bool) -> Result<()> {
    pool()?.install(|| Engine::load(model_id(req), req.backend)?.render(req, emit_meta))
}

// The interactive worker remains private to a single model directory.
// One bounded request at a time. EOF closes it when Studio exits.
pub(super) fn session(emit_meta: bool) -> Result<()> {
    use std::io::Read;
    let pool = pool()?;
    let mut input = io::stdin().lock();
    let mut engine = None;
    loop {
        let mut n = [0; 4];
        if input.read(&mut n[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut n[1..])?;
        let len = u32::from_le_bytes(n) as usize;
        ensure!(
            (1..=textflow_neural::speech::MAX_REQUEST).contains(&len),
            "语音请求长度异常"
        );
        let mut data = vec![0; len];
        input.read_exact(&mut data)?;
        let req: Request = serde_json::from_slice(&data)?;
        ensure!(req.valid() && !req.voice.legacy(), "无效的 Kokoro 语音请求");
        if engine.is_none() {
            engine = Some(pool.install(|| Engine::load(model_id(&req), req.backend))?);
        }
        pool.install(|| engine.as_mut().unwrap().render(&req, emit_meta))?;
    }
}
struct Engine {
    id: &'static str,
    backend: SpeechBackend,
    british: Option<Lexicon>,
    w: Weights,
    gpu: Option<gpu::GpuVocoder>,
    lex: Lexicon,
    styles: Vec<f32>,
}
impl Engine {
    fn load(id: &'static str, backend: SpeechBackend) -> Result<Self> {
        let mut files = ModelStore::new(textflow_models::default_root()?)
            .load_verified(id)
            .with_context(|| format!("请在模型中心校验 {id}"))?;
        let zh_lex = files.remove("lexicon-zh.txt").context("缺少中文词典")?;
        let use_gpu = backend == SpeechBackend::SpecializedGpu;
        let (model_res, lex_res, vk_res) = if use_gpu {
            std::thread::scope(|scope| {
                let vk = std::thread::Builder::new()
                    .spawn_scoped(scope, crate::specialized::gpu::vk::VkContext::create)?;
                let (m, l) = rayon::join(
                    || Weights::read_with_gpu(&files["kokoro.tfk"], true),
                    || Lexicon::from_owned(&files["tokens.txt"], zh_lex),
                );
                let vk = vk
                    .join()
                    .map_err(|_| anyhow::anyhow!("Vulkan 设备初始化线程异常退出"))??;
                Ok::<_, anyhow::Error>((m, l, Some(vk)))
            })?
        } else {
            let (m, l) = rayon::join(
                || Weights::read_with_gpu(&files["kokoro.tfk"], false),
                || Lexicon::from_owned(&files["tokens.txt"], zh_lex),
            );
            (m, l, None)
        };
        let (w, raw_convs) = model_res?;
        let lex =
            lex_res?.with_english(files.remove("lexicon-us-en.tfe").context("缺少英语词典")?)?;
        let gpu = match vk_res {
            Some(ctx) => Some(gpu::GpuVocoder::new(ctx, &w, raw_convs)?),
            None => None,
        };
        // Preserve the original four indices. v1.0 English styles have
        // the same 510 length-dependent rows, split into two 128-vectors.
        let labels = &textflow_models::model(id)?.labels;
        let british = if id == KOKORO_V1_ID {
            Some(
                lex.with_other_english(files.remove("lexicon-gb-en.tfe").context("缺少英式词典")?)?,
            )
        } else {
            None
        };
        let mut styles = matrix::floats(&files["voices.bin"]);
        for label in labels.iter().skip(styles.len() / (510 * 256)) {
            let bytes = files
                .get(&format!("{label}.bin"))
                .context("缺少 Kokoro 英语音色")?;
            ensure!(bytes.len() == 510 * 256 * 4, "Kokoro 音色长度异常");
            styles.extend(matrix::floats(bytes));
        }
        ensure!(
            styles.len() == labels.len() * 510 * 256,
            "Kokoro 音色与模型清单不一致"
        );
        Ok(Self {
            id,
            backend,
            w,
            gpu,
            lex,
            british,
            styles,
        })
    }
    fn meta(&self) -> SpeechMeta {
        if let Some(gpu) = &self.gpu {
            SpeechMeta {
                kernel: gpu.kernel_name().to_owned(),
                precision: gpu.precision_name().to_owned(),
                device: Some(gpu.device_name().to_owned()),
            }
        } else {
            let kernel = textflow_neural::speech::kokoro_kernel();
            SpeechMeta {
                kernel: kernel.to_owned(),
                precision: if textflow_neural::speech::kokoro_vocoder_w8a8(kernel) {
                    "W8-F32+vocoder-W8A8"
                } else {
                    "W8-F32"
                }
                .to_owned(),
                device: None,
            }
        }
    }
    fn render(&mut self, req: &Request, emit_meta: bool) -> Result<()> {
        ensure!(
            self.id == model_id(req),
            "请为另一版 Kokoro 启动独立语音会话"
        );
        ensure!(
            self.backend == req.backend,
            "请为另一计算后端启动独立语音会话"
        );
        let lex = if req.voice.british() {
            self.british.as_ref().context("缺少英式词典")?
        } else {
            &self.lex
        };
        let index = req.voice.kokoro_index().context("无效的 Kokoro 音色")?;
        let tokens = lex.tokenize(&req.text, req.voice.english())?;
        let mut out = io::stdout().lock();
        out.write_all(textflow_models::model(self.id)?.fingerprint().as_bytes())?;
        let mut written = 0;
        for ids in tokens {
            let offset = (index * 510 + ids.len() - 2) * 256;
            let style = Mat {
                v: self.styles[offset..offset + 128].to_vec(),
                c: 128,
            };
            let prosody = Mat {
                v: self.styles[offset + 128..offset + 256].to_vec(),
                c: 128,
            };
            let audio = match self.gpu.as_mut() {
                Some(gpu) => {
                    let (phon, h, lead, tail) = encoder::encode_with_gpu(
                        &self.w,
                        &ids,
                        &prosody,
                        req.speed as f32,
                        Some(gpu),
                    )?;
                    gpu.decode_and_generate(&self.w, &phon, &h, &prosody, &style, lead, tail)?
                }
                None => {
                    let (phon, h, lead, tail) =
                        encoder::encode(&self.w, &ids, &prosody, req.speed as f32)?;
                    let (x, f0) = decoder::decode(&self.w, &phon, &h, &prosody, &style);
                    let crop = |x: &Mat| Mat {
                        v: x.v[lead * 2 * x.c..(x.t() - tail * 2) * x.c].to_vec(),
                        c: x.c,
                    };
                    let x = crop(&x);
                    let f0 = crop(&f0);
                    decoder::generate(&self.w, x, &f0, &style)
                }
            };
            ensure!(audio.iter().all(|v| v.is_finite()), "Kokoro 合成异常");
            let first = audio
                .iter()
                .position(|v| v.abs() > 0.01)
                .context("Kokoro 未生成可听语音")?
                .saturating_sub(960);
            let last = (audio.iter().rposition(|v| v.abs() > 0.01).unwrap_or(first) + 2880)
                .min(audio.len());
            let pcm = super::pcm(&audio[first..last])?;
            written += pcm.len();
            ensure!(
                pcm.len() <= MAX_FRAME && written <= MAX_PCM,
                "语音超过长度上限，请分批合成"
            );
            out.write_all(&(pcm.len() as u32).to_le_bytes())?;
            out.write_all(&pcm)?;
            out.flush()?;
        }
        out.write_all(&0u32.to_le_bytes())?;
        if emit_meta {
            let meta = serde_json::to_vec(&self.meta())?;
            out.write_all(&(meta.len() as u32).to_le_bytes())?;
            out.write_all(&meta)?;
        }
        out.flush()?;
        Ok(())
    }
}
