use anyhow::{Context, Result, bail, ensure};
use rten_onnx::onnx::{DataLocation, DataType, GraphProto, NodeProto, TensorProto};
use std::{collections::HashMap, sync::Mutex};
use textflow_models::Model;

mod vocabulary;

/// The store has already hashed the exact bytes. Restrict specialization to
/// reviewed graph revisions, even if a later catalog reuses the model ID.
fn audited_hash(id: &str) -> Option<&'static str> {
    Some(match id {
        "bge-small-zh-v1.5" => "69a0b846f4f116b5e6aabf9546ea6754d02264f3211a13a1bd69b31b8040749a",
        "bge-small-zh-v1.5-int8" => {
            "15b717c382bcb518ba457b93ea6850ede7f4f1cd8937454aa06972366cd19bcc"
        }
        "multilingual-e5-small" => {
            "dd476dd0c2514e9b9be83aeb3853fac0763e0bdf4a71645407587d77c48a2d88"
        }
        "bge-m3" => "a206e10e995aa2a833924bcd725ba5dd6c3425cd34bac3cf2b5677cd2a1c51d6",
        "chinese-ner" => "80db3cf7b9edc7d1ba4cc20561a46efda957b1f07a27ac911d31304be8baf5f3",
        "chinese-sentiment-bert" => {
            "6608238653e57bbac07f302019e763a7d0b0617fd6219970740298f7bef6671d"
        }
        "minilm-xnli" => "95743cad9148e16eac551a13ddccd5cef2bd1e3a56e325451a5e9212fea30cc9",
        "mmarco-reranker" => "6c2513767fb63d008a4377bef7a7a3555433d9436342bb53e35a3a72ffc52d4b",
        _ => return None,
    })
}

pub(super) struct Graph {
    tensors: Mutex<HashMap<String, TensorProto>>,
    projections: HashMap<String, (String, bool)>,
}

// Task heads include the base model's name before its parameters. The same
// encoder without a head uses bare names.
fn canonical(name: &str) -> &str {
    name.strip_prefix("bert.")
        .or_else(|| name.strip_prefix("roberta."))
        .unwrap_or(name)
}

impl Graph {
    pub(super) fn parse(verified: Vec<u8>, model: &Model) -> Result<Self> {
        let file = model
            .files
            .iter()
            .find(|f| f.name == "model.onnx")
            .context("模型清单缺少 ONNX 权重")?;
        ensure!(
            audited_hash(&model.id) == Some(file.sha256.as_str())
                && file.size == verified.len() as u64,
            "专用 CPU 尚未适配该模型版本，请选择 RTen"
        );
        let graph = vocabulary::decode(verified)?;
        ensure!(
            graph.input.len() == model.inputs.len()
                && model
                    .inputs
                    .iter()
                    .all(|name| graph.input.iter().any(|v| v.name.as_ref() == Some(name)))
                && graph
                    .output
                    .iter()
                    .any(|v| v.name.as_ref() == Some(&model.output)),
            "模型输入或输出与注册配置不一致"
        );
        Self::index(graph)
    }

    pub(super) fn index(graph: GraphProto) -> Result<Self> {
        let mut tensors = HashMap::with_capacity(graph.initializer.len());
        for tensor in graph.initializer {
            let name = canonical(tensor.name.as_deref().context("ONNX 参数缺少名称")?).to_owned();
            ensure!(
                tensor.external_data.is_empty()
                    && tensor.data_location.unwrap_or(DataLocation::DEFAULT)
                        == DataLocation::DEFAULT,
                "专用 CPU 不接受外部权重文件"
            );
            ensure!(tensors.insert(name, tensor).is_none(), "ONNX 参数名称重复");
        }

        // Exported MatMul parameters often have anonymous names. Resolve
        // them through the actual RHS input, never initializer ordering.
        let mut projections = HashMap::new();
        for node in graph.node {
            let Some(op @ ("Gemm" | "MatMul" | "MatMulInteger")) = node.op_type.as_deref() else {
                continue;
            };
            let rhs = canonical(node.input.get(1).context("矩阵乘法缺少第二输入")?);
            if !tensors.contains_key(rhs) {
                // Products of activations, e.g. QKᵀ and attention × V.
                continue;
            }
            let (path, _) = node
                .name
                .as_deref()
                .and_then(|n| n.rsplit_once('/'))
                .context("无法识别线性层名称")?;
            let path = path.trim_start_matches('/').replace('/', ".");
            let name = canonical(&path);
            let transposed = op == "Gemm";
            if transposed {
                check_gemm(&node)?;
            }
            ensure!(
                projections
                    .insert(name.to_owned(), (rhs.to_owned(), transposed))
                    .is_none(),
                "线性层重复 {name}"
            );
        }
        Ok(Self {
            tensors: Mutex::new(tensors),
            projections,
        })
    }

    pub(super) fn projection(&self, name: &str) -> Result<(&str, bool)> {
        let (key, transposed) = self
            .projections
            .get(name)
            .with_context(|| format!("缺少线性层 {name}"))?;
        Ok((key, *transposed))
    }

    /// Transfer unique tensor ownership to a layer. Packing happens outside
    /// the lock and no TensorProto (with its RefCell) is shared across lanes.
    pub(super) fn take(&self, name: &str) -> Result<TensorProto> {
        self.tensors
            .lock()
            .map_err(|_| anyhow::anyhow!("无法访问模型参数"))?
            .remove(name)
            .with_context(|| format!("缺少模型参数 {name}"))
    }

    /// All supported exports store scales and zero points in typed fields.
    /// A scalar applies to every output. The zero point is uniform even in
    /// the per-channel models.
    pub(super) fn quant_params(
        &self,
        base: &str,
        dtype: DataType,
        n: usize,
    ) -> Result<(Vec<f32>, i32)> {
        let scale = self.take(&format!("{base}_scale"))?;
        let zero = self.take(&format!("{base}_zero_point"))?;
        let dims = if scale.dims.is_empty() {
            &[][..]
        } else {
            &[n][..]
        };
        let count = shape(&scale, dims)?;
        shape(&zero, dims)?;
        ensure!(
            scale.data_type == Some(DataType::FLOAT)
                && scale.float_data.len() == count
                && scale.float_data.iter().all(|x| x.is_finite() && *x > 0.)
                && zero.data_type == Some(dtype)
                && zero.int32_data.len() == count
                && zero.int32_data.iter().all(|&x| x == zero.int32_data[0]),
            "无效的量化参数 {base}"
        );
        let mut scales = scale.float_data.clone();
        scales.resize(n, scales[0]);
        Ok((scales, zero.int32_data[0]))
    }
}

fn check_gemm(node: &NodeProto) -> Result<()> {
    // XNLI's classification head stores Gemm weights transposed.
    let mut transposed = false;
    for attr in &node.attribute {
        match attr.name.as_deref() {
            Some("transB") => transposed = attr.i == Some(1),
            Some("transA") if attr.i == Some(0) => (),
            Some("alpha" | "beta") if attr.f == Some(1.) => (),
            _ => bail!("未适配的 Gemm 参数"),
        }
    }
    ensure!(transposed, "未适配的 Gemm 矩阵方向");
    Ok(())
}

pub(super) fn shape(t: &TensorProto, dims: &[usize]) -> Result<usize> {
    ensure!(
        t.dims.len() == dims.len()
            && t.dims
                .iter()
                .zip(dims)
                .all(|(&d, &n)| d > 0 && usize::try_from(d) == Ok(n)),
        "模型参数形状不匹配 {:?}，应为 {dims:?}",
        t.name
    );
    dims.iter()
        .try_fold(1usize, |n, &d| n.checked_mul(d))
        .context("模型参数元素数溢出")
}

pub(super) fn bytes(t: &TensorProto, dtype: DataType, len: usize) -> Result<Vec<u8>> {
    let width = if dtype == DataType::FLOAT { 4 } else { 1 };
    let raw = t.raw_data.as_ref().context("缺少内嵌参数数据")?.take();
    ensure!(
        t.data_type == Some(dtype) && len.checked_mul(width) == Some(raw.len()),
        "模型参数类型或数据长度无效 {:?}",
        t.name
    );
    Ok(raw)
}

pub(super) fn f32_vector(t: &TensorProto, len: usize) -> Result<Vec<f32>> {
    let raw = bytes(t, DataType::FLOAT, len)?;
    Ok(raw
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect())
}

#[test]
fn audited_revisions_match_packaged_catalog() {
    let mut count = 0;
    for model in textflow_models::catalog() {
        if let Some(expected) = audited_hash(&model.id) {
            let file = model.files.iter().find(|f| f.name == "model.onnx").unwrap();
            assert_eq!(file.sha256, expected, "Review changed graph {}", model.id);
            count += 1;
        }
    }
    assert_eq!(count, 8);
    assert!(audited_hash("unreviewed-model").is_none());
}
