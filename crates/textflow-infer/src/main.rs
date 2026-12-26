//! One model per process. The parent can cancel an operation by ending the
//! worker. No model URLs, file paths, arbitrary options or code cross this API.
#![deny(unsafe_code)]

mod backend;
mod decode;
mod encode;
#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

use anyhow::{Context, Result, bail, ensure};
use std::io::{self, BufRead, Read, Write};
use textflow_models::{Model, ModelStore, Task};
use textflow_neural::{Batch, FRAME_BYTES, MAX_BATCH, PROTOCOL, Prediction, Reply};

struct Options {
    model_id: String,
    threads: usize,
    backend: String,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut id = None;
        let mut threads = None;
        let mut backend = None;
        while let Some(flag) = args.next() {
            let value = args.next().context("缺少命令行参数值")?;
            match flag.as_str() {
                "--model" if id.is_none() => id = Some(value),
                "--threads" if threads.is_none() => {
                    let count = value.parse::<usize>().context("无效的推理线程数")?;
                    ensure!((1..=256).contains(&count), "推理线程数应在 1 到 256 之间");
                    threads = Some(count);
                }
                "--backend" if backend.is_none() => {
                    ensure!(
                        matches!(value.as_str(), "rten" | "ort" | "directml"),
                        "不支持的推理后端"
                    );
                    backend = Some(value);
                }
                _ => bail!("无效或重复的推理参数"),
            }
        }
        Ok(Self {
            model_id: id.context("未指定模型编号")?,
            threads: threads.unwrap_or(1),
            backend: backend.unwrap_or_else(|| "rten".into()),
        })
    }
}

struct Worker {
    model: &'static Model,
    encoder: encode::Encoder,
    engine: Box<dyn backend::Backend>,
}

impl Worker {
    fn load(options: &Options) -> Result<Self> {
        let model = textflow_models::model(&options.model_id)?;
        ensure!(model.task != Task::Acceleration, "加速包不能作为推理模型");
        let store = ModelStore::new(textflow_models::default_root()?);
        let mut files = store.load_verified(&model.id)?;
        let encoder = encode::Encoder::new(
            model,
            files.remove("tokenizer.json").context("缺少分词器")?,
            files.remove("config.json").context("缺少模型配置")?,
        )?;
        let engine = backend::open(
            &store,
            model,
            files.remove("model.onnx").context("缺少模型权重")?,
            options,
        )?;
        Ok(Self {
            model,
            encoder,
            engine,
        })
    }

    fn predict(&mut self, batch: Batch) -> Result<Vec<Prediction>> {
        ensure!(
            (1..=MAX_BATCH).contains(&batch.items.len()),
            "批次必须包含 1 到 {MAX_BATCH} 条文本"
        );
        let inputs = self.encoder.tokenize(&batch.items)?;
        let mut predictions = Vec::with_capacity(inputs.len());
        let mut first = 0;
        while first < inputs.len() {
            let (size, forward) = encode::group_plan(&inputs[first..]);
            let end = first + size;
            let group = &inputs[first..end];
            if !forward {
                predictions.extend(group.iter().map(decode::metadata));
                first = end;
                continue;
            }
            let padded = self.encoder.pad(group);
            let values = self.engine.forward(&padded)?;
            let stride = padded.output_width(self.model);
            ensure!(
                values.len() == stride * group.len(),
                "模型输出尺寸与注册配置不一致"
            );
            ensure!(
                values.iter().all(|x| x.is_finite()),
                "模型输出包含非有限数值，请核对输入或更换后端"
            );
            for (i, vector) in values.chunks_exact(stride).enumerate() {
                predictions.push(decode::prediction(
                    self.model,
                    vector,
                    &group[i],
                    &batch.items[first + i].text,
                )?);
            }
            first = end;
        }
        Ok(predictions)
    }
}

fn send(out: &mut impl Write, reply: &Reply) -> Result<()> {
    let message = serde_json::to_vec(reply)?;
    ensure!(message.len() <= FRAME_BYTES, "推理结果过大，请缩小批次");
    out.write_all(&message)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn serve(input: &mut impl BufRead, output: &mut impl Write, mut worker: Worker) -> Result<()> {
    send(
        output,
        &Reply::Ready {
            protocol: PROTOCOL,
            engine: worker.engine.name().into(),
            fingerprint: worker.model.fingerprint(),
        },
    )?;
    let mut raw = Vec::new();
    loop {
        raw.clear();
        let n = input
            .by_ref()
            .take(FRAME_BYTES as u64 + 1)
            .read_until(b'\n', &mut raw)?;
        if n == 0 {
            break;
        }
        ensure!(
            raw.last() == Some(&b'\n') && n - 1 <= FRAME_BYTES,
            "推理请求过大或请求帧不完整"
        );
        let rows = serde_json::from_slice::<Batch>(&raw)
            .context("推理请求格式无效")
            .and_then(|batch| worker.predict(batch));
        match rows {
            Ok(rows) => send(output, &Reply::Predictions { rows })?,
            Err(error) => send(
                output,
                &Reply::Error {
                    message: format!("{error:#}"),
                },
            )?,
        }
    }
    Ok(())
}

fn run(output: &mut impl Write) -> Result<()> {
    let options = Options::parse(std::env::args().skip(1))?;
    let worker = Worker::load(&options)?;
    serve(&mut io::stdin().lock(), output, worker)
}

fn main() -> std::process::ExitCode {
    let mut output = io::stdout().lock();
    match run(&mut output) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let _ = send(
                &mut output,
                &Reply::Error {
                    message: format!("{error:#}"),
                },
            );
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_accepts_only_known_flags_and_thread_counts() {
        let parse = |s: &str| Options::parse(s.split_whitespace().map(str::to_owned));
        let options = parse("--model x --threads 6").unwrap();
        assert_eq!(options.threads, 6);
        assert_eq!(options.backend, "rten");
        assert!(parse("--model x --threads 0").is_err());
        assert!(parse("--model x --threads 9999999").is_err());
        assert!(parse("--model x --model y").is_err());
        assert!(parse("--model x --backend /path/to/dll").is_err());
        assert!(parse("--model x --library untrusted").is_err());
        assert!(parse("--backend rten").is_err());
    }
}
