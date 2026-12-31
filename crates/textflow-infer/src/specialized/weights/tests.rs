use super::*;
use rten_onnx::onnx::{AttributeProto, GraphProto, NodeProto, TensorProto};
use std::cell::RefCell;

fn tensor(name: &str, dtype: DataType, shape: &[i64], raw: Vec<u8>) -> TensorProto {
    TensorProto {
        name: Some(name.into()),
        dims: shape.to_vec(),
        data_type: Some(dtype),
        raw_data: Some(RefCell::new(raw)),
        ..Default::default()
    }
}

fn quantized(base: &str, dtype: DataType, zero: i32, scales: &[f32]) -> Vec<TensorProto> {
    let dims = if scales.len() == 1 {
        vec![]
    } else {
        vec![scales.len() as i64]
    };
    vec![
        TensorProto {
            name: Some(format!("{base}_scale")),
            dims: dims.clone(),
            data_type: Some(DataType::FLOAT),
            float_data: scales.to_vec(),
            ..Default::default()
        },
        TensorProto {
            name: Some(format!("{base}_zero_point")),
            dims,
            data_type: Some(dtype),
            int32_data: vec![zero; scales.len()],
            ..Default::default()
        },
    ]
}

fn loader(tensors: Vec<TensorProto>, nodes: Vec<NodeProto>, quantized: bool) -> Weights {
    let graph = Graph::index(GraphProto {
        initializer: tensors,
        node: nodes,
        ..Default::default()
    })
    .unwrap();
    Weights { graph, quantized }
}

#[test]
fn embedding_rows_check_indices_and_decode_with_original_zero() {
    let key = "roberta.embeddings.word_embeddings.weight";
    let mut tensors = quantized(key, DataType::UINT8, 120, &[0.5]);
    tensors.push(tensor(
        &format!("{key}_quantized"),
        DataType::UINT8,
        &[2, 2],
        vec![0, 255, 119, 122],
    ));
    let w = loader(tensors, vec![], true);
    let word = w.embedding("word", 2).unwrap();
    assert_eq!(word.data.len(), 4);
    let mut out = [0.; 2];
    word.row(1, &mut out).unwrap();
    assert_eq!(out, [-0.5, 1.]);
    word.row(0, &mut out).unwrap();
    assert_eq!(out, [-60., 67.5]);
    assert!(word.row(2, &mut out).is_err());
    assert!(word.row(usize::MAX, &mut out).is_err());
    assert!(word.row(0, &mut [0.]).is_err());
    assert!(w.embedding("word", 2).is_err());
}

#[test]
fn fp32_embedding_decodes_little_endian_rows() {
    let raw = [1.0f32, 2., 3., -0.25]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let t = tensor(
        "embeddings.position_embeddings.weight",
        DataType::FLOAT,
        &[2, 2],
        raw,
    );
    let w = loader(vec![t], vec![], false);
    let mut row = [0.; 2];
    w.embedding("position", 2)
        .unwrap()
        .row(1, &mut row)
        .unwrap();
    assert_eq!(row, [3., -0.25]);
}

fn projection(op: &str, rhs: &str) -> NodeProto {
    NodeProto {
        name: Some(format!("/bert/encoder/layer.0/attention/self/key/{op}")),
        op_type: Some(op.into()),
        input: vec!["x".into(), rhs.into()],
        ..Default::default()
    }
}
const KEY: &str = "encoder.layer.0.attention.self.key";

#[test]
fn resolve_rhs_by_node_and_respect_transposed_gemm() {
    let raw: Vec<_> = (1..=6).flat_map(|x| (x as f32).to_le_bytes()).collect();
    let tensor = tensor("onnx::MatMul_40", DataType::FLOAT, &[2, 3], raw);
    let matmul = projection("MatMul", "onnx::MatMul_40");
    let activation = projection("MatMul", "transposed_key");
    let w = loader(vec![tensor.clone()], vec![activation, matmul], false);
    let Matrix::F32(v) = w.linear(KEY, 2, 3).unwrap() else {
        panic!()
    };
    assert_eq!(v, [1., 4., 2., 5., 3., 6.]);
    let mut gemm = projection("Gemm", "onnx::MatMul_40");
    gemm.attribute.push(AttributeProto {
        name: Some("transB".into()),
        i: Some(1),
        ..Default::default()
    });
    let w = loader(vec![tensor], vec![gemm], false);
    let Matrix::F32(v) = w.linear(KEY, 3, 2).unwrap() else {
        panic!()
    };
    assert_eq!(v, [1., 2., 3., 4., 5., 6.]);
}

#[test]
fn reject_unreviewed_gemm_layouts() {
    let mut node = projection("Gemm", "a");
    let accepted = |projection: &NodeProto| {
        Graph::index(GraphProto {
            initializer: vec![tensor("a", DataType::FLOAT, &[1, 1], vec![0; 4])],
            node: vec![projection.clone()],
            ..Default::default()
        })
        .is_ok()
    };
    assert!(!accepted(&node));
    node.attribute.push(AttributeProto {
        name: Some("transB".into()),
        i: Some(1),
        ..Default::default()
    });
    assert!(accepted(&node));
    node.attribute.push(AttributeProto {
        name: Some("alpha".into()),
        f: Some(0.25),
        ..Default::default()
    });
    assert!(!accepted(&node));
}

fn int8_linear(dtype: DataType, zero: i32, scales: &[f32], last: u8) -> Result<Matrix> {
    let mut tensors = quantized("a", dtype, zero, scales);
    tensors.push(tensor(
        "a_quantized",
        dtype,
        &[3, 2],
        vec![0, 127, 1, 2, 128, last],
    ));
    let w = loader(
        tensors,
        vec![projection("MatMulInteger", "a_quantized")],
        true,
    );
    w.linear(KEY, 3, 2)
}

#[test]
fn preserve_unsigned_channels_and_broadcast_scalar_scales() {
    let Matrix::I8 { codes, scales } =
        int8_linear(DataType::UINT8, 127, &[0.25, 0.5], 254).unwrap()
    else {
        panic!()
    };
    assert_eq!(codes, [-127, -126, 1, 0, -125, 127]);
    assert_eq!(scales, [0.25, 0.5]);
    let Matrix::I8 { codes, scales } = int8_linear(DataType::INT8, 0, &[0.125], 255).unwrap()
    else {
        panic!()
    };
    assert_eq!(codes, [0, 1, -128, 127, 2, -1]);
    assert_eq!(scales, [0.125, 0.125]);
    assert!(int8_linear(DataType::UINT8, 127, &[1.], 255).is_err());
    assert!(int8_linear(DataType::INT8, 1, &[1.], 0).is_err());
    assert!(int8_linear(DataType::INT8, 0, &[0.], 0).is_err());
    assert!(int8_linear(DataType::INT8, 0, &[f32::NAN], 0).is_err());
    assert!(int8_linear(DataType::INT8, 0, &[1., 2., 3.], 0).is_err());
}

#[test]
fn transpose_handles_partial_bands() {
    let src: Vec<usize> = (0..73 * 5).collect();
    let result = transpose(&src, 5, |v| v);
    for i in 0..73 {
        for j in 0..5 {
            assert_eq!(result[j * 73 + i], i * 5 + j);
        }
    }
}

#[test]
fn concurrent_layers_cannot_take_the_same_tensor_twice() {
    let w = loader(
        vec![tensor("shared", DataType::FLOAT, &[1], vec![0; 4])],
        vec![],
        false,
    );
    let read = || w.vector("shared", 1).ok();
    let (a, b) = std::thread::scope(|s| {
        let other = s.spawn(read);
        (read(), other.join().unwrap())
    });
    assert_ne!(a.is_some(), b.is_some());
    assert_eq!(a.or(b).unwrap(), [0.]);
}

#[test]
fn reject_missing_duplicate_external_and_invalid_lengths() {
    let t = tensor("x", DataType::FLOAT, &[2], vec![0; 4]);
    let w = loader(vec![t.clone()], vec![], false);
    assert!(w.vector("x", 1).is_err());
    let w = loader(vec![t.clone()], vec![], false);
    assert!(w.vector("x", 2).is_err());
    assert!(w.vector("missing", 2).is_err());
    assert!(w.linear("missing", 1, 2).is_err());
    let mut graph = GraphProto {
        initializer: vec![t.clone(), t],
        ..Default::default()
    };
    assert!(Graph::index(graph.clone()).is_err());
    graph.initializer.pop();
    graph.initializer[0].data_location = Some(rten_onnx::onnx::DataLocation::EXTERNAL);
    assert!(Graph::index(graph).is_err());
}

/// Exercise the same loader used for CPU packing and GPU slab offsets.
#[test]
fn encoder_layout_combines_kvq_and_separates_only_the_last_cls_query() {
    use super::super::layout::{Layer, Profile};
    let profile = Profile {
        width: 1,
        heads: 1,
        depth: 2,
        roberta: false,
        cls: true,
        scale_qk: false,
        quantize: false,
    };
    let fixture = || {
        let mut tensors = Vec::new();
        let mut nodes = Vec::new();
        for index in 0..2 {
            let base = format!("encoder.layer.{index}");
            for (path, input, output, v) in [
                ("attention.self.key", 1, 1, 2f32),
                ("attention.self.value", 1, 1, 3.),
                ("attention.self.query", 1, 1, 4.),
                ("attention.output.dense", 1, 1, 5.),
                ("intermediate.dense", 1, 4, 6.),
                ("output.dense", 4, 1, 7.),
            ] {
                let name = format!("{base}.{path}");
                let key = format!("{name}.weight");
                tensors.push(tensor(
                    &key,
                    DataType::FLOAT,
                    &[input, output],
                    v.to_le_bytes().repeat((input * output) as usize),
                ));
                tensors.push(tensor(
                    &format!("{name}.bias"),
                    DataType::FLOAT,
                    &[output],
                    (-v).to_le_bytes().repeat(output as usize),
                ));
                nodes.push(NodeProto {
                    name: Some(format!("/{name}/MatMul")),
                    op_type: Some("MatMul".into()),
                    input: vec!["x".into(), key],
                    ..Default::default()
                });
            }
            for path in ["attention.output", "output"] {
                for param in ["weight", "bias"] {
                    tensors.push(tensor(
                        &format!("{base}.{path}.LayerNorm.{param}"),
                        DataType::FLOAT,
                        &[1],
                        1f32.to_le_bytes().to_vec(),
                    ));
                }
            }
        }
        loader(tensors, nodes, false)
    };
    for cls in [true, false] {
        let w = fixture();
        for i in 0..profile.depth {
            let layer = Layer::load(&w, Profile { cls, ..profile }, i, Ok).unwrap();
            assert_eq!(layer.up.bias.len(), 4);
            assert_eq!(layer.down.input, 4);
            let Matrix::F32(kvq) = layer.projection.matrix else {
                unreachable!()
            };
            if cls && i == 1 {
                assert_eq!(kvq, [2., 3.]);
                assert_eq!(layer.projection.bias, [-2., -3.]);
                assert_eq!(layer.query.unwrap().bias, [-4.]);
            } else {
                assert_eq!(kvq, [2., 3., 4.]);
                assert_eq!(layer.projection.bias, [-2., -3., -4.]);
                assert!(layer.query.is_none());
            }
            assert!(Layer::load(&w, profile, i, Ok).is_err());
        }
    }
}
