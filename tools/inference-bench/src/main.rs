//! Throughput and numeric comparison. Every backend uses the *same* WordPiece
//! inputs, attention mask, zero segment ids, CLS pooling and L2 normalization.
use anyhow::{Context, Result, bail, ensure};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::BertModel;
use ort::session::Session;
use serde_json::json;
use std::{
    env, fs,
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};
use tokenizers::Tokenizer;

const D: usize = 512;
const MAX_LENGTH: usize = 512;

struct Input {
    shape: [usize; 2],
    ids: Vec<u32>,
    mask: Vec<u32>,
    segments: Vec<u32>,
}

impl Input {
    fn from_tokens(rows: &[Vec<u32>]) -> Self {
        let width = rows.iter().map(Vec::len).max().unwrap();
        let mut ids = vec![0; rows.len() * width];
        let mut mask = vec![0; ids.len()];
        for (index, row) in rows.iter().enumerate() {
            let span = index * width..index * width + row.len();
            ids[span.clone()].copy_from_slice(row);
            mask[span].fill(1);
        }
        Self {
            shape: [rows.len(), width],
            segments: vec![0; ids.len()],
            ids,
            mask,
        }
    }
}

enum Backend {
    Candle(Box<BertModel>),
    Rten(Box<rten::Model>),
    Ort(Box<Session>),
    #[cfg(feature = "tract")]
    Tract(tract_bench::Tract),
}

impl Backend {
    fn load(folder: &Path, name: &str, threads: usize) -> Result<Self> {
        let base = name.split('-').next().unwrap();
        let model = folder.join(match name.split_once('-').map(|(_, suffix)| suffix) {
            None => "model.onnx",
            Some("int8") => "model_int8.onnx",
            Some("quantized") => "model_quantized.onnx",
            _ => bail!("unknown precision {name}"),
        });
        match base {
            "candle" => {
                ensure!(name == base);
                let config = serde_json::from_slice(&fs::read(folder.join("config.json"))?)?;
                let vb = VarBuilder::from_buffered_safetensors(
                    fs::read(folder.join("model.safetensors"))?,
                    DType::F32,
                    &Device::Cpu,
                )?;
                Ok(Self::Candle(Box::new(BertModel::load(vb, &config)?)))
            }
            "rten" | "rtenpack" => {
                let loaded = rten::ModelOptions::default()
                    .prepack_weights(base == "rtenpack")
                    .load_file(model)?;
                Ok(Self::Rten(Box::new(loaded)))
            }
            "ort" | "dml" => {
                let env =
                    ort::init_from(env::var_os("ORT_DYLIB_PATH").context("Set ORT_DYLIB_PATH")?)?
                        .with_telemetry(false)
                        .build()?;
                let mut builder = Session::builder(&env)?
                    .with_intra_threads(threads)
                    .map_err(ort::Error::<()>::from)?
                    .with_inter_threads(1)
                    .map_err(ort::Error::<()>::from)?
                    .with_parallel_execution(false)
                    .map_err(ort::Error::<()>::from)?;
                if base == "dml" {
                    builder = builder
                        .with_memory_pattern(false)
                        .map_err(ort::Error::<()>::from)?
                        .with_execution_providers([ort::ep::DirectML::default()
                            .build()
                            .error_on_failure()])
                        .map_err(ort::Error::<()>::from)?;
                }
                Ok(Self::Ort(Box::new(builder.commit_from_file(model)?)))
            }
            #[cfg(feature = "tract")]
            "tract" => Ok(Self::Tract(tract_bench::Tract::load(&model, threads)?)),
            _ => bail!("unknown engine: {name}"),
        }
    }

    fn run(&mut self, batch: &Input, result: &mut Vec<f32>) -> Result<()> {
        let [n, t] = batch.shape;
        match self {
            Self::Candle(model) => {
                let tensor = |v: &[u32]| Tensor::from_slice(v, (n, t), &Device::Cpu);
                let hidden = model.forward(
                    &tensor(&batch.ids)?,
                    &tensor(&batch.segments)?,
                    Some(&tensor(&batch.mask)?),
                )?;
                ensure!(hidden.dims() == [n, t, D]);
                for row in hidden.narrow(1, 0, 1)?.squeeze(1)?.to_vec2::<f32>()? {
                    append_normalized(&row, result)?;
                }
            }
            Self::Rten(model) => {
                let tensor = |v: &[u32]| {
                    rten::Value::from_shape([n, t], v.iter().map(|&x| x as i32).collect::<Vec<_>>())
                };
                let [out] = model.run_n(
                    vec![
                        (model.node_id("input_ids")?, tensor(&batch.ids)?.into()),
                        (
                            model.node_id("attention_mask")?,
                            tensor(&batch.mask)?.into(),
                        ),
                        (
                            model.node_id("token_type_ids")?,
                            tensor(&batch.segments)?.into(),
                        ),
                    ],
                    [model.node_id("last_hidden_state")?],
                    None,
                )?;
                let (shape, values) = out.into_shape_vec::<f32, 3>()?;
                ensure!(shape == [n, t, D]);
                append_cls(&values, n, t, result)?;
            }
            Self::Ort(model) => {
                let tensor = |v: &[u32]| {
                    ort::value::Tensor::from_array((
                        [n, t],
                        v.iter().copied().map(i64::from).collect::<Vec<_>>(),
                    ))
                };
                let out = model.run(ort::inputs![
                    "input_ids" => tensor(&batch.ids)?,
                    "attention_mask" => tensor(&batch.mask)?,
                    "token_type_ids" => tensor(&batch.segments)?
                ])?;
                let (shape, values) = out["last_hidden_state"].try_extract_tensor::<f32>()?;
                ensure!(shape.iter().copied().eq([n as i64, t as i64, D as i64]));
                append_cls(values, n, t, result)?;
            }
            #[cfg(feature = "tract")]
            Self::Tract(model) => model.run(batch, result)?,
        }
        Ok(())
    }
}

fn append_cls(hidden: &[f32], rows: usize, tokens: usize, result: &mut Vec<f32>) -> Result<()> {
    ensure!(hidden.len() == rows * tokens * D);
    for row in hidden.chunks_exact(tokens * D) {
        append_normalized(&row[..D], result)?;
    }
    Ok(())
}

fn append_normalized(row: &[f32], result: &mut Vec<f32>) -> Result<()> {
    let norm = row.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0.);
    result.extend(row.iter().map(|x| x / norm));
    Ok(())
}

fn median(samples: &[f64]) -> f64 {
    let mut ordered = samples.to_vec();
    ordered.sort_by(f64::total_cmp);
    let middle = ordered.len() / 2;
    if ordered.len().is_multiple_of(2) {
        (ordered[middle - 1] + ordered[middle]) / 2.
    } else {
        ordered[middle]
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() == 8,
        "model-dir texts.json backend threads batch passes output.f32"
    );
    let dir = Path::new(&args[1]);
    let sentences: Vec<String> = serde_json::from_slice(&fs::read(&args[2])?)?;
    let name = &args[3];
    let threads: usize = args[4].parse()?;
    let batch: usize = args[5].parse()?;
    let passes: usize = args[6].parse()?;
    ensure!(threads > 0 && passes > 0 && !sentences.is_empty() && batch > 0);
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()?;
    if name.starts_with("rten") {
        ensure!(
            env::var("RTEN_NUM_THREADS")? == args[4],
            "set RTEN_NUM_THREADS to match"
        );
    }

    let start = Instant::now();
    let tokenizer =
        Tokenizer::from_file(dir.join("tokenizer.json")).map_err(anyhow::Error::from_boxed)?;
    let rows = sentences
        .iter()
        .map(|text| -> Result<_> {
            let encoding = tokenizer
                .encode(text.as_str(), true)
                .map_err(anyhow::Error::from_boxed)?;
            let row = encoding.get_ids();
            ensure!(
                row.len() <= MAX_LENGTH && row.first() == Some(&101) && row.last() == Some(&102)
            );
            Ok(row.to_vec())
        })
        .collect::<Result<Vec<_>>>()?;
    let inputs: Vec<_> = rows.chunks(batch).map(Input::from_tokens).collect();
    let prepare_ms = start.elapsed().as_secs_f64() * 1000.;
    let start = Instant::now();
    let mut engine = Backend::load(dir, name, threads)?;
    let load_ms = start.elapsed().as_secs_f64() * 1000.;
    let mut result = Vec::with_capacity(rows.len() * D);
    let start = Instant::now();
    engine.run(&inputs[0], &mut result)?;
    let first_ms = start.elapsed().as_secs_f64() * 1000.;
    // Pre-warm each dynamic input shape, including the partial last batch.
    for input in &inputs {
        result.clear();
        engine.run(input, &mut result)?;
    }
    let mut seconds = Vec::new();
    for _ in 0..passes {
        result.clear();
        let start = Instant::now();
        for input in &inputs {
            engine.run(input, &mut result)?;
        }
        seconds.push(start.elapsed().as_secs_f64());
        ensure!(result.len() == sentences.len() * D);
    }
    let mut output = BufWriter::new(fs::File::create(&args[7])?);
    for x in result {
        output.write_all(&x.to_le_bytes())?;
    }
    output.flush()?;
    println!(
        "{}",
        json!({
            "backend":name, "threads":threads, "batch":batch, "sentences":rows.len(), "dim":D,
            "tokens":rows.iter().map(Vec::len).sum::<usize>(),
            "padded_tokens":inputs.iter().map(|b|b.ids.len()).sum::<usize>(),
            "prepare_ms":prepare_ms, "load_ms":load_ms, "first_batch_ms":first_ms,
            "texts_per_second":rows.len() as f64 / median(&seconds),
            "passes_seconds":seconds,
        })
    );
    Ok(())
}

#[cfg(feature = "tract")]
mod tract_bench;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_mask_and_cls_for_all_backends() {
        let input = Input::from_tokens(&[vec![101, 7, 102], vec![101, 102]]);
        assert_eq!(input.ids, [101, 7, 102, 101, 102, 0]);
        assert_eq!(input.mask, [1, 1, 1, 1, 1, 0]);
        let mut tensor = vec![0.; 6 * D];
        tensor[0] = 3.;
        tensor[1] = 4.;
        tensor[D] = 1.;
        tensor[3 * D] = 2.;
        let mut v = vec![];
        append_cls(&tensor, 2, 3, &mut v).unwrap();
        assert_eq!((v[0], v[1], v[D]), (0.6, 0.8, 1.));
        assert_eq!(v.len(), 2 * D);
    }
}
