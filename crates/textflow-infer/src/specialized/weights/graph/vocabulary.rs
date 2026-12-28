//! Retain large vocabularies in the original verified allocation. The
//! standard parser otherwise copies all embedded raw tensors simultaneously.
use anyhow::{Context, Result, ensure};
use rten_onnx::{
    onnx::{GraphProto, ModelProto},
    protobuf::{DecodeMessage, OwnedValues, ProtobufError, ReadValue, ValueReader},
};
use std::{io::Cursor, ops::Range};

struct Reader<'a> {
    input: ValueReader<Cursor<&'a [u8]>>,
    word: &'a mut Option<Range<usize>>,
    threshold: usize,
}

impl ReadValue for Reader<'_> {
    type Types = OwnedValues;
    fn read_i32(&mut self) -> Result<i32, ProtobufError> {
        self.input.read_i32()
    }
    fn read_i64(&mut self) -> Result<i64, ProtobufError> {
        self.input.read_i64()
    }
    fn read_varint(&mut self) -> Result<u64, ProtobufError> {
        self.input.read_varint()
    }
    fn read_string(&mut self, len: usize) -> Result<String, ProtobufError> {
        self.input.read_string(len)
    }
    fn skip(&mut self, len: usize) -> Result<(), ProtobufError> {
        self.input.skip(len)
    }
    fn position(&self) -> u64 {
        self.input.position()
    }
    fn read_bytes(&mut self, len: usize) -> Result<Vec<u8>, ProtobufError> {
        if len < self.threshold || self.word.is_some() {
            return self.input.read_bytes(len);
        }
        let start = self.position() as usize;
        self.input.skip(len)?;
        *self.word = Some(start..self.position() as usize);
        Ok(Vec::new())
    }
}

pub(super) fn decode(verified: Vec<u8>) -> Result<GraphProto> {
    // In the audited graphs all tensors >=16 MiB are word embeddings.
    // Leave the ordinary owned decoder in place for smaller tables.
    decode_large(verified, 16 << 20)
}

fn decode_large(mut verified: Vec<u8>, threshold: usize) -> Result<GraphProto> {
    let mut word = None;
    let mut graph = ModelProto::decode(Reader {
        input: ValueReader::from_buf(verified.as_slice()),
        word: &mut word,
        threshold,
    })?
    .graph
    .context("ONNX 模型缺少计算图")?;
    if let Some(range) = word {
        let tensor = graph
            .initializer
            .iter_mut()
            .find(|x| {
                matches!(
                    x.name.as_deref().map(super::canonical),
                    Some(
                        "embeddings.word_embeddings.weight"
                            | "embeddings.word_embeddings.weight_quantized"
                    )
                )
            })
            .context("找不到已审核的词嵌入表")?;
        let raw = tensor.raw_data.as_mut().context("词嵌入表缺失")?.get_mut();
        ensure!(
            raw.is_empty() && range.end <= verified.len(),
            "未识别的大型 ONNX 参数"
        );
        // Reuse the original allocation. This memmove needs no second copy
        // of the potentially hundreds-of-megabytes vocabulary table.
        let len = range.len();
        verified.copy_within(range, 0);
        verified.truncate(len);
        verified.shrink_to_fit();
        *raw = verified;
    }
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rten_onnx::onnx::{DataType, TensorProto};
    use std::cell::RefCell;

    fn model(name: &str) -> Vec<u8> {
        let tensor = |name: &str, data: Vec<u8>| TensorProto {
            name: Some(name.into()),
            dims: vec![1, data.len() as i64],
            raw_data: Some(RefCell::new(data)),
            data_type: Some(DataType::UINT8),
            ..Default::default()
        };
        ModelProto {
            graph: Some(GraphProto {
                initializer: vec![
                    tensor("before", vec![5, 3]),
                    tensor(name, (0..16).collect()),
                    tensor("after", vec![101; 20]),
                ],
                ..Default::default()
            }),
            ..Default::default()
        }
        .write_buf()
        .unwrap()
    }

    #[test]
    fn verified_storage_retains_the_correct_bytes() {
        let data = model("roberta.embeddings.word_embeddings.weight_quantized");
        for limit in [16, 21] {
            let graph = decode_large(data.clone(), limit).unwrap();
            let bytes: Vec<_> = graph
                .initializer
                .into_iter()
                .map(|t| t.raw_data.unwrap().into_inner())
                .collect();
            assert_eq!(bytes, [vec![5, 3], (0..16).collect(), vec![101; 20]]);
        }
        assert!(decode_large(data, 17).is_err());
        assert!(decode_large(model("other"), 16).is_err());
    }
}
