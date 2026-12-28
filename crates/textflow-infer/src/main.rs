//! One model per process. The parent can cancel an operation by ending the
//! worker. No model URLs, file paths, arbitrary options or code cross this API.
#![deny(unsafe_code)]

mod backend;
mod decode;
mod encode;
mod schedule;
mod specialized;
#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use textflow_models::{Model, ModelStore, Task};
use textflow_neural::{
    Backend, Batch, BatchGroup, FRAME_BYTES, MAX_BATCH, PROTOCOL, Reply, VectorRequest,
};

struct Options {
    model_id: String,
    threads: usize,
    backend: Backend,
    defer_gpu_weights: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut id = None;
        let mut threads = None;
        let mut backend = None;
        let mut defer_gpu_weights = false;
        while let Some(flag) = args.next() {
            if flag == "--defer-gpu-weights" && !defer_gpu_weights {
                defer_gpu_weights = true;
                continue;
            }
            let value = args.next().context("缺少命令行参数值")?;
            match flag.as_str() {
                "--model" if id.is_none() => id = Some(value),
                "--threads" if threads.is_none() => {
                    let count = value.parse::<usize>().context("无效的推理线程数")?;
                    ensure!((1..=256).contains(&count), "推理线程数应在 1 到 256 之间");
                    threads = Some(count);
                }
                "--backend" if backend.is_none() => {
                    backend = Some(Backend::parse(&value).context("不支持的推理后端")?);
                }
                _ => bail!("无效或重复的推理参数"),
            }
        }
        ensure!(
            !defer_gpu_weights || backend == Some(Backend::SpecializedGpu),
            "延迟载入仅适用于 Vulkan 后端"
        );
        Ok(Self {
            defer_gpu_weights,
            model_id: id.context("未指定模型编号")?,
            threads: threads.unwrap_or(1),
            backend: backend.unwrap_or_default(),
        })
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Request {
    Single(Batch),
    Group(BatchGroup),
    Vectors(VectorRequest),
}

impl Request {
    fn validate(self, grouped: bool) -> Result<BatchGroup> {
        match self {
            Self::Single(batch) => {
                ensure!(
                    (1..=MAX_BATCH).contains(&batch.items.len()),
                    "批次必须包含 1 到 {MAX_BATCH} 条文本"
                );
                Ok(BatchGroup {
                    batches: vec![batch],
                })
            }
            Self::Group(group) | Self::Vectors(VectorRequest { vectors: group }) => {
                ensure!(grouped, "当前后端不支持并行批次");
                ensure!(group.valid(), "推理批次组为空或超出限制");
                Ok(group)
            }
        }
    }
}

struct Worker {
    model: &'static Model,
    encoder: encode::Encoder,
    engine: backend::Engine,
    provider: Backend,
}

impl Worker {
    fn load(options: &Options, gpu: Option<specialized::gpu::Device>) -> Result<Self> {
        let model = textflow_models::model(&options.model_id)?;
        ensure!(model.task != Task::Acceleration, "加速包不能作为推理模型");
        let store = ModelStore::new(textflow_models::default_root()?);
        let tokenizer = |files: &mut HashMap<String, Vec<u8>>| {
            encode::Encoder::new(
                model,
                files.remove("tokenizer.json").context("缺少分词器")?,
                files.remove("config.json").context("缺少模型配置")?,
            )
        };
        let network = |files: &mut HashMap<String, Vec<u8>>| {
            backend::open(
                &store,
                model,
                files.remove("model.onnx").context("缺少模型权重")?,
                options,
                gpu,
            )
        };
        let (encoder, engine) = if options.backend.grouped() && options.threads > 1 {
            // Large multilingual tokenizers can be as expensive as verifying
            // and packing the network. Both loaders consume verified bytes.
            std::thread::scope(|scope| -> Result<_> {
                let parser = std::thread::Builder::new().spawn_scoped(scope, || {
                    let mut files =
                        store.load_verified_matching(&model.id, |f| f != "model.onnx")?;
                    tokenizer(&mut files)
                })?;
                let engine = store
                    .load_verified_matching(&model.id, |f| f == "model.onnx")
                    .and_then(|mut files| network(&mut files));
                let encoder = parser
                    .join()
                    .map_err(|_| anyhow::anyhow!("分词器初始化失败"))??;
                Ok((encoder, engine?))
            })?
        } else {
            let mut files = store.load_verified(&model.id)?;
            (tokenizer(&mut files)?, network(&mut files)?)
        };
        Ok(Self {
            model,
            encoder,
            engine,
            provider: options.backend,
        })
    }

    fn predict(&mut self, request: Request) -> Result<Reply> {
        let compact = matches!(request, Request::Vectors(_));
        ensure!(
            !compact || self.model.task == Task::Embedding,
            "仅向量模型支持紧凑返回"
        );
        let group = request.validate(self.provider.grouped())?;
        let rows = schedule::predict(
            &mut self.engine,
            self.model,
            &self.encoder,
            self.provider,
            group,
        )?;
        if compact {
            Reply::pack_vectors(rows, self.model.dimensions).map_err(anyhow::Error::msg)
        } else {
            Ok(Reply::Predictions { rows })
        }
    }
}

fn send(out: &mut impl Write, reply: &Reply, buf: &mut Vec<u8>) -> Result<()> {
    buf.clear();
    serde_json::to_writer(&mut *buf, reply)?;
    ensure!(buf.len() <= FRAME_BYTES, "推理结果过大，请缩小批次");
    buf.push(b'\n');
    out.write_all(buf)?;
    out.flush()?;
    Ok(())
}

fn serve(input: &mut impl BufRead, output: &mut impl Write, mut worker: Worker) -> Result<()> {
    let mut reply_buf = Vec::with_capacity(64 * 1024);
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
        let reply = serde_json::from_slice::<Request>(&raw)
            .context("推理请求格式无效")
            .and_then(|batch| worker.predict(batch));
        match reply {
            Ok(reply) => send(output, &reply, &mut reply_buf)?,
            Err(error) => send(
                output,
                &Reply::Error {
                    message: format!("{error:#}"),
                },
                &mut reply_buf,
            )?,
        }
    }
    Ok(())
}

fn run(output: &mut impl Write) -> Result<()> {
    let options = Options::parse(std::env::args().skip(1))?;
    let mut input = io::stdin().lock();
    let gpu = options
        .backend
        .specialized_gpu()
        .then(specialized::gpu::Device::open)
        .transpose()?;
    if options.defer_gpu_weights {
        let device = gpu.as_ref().context("Vulkan 设备未初始化")?;
        let model = textflow_models::model(&options.model_id)?;
        ensure!(model.task != Task::Acceleration, "加速包不能作为推理模型");
        send(
            output,
            &Reply::GpuReady {
                protocol: PROTOCOL,
                engine: device.engine.clone(),
                fingerprint: model.fingerprint(),
                profile: device.profile().into(),
            },
            &mut Vec::new(),
        )?;
        // Preserve the first request in the buffered reader. EOF means every
        // vector was cached and we can release the device without reading weights.
        if input.fill_buf()?.is_empty() {
            return Ok(());
        }
    }
    let worker = Worker::load(&options, gpu)?;
    if !options.defer_gpu_weights {
        send(
            output,
            &Reply::Ready {
                protocol: PROTOCOL,
                engine: worker.engine.name().into(),
                fingerprint: worker.model.fingerprint(),
            },
            &mut Vec::new(),
        )?;
    }
    serve(&mut input, output, worker)
}

fn main() -> std::process::ExitCode {
    let mut output = io::stdout().lock();
    match run(&mut output) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let mut buf = Vec::new();
            let _ = send(
                &mut output,
                &Reply::Error {
                    message: format!("{error:#}"),
                },
                &mut buf,
            );
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grouped_requests_are_explicit_and_bounded() {
        let parse = |s: &str, grouped| -> Result<_> {
            serde_json::from_str::<Request>(s)?.validate(grouped)
        };
        let req = r#"{"batches":[{"items":[{"text":"a"}]},{"items":[{"text":"b"}]}]}"#;
        assert!(parse(req, false).is_err());
        assert_eq!(parse(req, true).unwrap().batches.len(), 2);
        for invalid in [
            r#"{"items":[]}"#,
            r#"{"batches":[]}"#,
            r#"{"batches":[{"items":[]}]}"#,
            r#"{"items":[{"text":"x"}],"batches":[]}"#,
            r#"{"batches":[{"items":[{"text":"x"}]}],"extra":true}"#,
        ] {
            assert!(parse(invalid, true).is_err());
        }
    }
    #[test]
    fn cli_accepts_only_known_flags_and_thread_counts() {
        let parse = |s: &str| Options::parse(s.split_whitespace().map(str::to_owned));
        let options = parse("--model x --threads 6").unwrap();
        assert_eq!(options.threads, 6);
        assert_eq!(options.backend, Backend::Rten);
        assert!(!options.defer_gpu_weights);
        assert!(parse("--model x --defer-gpu-weights").is_err());
        assert!(
            parse("--model x --backend specialized_gpu --defer-gpu-weights")
                .unwrap()
                .defer_gpu_weights
        );
        assert!(
            parse("--model x --backend specialized_gpu --defer-gpu-weights --defer-gpu-weights")
                .is_err()
        );
        assert!(parse("--model x --threads 0").is_err());
        assert!(parse("--model x --threads 9999999").is_err());
        assert!(parse("--model x --model y").is_err());
        assert!(parse("--model x --backend /path/to/dll").is_err());
        assert!(parse("--model x --library untrusted").is_err());
        assert!(parse("--backend rten").is_err());
    }
}
