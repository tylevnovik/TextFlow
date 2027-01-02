//! Native CPU implementation of the pinned Kokoro 1.0 and 1.1-zh networks.
mod decoder;
mod encoder;
mod matrix;
mod text;
use anyhow::{Context, Result, ensure};
use matrix::{Mat, Weights};
use std::io::{self, Write};
use text::Lexicon;
use textflow_models::{KOKORO_ID, KOKORO_V1_ID, ModelStore};
use textflow_neural::speech::{MAX_FRAME, MAX_PCM, Request};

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

pub(super) fn synthesize(req: &Request) -> Result<()> {
    pool()?.install(|| Engine::load(model_id(req))?.render(req))
}

// The interactive worker remains private to a single model directory.
// One bounded request at a time. EOF closes it when Studio exits.
pub(super) fn session() -> Result<()> {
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
            engine = Some(pool.install(|| Engine::load(model_id(&req)))?);
        }
        pool.install(|| engine.as_ref().unwrap().render(&req))?;
    }
}
struct Engine {
    id: &'static str,
    british: Option<Lexicon>,
    w: Weights,
    lex: Lexicon,
    styles: Vec<f32>,
}
impl Engine {
    fn load(id: &'static str) -> Result<Self> {
        let mut files = ModelStore::new(textflow_models::default_root()?)
            .load_verified(id)
            .with_context(|| format!("请在模型中心校验 {id}"))?;
        let zh_lex = files.remove("lexicon-zh.txt").context("缺少中文词典")?;
        let (model, lex) = rayon::join(
            || Weights::read(&files["kokoro.tfk"]),
            || Lexicon::from_owned(&files["tokens.txt"], zh_lex),
        );
        let w = model?;
        let lex = lex?.with_english(files.remove("lexicon-us-en.tfe").context("缺少英语词典")?)?;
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
            w,
            lex,
            british,
            styles,
        })
    }
    fn render(&self, req: &Request) -> Result<()> {
        ensure!(
            self.id == model_id(req),
            "请为另一版 Kokoro 启动独立语音会话"
        );
        let Self { w, lex, styles, .. } = self;
        let lex = if req.voice.british() {
            self.british.as_ref().context("缺少英式词典")?
        } else {
            lex
        };
        let index = req.voice.kokoro_index().context("无效的 Kokoro 音色")?;
        let tokens = lex.tokenize(&req.text, req.voice.english())?;
        let mut out = io::stdout().lock();
        out.write_all(textflow_models::model(self.id)?.fingerprint().as_bytes())?;
        let mut written = 0;
        for ids in tokens {
            let offset = (index * 510 + ids.len() - 2) * 256;
            let style = Mat {
                v: styles[offset..offset + 128].to_vec(),
                c: 128,
            };
            let prosody = Mat {
                v: styles[offset + 128..offset + 256].to_vec(),
                c: 128,
            };
            let (phon, h, lead, tail) = encoder::encode(w, &ids, &prosody, req.speed as f32)?;
            let (x, f0) = decoder::decode(w, &phon, &h, &prosody, &style);
            let crop = |x: &Mat| Mat {
                v: x.v[lead * 2 * x.c..(x.t() - tail * 2) * x.c].to_vec(),
                c: x.c,
            };
            let x = crop(&x);
            let f0 = crop(&f0);
            let audio = decoder::generate(w, x, &f0, &style);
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
        out.flush()?;
        Ok(())
    }
}
