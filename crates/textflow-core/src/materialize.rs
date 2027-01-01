//! Incremental checks for the SQLite projection. Read the system budget
//! once per stream. Count retained payloads without cloning or serializing
//! them, and leave changes in other processes to the shared live guard.
use serde_json::Value;
use textflow_compute::{Document, Rule};

fn json_heap(value: &Value) -> u64 {
    match value {
        Value::String(s) => s.capacity() as u64,
        Value::Array(a) => a
            .iter()
            .fold((a.capacity() * size_of::<Value>()) as u64, |n, v| {
                n.saturating_add(json_heap(v))
            }),
        Value::Object(m) => m.iter().fold(0u64, |n, (k, v)| {
            n.saturating_add(size_of::<(String, Value)>() as u64)
                .saturating_add(k.capacity() as u64)
                .saturating_add(json_heap(v))
        }),
        _ => 0,
    }
}

/// Both SQLite paths populate owned strings and metadata, never a token array.
pub(crate) fn document_heap(d: &Document) -> u64 {
    [d.title.as_ref(), d.source.as_ref(), d.institution.as_ref()]
        .into_iter()
        .flatten()
        .fold(d.doc_id.capacity() as u64, |n, s| {
            n.saturating_add(s.capacity() as u64)
        })
        .saturating_add(
            d.raw_text
                .as_ref()
                .map_or(0, |s| s.len() as u64 + 2 * size_of::<usize>() as u64),
        )
        .saturating_add(json_heap(&d.metadata))
}

pub(crate) fn rule_heap(r: &Rule) -> u64 {
    (r.id.capacity() as u64)
        .saturating_add(r.source.capacity() as u64)
        .saturating_add(r.target.as_ref().map_or(0, String::capacity) as u64)
}

/// Allow for the transient old and new buffers at a growth boundary.
/// A rule vector also needs a contiguous Arc slice on completion.
pub(crate) fn backing<T>(len: usize, cap: usize, into_arc: bool) -> u64 {
    let after = if len == cap {
        cap.saturating_mul(2).max(4)
    } else {
        cap
    };
    let transient = if into_arc {
        len.saturating_add(1)
    } else if len == cap {
        cap
    } else {
        0
    };
    (after as u64)
        .saturating_add(transient as u64)
        .saturating_mul(size_of::<T>() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_large_nested_fields_even_with_empty_text() {
        let doc = Document {
            title: Some("a".repeat(3000)),
            institution: Some("c".repeat(5000)),
            metadata: serde_json::json!({"extra":[{"b":"中".repeat(8000)}]}),
            ..Default::default()
        };
        assert!(document_heap(&doc) >= 32_000);
        assert_eq!(backing::<u64>(4, 4, false), 12 * 8);
        assert_eq!(backing::<u64>(5, 8, true), 14 * 8);
    }
}
