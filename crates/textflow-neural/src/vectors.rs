//! Lossless embedding transport inside protocol 2 JSON lines.
use super::{MAX_GROUP_ROWS, Prediction, Reply, VectorMetadata};
use base64::{Engine, engine::general_purpose::STANDARD};

// BGE M3 is the widest and longest model in the catalog. The host still
// verifies the selected model's specific token limit and output shape.
const MAX_DIMENSIONS: usize = 1024;
const MAX_TOKENS: usize = 8192;

fn check_shape(rows: usize, dimensions: usize) -> Result<(), &'static str> {
    if !(1..=MAX_GROUP_ROWS).contains(&rows) || !(1..=MAX_DIMENSIONS).contains(&dimensions) {
        return Err("向量数量或维度超出范围");
    }
    Ok(())
}

impl Reply {
    /// Encode the original bits of every finite value. Skipped rows retain
    /// their metadata without adding padding or placeholder values.
    pub fn pack_vectors(rows: Vec<Prediction>, dimensions: usize) -> Result<Self, &'static str> {
        check_shape(rows.len(), dimensions)?;
        // At most 128 * 1024 * 4 bytes, bounded before multiplication.
        let count = rows.iter().filter(|r| !r.truncated).count();
        let mut bytes = Vec::with_capacity(count * dimensions * size_of::<f32>());
        let mut metadata = Vec::with_capacity(rows.len());
        for row in rows {
            let width = if row.truncated { 0 } else { dimensions };
            if !(1..=MAX_TOKENS).contains(&row.tokens)
                || !row.entities.is_empty()
                || row.values.len() != width
                || !row.values.iter().all(|x| x.is_finite())
            {
                return Err("无效的向量行或词元数");
            }
            metadata.push(VectorMetadata {
                tokens: row.tokens,
                truncated: row.truncated,
            });
            bytes.extend(row.values.into_iter().flat_map(f32::to_le_bytes));
        }
        Ok(Self::Vectors {
            dimensions,
            rows: metadata,
            values: STANDARD.encode(bytes),
        })
    }

    /// Restore ordered predictions from either wire representation.
    pub fn into_predictions(self) -> Result<Vec<Prediction>, &'static str> {
        match self {
            Self::Vectors {
                dimensions,
                rows,
                values,
            } => unpack(dimensions, rows, &values),
            Self::Predictions { rows } => {
                check_plain(&rows)?;
                Ok(rows)
            }
            _ => Err("推理程序回复类型错误"),
        }
    }
}

fn check_plain(rows: &[Prediction]) -> Result<(), &'static str> {
    if !(1..=MAX_GROUP_ROWS).contains(&rows.len()) {
        return Err("推理结果条数超出范围");
    }
    // NER produces entities instead of numeric rows. Classification and
    // embedding replies have the same width across all non-truncated rows.
    let width = rows
        .iter()
        .find(|r| !r.truncated)
        .map_or(0, |r| r.values.len());
    for row in rows {
        if !(1..=MAX_TOKENS).contains(&row.tokens) {
            return Err("无效的推理词元数");
        }
        if row.truncated {
            if !row.values.is_empty() || !row.entities.is_empty() {
                return Err("截断行不能带有推理结果");
            }
            continue;
        }
        if width > MAX_DIMENSIONS
            || row.values.len() != width
            || !row.values.iter().all(|x| x.is_finite())
        {
            return Err("推理结果维度或数值无效");
        }
        if (!row.entities.is_empty() && width != 0)
            || row.entities.len() > row.tokens
            || row
                .entities
                .iter()
                .any(|e| e.start >= e.end || e.label.is_empty() || !(0.0..=1.0).contains(&e.score))
        {
            return Err("推理结果含无效的实体标注");
        }
    }
    Ok(())
}

fn unpack(
    dimensions: usize,
    rows: Vec<VectorMetadata>,
    values: &str,
) -> Result<Vec<Prediction>, &'static str> {
    check_shape(rows.len(), dimensions)?;
    if rows.iter().any(|r| !(1..=MAX_TOKENS).contains(&r.tokens)) {
        return Err("无效的向量词元数");
    }
    let count = rows.iter().filter(|r| !r.truncated).count();
    let stride = dimensions * size_of::<f32>();
    let expected = count * stride;
    // Reject surplus data before allocating. Different padding can encode
    // different byte counts in strings of the same length, so check both.
    if base64::encoded_len(expected, true) != Some(values.len()) {
        return Err("向量编码长度不匹配");
    }
    let mut bytes = vec![0; expected];
    if STANDARD.decode_slice(values, &mut bytes) != Ok(expected) {
        return Err("无效的向量编码或字节数");
    }
    let mut vectors = bytes.chunks_exact(stride);
    let mut output = Vec::with_capacity(rows.len());
    for row in rows {
        let values = if row.truncated {
            Vec::new()
        } else {
            let bytes = vectors.next().ok_or("缺少向量数据")?;
            let values: Vec<_> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(f32::from_le_bytes)
                .collect();
            if !values.iter().all(|x| x.is_finite()) {
                return Err("向量包含非有限数值");
            }
            values
        };
        output.push(Prediction {
            values,
            entities: Vec::new(),
            tokens: row.tokens,
            truncated: row.truncated,
        });
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
