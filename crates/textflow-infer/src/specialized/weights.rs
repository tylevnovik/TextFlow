//! Read the fixed BERT and XLM-R exports validated by `ModelStore`. No external
//! files, operators or model-supplied code are executed. Each tensor is taken
//! once so its original storage can be released while the model is packed.
mod graph;

use anyhow::{Context, Result, ensure};
use graph::{Graph, bytes, f32_vector, shape};
use rten_onnx::onnx::DataType;
use textflow_models::Model;

pub(super) struct Weights {
    graph: Graph,
    quantized: bool,
}

/// Output-major rows. Scales are always per output, including exports that
/// encode one common scale for the whole matrix.
pub(super) enum Matrix {
    F32(Vec<f32>),
    I8 { codes: Vec<i8>, scales: Vec<f32> },
}

/// Keep vocabulary tables in their original encoding and decode only the
/// selected rows. For example, expanding M3's word table would take ~1 GiB.
pub(super) struct Embedding {
    data: Vec<u8>,
    width: usize,
    quant: Option<(u8, f32)>,
}

impl Embedding {
    pub(super) fn raw_parts(&self) -> (&[u8], usize, Option<(u8, f32)>) {
        (&self.data, self.width, self.quant)
    }

    pub(super) fn decode_all_f32(&self) -> Vec<f32> {
        let stride = self.width * if self.quant.is_some() { 1 } else { 4 };
        let rows = self.data.len() / stride;
        let mut out = vec![0.0f32; rows * self.width];
        if let Some((zero, scale)) = self.quant {
            for (dst, &x) in out.iter_mut().zip(&self.data) {
                *dst = (f32::from(x) - f32::from(zero)) * scale;
            }
        } else {
            for (dst, x) in out.iter_mut().zip(self.data.as_chunks::<4>().0) {
                *dst = f32::from_le_bytes(*x);
            }
        }
        out
    }

    pub(super) fn row(&self, id: usize, out: &mut [f32]) -> Result<()> {
        let stride = self.width * if self.quant.is_some() { 1 } else { 4 };
        ensure!(
            out.len() == self.width && id < self.data.len() / stride,
            "嵌入表索引或维度超出范围"
        );
        let data = &self.data[id * stride..][..stride];
        if let Some((zero, scale)) = self.quant {
            for (dst, &x) in out.iter_mut().zip(data) {
                *dst = (f32::from(x) - f32::from(zero)) * scale;
            }
        } else {
            for (dst, &x) in out.iter_mut().zip(data.as_chunks::<4>().0) {
                *dst = f32::from_le_bytes(x);
            }
        }
        Ok(())
    }
}

impl Weights {
    pub(super) fn parse(verified: Vec<u8>, model: &Model) -> Result<Self> {
        Ok(Self {
            graph: Graph::parse(verified, model)?,
            quantized: model.precision == "int8",
        })
    }

    pub(super) fn vector(&self, name: &str, len: usize) -> Result<Vec<f32>> {
        let tensor = self.graph.take(name)?;
        shape(&tensor, &[len])?;
        f32_vector(&tensor, len)
    }

    pub(super) fn embedding(&self, kind: &str, width: usize) -> Result<Embedding> {
        let key = format!("embeddings.{kind}_embeddings.weight");
        let (tensor, dtype, quant) = if self.quantized {
            let table = self.graph.take(&format!("{key}_quantized"))?;
            let (scale, zero) = self.graph.quant_params(&key, DataType::UINT8, 1)?;
            let zero = u8::try_from(zero).context("词嵌入量化零点超出范围")?;
            (table, DataType::UINT8, Some((zero, scale[0])))
        } else {
            (self.graph.take(&key)?, DataType::FLOAT, None)
        };
        let rows = tensor
            .dims
            .first()
            .and_then(|&d| usize::try_from(d).ok())
            .context("缺失嵌入表行数")?;
        let len = shape(&tensor, &[rows, width])?;
        Ok(Embedding {
            data: bytes(&tensor, dtype, len)?,
            width,
            quant,
        })
    }

    pub(super) fn linear(&self, name: &str, input: usize, output: usize) -> Result<Matrix> {
        let (key, transposed) = self.graph.projection(name)?;
        let tensor = self.graph.take(key)?;
        let dims = if transposed {
            [output, input]
        } else {
            [input, output]
        };
        let len = shape(&tensor, &dims)?;
        if !self.quantized {
            let raw = bytes(&tensor, DataType::FLOAT, len)?;
            let src = raw.as_chunks::<4>().0;
            let elements = if transposed {
                src.iter().copied().map(f32::from_le_bytes).collect()
            } else {
                transpose(src, output, f32::from_le_bytes)
            };
            return Ok(Matrix::F32(elements));
        }
        let base = key.strip_suffix("_quantized").context("量化矩阵名称无效")?;
        let dtype = tensor.data_type.context("量化矩阵缺少数据类型")?;
        ensure!(
            !transposed && matches!(dtype, DataType::INT8 | DataType::UINT8),
            "不支持的量化矩阵布局 {name}"
        );
        let (scales, zero) = self.graph.quant_params(base, dtype, output)?;
        let raw = bytes(&tensor, dtype, len)?;
        // The mMARCO export uses 0..254 with zero point 127. Recenter exactly
        // so its original per-channel scales survive packing into signed i8.
        let codes = if dtype == DataType::UINT8 {
            ensure!(
                zero == 127 && !raw.contains(&255),
                "不能将 {name} 无损转换为有符号 INT8"
            );
            transpose(&raw, output, |x| x.wrapping_sub(127) as i8)
        } else {
            ensure!(zero == 0, "不支持的 INT8 矩阵零点 {name}");
            transpose(&raw, output, |x| x as i8)
        };
        Ok(Matrix::I8 { codes, scales })
    }
}

/// Convert [input, output] to [output, input]. Eight source rows at a time
/// keep even 4096-byte strides from evicting one another on common L1 caches.
fn transpose<S: Copy, T: Copy + Default>(
    src: &[S],
    cols: usize,
    convert: impl Fn(S) -> T,
) -> Vec<T> {
    const BAND: usize = 8;
    let rows = src.len() / cols;
    let mut result = vec![T::default(); src.len()];
    let mut blocks = src.chunks_exact(cols * BAND);
    for (band, block) in blocks.by_ref().enumerate() {
        let slices: [_; BAND] = std::array::from_fn(|i| &block[i * cols..][..cols]);
        for (j, col) in result.chunks_exact_mut(rows).enumerate() {
            let dst = &mut col[band * BAND..][..BAND];
            for i in 0..BAND {
                dst[i] = convert(slices[i][j]);
            }
        }
    }
    let first = rows - rows % BAND;
    for (i, row) in blocks.remainder().chunks_exact(cols).enumerate() {
        for (col, &x) in result.chunks_exact_mut(rows).zip(row) {
            col[first + i] = convert(x);
        }
    }
    result
}

#[cfg(test)]
mod tests;
