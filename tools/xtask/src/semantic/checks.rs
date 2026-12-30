use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

fn norm(vector: &[f64]) -> Result<f64> {
    ensure!(
        vector.iter().all(|n| n.is_finite()),
        "non-finite vector component"
    );
    let length = vector.iter().copied().fold(0.0_f64, f64::hypot);
    ensure!(length.is_finite(), "non-finite vector norm");
    ensure!(length > 0., "zero vector");
    Ok(length)
}

pub fn cosine(left: &[f64], right: &[f64]) -> Result<f64> {
    ensure!(left.len() == right.len(), "cosine dimensions");
    let (a, b) = (norm(left)?, norm(right)?);
    // Normalize before multiplying even for nearly unit-length f32 vectors.
    let dot = left
        .iter()
        .zip(right)
        .map(|(x, y)| (x / a) * (y / b))
        .sum::<f64>();
    ensure!(dot.is_finite(), "non-finite cosine");
    Ok(dot.clamp(-1., 1.))
}

pub(super) fn doc_ids(rows: &[Value]) -> Result<HashSet<&str>> {
    rows.iter()
        .map(|row| {
            row["doc_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .context("missing document ID")
        })
        .collect()
}

pub(super) fn vector(row: &Value) -> Result<Vec<f64>> {
    serde_json::from_str(row["vector"].as_str().context("missing embedding vector")?)
        .context("invalid embedding vector")
}

pub fn verify_embeddings(
    rows: &[Value],
    model: &str,
    dimensions: usize,
    docs: &[Value],
) -> Result<()> {
    ensure!(doc_ids(rows)? == doc_ids(docs)?, "unmatched embeddings");
    for row in rows {
        let values = vector(row)?;
        ensure!(
            row["model"] == model && row["dimensions"] == dimensions && values.len() == dimensions,
            "embedding dimensions"
        );
        ensure!((norm(&values)? - 1.).abs() < 1e-5, "non-unit vector");
    }
    Ok(())
}

pub fn check_entity_offsets(rows: &[Value], docs: &[Value]) -> Result<()> {
    let mut texts = HashMap::new();
    for doc in docs {
        let id = doc["doc_id"].as_str().context("missing document ID")?;
        texts.insert(
            id,
            doc["raw_text"].as_str().context("missing document text")?,
        );
    }
    for row in rows {
        let offset = |key: &str| {
            row[key]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .context("missing entity offset")
        };
        let (start, end) = (offset("start_byte")?, offset("end_byte")?);
        let text = texts
            .get(
                row["doc_id"]
                    .as_str()
                    .context("missing entity document ID")?,
            )
            .context("unknown entity document")?;
        let entity = row["entity"].as_str().context("missing entity")?;
        // str::get checks bounds and UTF-8 boundaries before slicing.
        ensure!(
            start < end
                && text.get(start..end) == Some(entity)
                && row["score"]
                    .as_f64()
                    .is_some_and(|n| (0.0..=1.).contains(&n)),
            "invalid entity offsets or score"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn utf8_entity_offsets_after_a_non_bmp_character() -> Result<()> {
        let docs = [json!({"doc_id":"d","raw_text":"🚆 李明"})];
        let row = json!({"doc_id":"d","entity":"李明","start_byte":5,"end_byte":11,"score":0.9});
        check_entity_offsets(std::slice::from_ref(&row), &docs)?;
        for (key, value) in [
            ("start_byte", json!(3)),
            ("end_byte", json!(15)),
            ("score", json!(1.1)),
            ("doc_id", json!("missing")),
        ] {
            let mut invalid = row.clone();
            invalid[key] = value;
            assert!(check_entity_offsets(&[invalid], &docs).is_err());
        }
        Ok(())
    }

    #[test]
    fn cosine_normalizes_and_rejects_invalid_vectors() -> Result<()> {
        assert_eq!(cosine(&[1.0000002, 0.], &[1.0000003, 0.])?, 1.);
        assert_eq!(cosine(&[0., 1.], &[0., -3.])?, -1.);
        assert_eq!(cosine(&[0., 1.], &[1., 0.])?, 0.);
        for invalid in [&[0., 0.][..], &[1., f64::NAN], &[0., f64::INFINITY], &[1.]] {
            assert!(cosine(&[1., 0.], invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn multiple_units_must_share_the_model_and_have_unit_length() -> Result<()> {
        let docs = [json!({"doc_id":"a"})];
        let row = json!({"doc_id":"a","vector":"[0.6,0.8]","dimensions":2,"model":"x"});
        verify_embeddings(&[row.clone(), row.clone()], "x", 2, &docs)?;
        for (key, value) in [
            ("doc_id", json!("b")),
            ("model", json!("z")),
            ("vector", json!("[1,1]")),
            ("vector", json!("[1,null]")),
            ("dimensions", json!(3)),
        ] {
            let mut invalid = row.clone();
            invalid[key] = value;
            assert!(verify_embeddings(&[invalid], "x", 2, &docs).is_err());
        }
        Ok(())
    }
}
