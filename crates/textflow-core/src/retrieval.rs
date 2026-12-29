//! Resolve the scoring scale of a saved search, including legacy
//! projects whose rows only recorded the two channels and their ranks.
use crate::{model::field, result_base};
use serde_json::{Value, json};

pub fn is_search(key: &str) -> bool {
    matches!(result_base(key), "semantic_search" | "semantic_rerank")
}

/// A secondary output must never borrow the primary query's scoring method.
pub fn audit<'a>(trace: &'a Value, key: &str) -> &'a Value {
    if !is_search(key) {
        return &Value::Null;
    }
    let ops = &trace["operations"];
    let op = trace["analysis_outputs"][key]["node_id"]
        .as_str()
        .and_then(|id| ops.get(format!("@{id}")))
        .or_else(|| ops.get(key).filter(|_| result_base(key) == key));
    let Some(op) = op else {
        return &Value::Null;
    };
    let details = &op["details"];
    let owner = match details["shared_with"].as_str() {
        Some(id) => &ops[id]["details"],
        None => details,
    };
    &owner["analysis"]["search"]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Score {
    Fusion,
    Cosine,
    Fallback,
    Unknown,
}
impl Score {
    pub fn of(row: &Value, audit: &Value) -> Self {
        let (method, data) = match row["search_method"].as_str() {
            Some(method) => (method, row),
            None => (field(audit, "method"), audit),
        };
        match method {
            "bm25_rrf" => Self::Fusion,
            "cosine" if data["hybrid_requested"] == true && data["lexical_matches"] == 0 => {
                Self::Fallback
            }
            "cosine" => Self::Cosine,
            _ => Self::Unknown,
        }
    }
}

/// Upgrade the exported presentation without overwriting any saved field
/// or inferring absent parameters from the current implementation.
pub(crate) fn describe_legacy_scores(info: &Value, records: &mut [Value]) {
    let score = Score::of(&Value::Null, info);
    let label = match score {
        Score::Fusion => "排名融合分（RRF）",
        Score::Cosine | Score::Fallback => "余弦相似度",
        Score::Unknown => return,
    };
    for record in records {
        if record.get("search_method").is_some() || !record["semantic_rank"].is_number() {
            continue;
        }
        let Some(row) = record.as_object_mut() else {
            continue;
        };
        row.insert("search_method".to_owned(), info["method"].clone());
        row.entry("score_label").or_insert_with(|| label.into());
        if score == Score::Fallback {
            row.entry("fallback_reason")
                .or_insert_with(|| "BM25 无命中，回退到余弦相似度".into());
        }
        for (key, source) in [
            ("hybrid_requested", "hybrid_requested"),
            ("lexical_matches", "lexical_matches"),
            ("bm25_k1", "k1"),
            ("bm25_b", "b"),
            ("rrf_constant", "rrf_constant"),
            ("semantic_weight", "semantic_weight"),
            ("lexical_weight", "lexical_weight"),
        ] {
            if let Some(value) = info.get(source) {
                row.entry(key).or_insert_with(|| value.clone());
            }
        }
    }
}

/// A complete first ten can be established even from a preview, but only
/// with continuous ranks starting at one and an independent total count.
pub fn ranking(trace: &Value, key: &str, count: usize, records: &[Value]) -> Value {
    let summary = audit(trace, key);
    let n = count.min(10);
    let hits = records
        .get(..n)
        .filter(|top| top.iter().enumerate().all(|(i, row)| row["rank"] == i + 1));
    let query = records
        .first()
        .and_then(|row| row.get("query"))
        .unwrap_or(&summary["query"]);
    json!({"key":key,"audit":summary,"query":query,"count":count,"hits":hits})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_search_uses_its_own_embedding_and_legacy_audit() {
        let trace = json!({"analysis_outputs":{"semantic_search__2":{"node_id":"q2"}},
        "operations":{
           "semantic_search":{"details":{"analysis":{"search":{"method":"bm25_rrf"}}}},
           "@q2":{"details":{"shared_with":"@e2"}},
           "@e2":{"details":{"analysis":{"search":{"method":"cosine","hybrid_requested":true,"lexical_matches":0}}}}
        }});
        let score = |key| Score::of(&Value::Null, audit(&trace, key));
        assert_eq!(score("semantic_search"), Score::Fusion);
        assert_eq!(score("semantic_search__2"), Score::Fallback);
        assert_eq!(score("semantic_search__3"), Score::Unknown);
        let row = json!({"search_method":"cosine","hybrid_requested":false});
        assert_eq!(
            Score::of(&row, audit(&trace, "semantic_search")),
            Score::Cosine
        );
    }

    #[test]
    fn legacy_exports_read_the_recorded_method_without_inventing_weights() {
        let info = json!({"method":"cosine","hybrid_requested":true,"lexical_matches":0,"k1":1.2});
        let existing = json!({"semantic_rank":1,"search_method":"bm25_rrf","score":0.03});
        let mut rows = [
            json!({"semantic_rank":1,"score":0.41281,"query":"旧问题"}),
            existing.clone(),
        ];
        describe_legacy_scores(&info, &mut rows);
        assert!(rows[0]["fallback_reason"].is_string());
        assert_eq!(rows[0]["score"], 0.41281);
        assert_eq!(rows[0]["query"], "旧问题");
        assert_eq!(rows[0]["bm25_k1"], 1.2);
        assert!(rows[0].get("semantic_weight").is_none());
        assert_eq!(rows[1], existing);
    }

    #[test]
    fn ranking_requires_ten_consecutive_hits_or_all_available_results() {
        let mut rows = (1..=11)
            .map(|i| json!({"rank":i,"query":"通勤"}))
            .collect::<Vec<_>>();
        let summary =
            |count, records: &[Value]| ranking(&Value::Null, "semantic_search", count, records);
        let all = summary(11, &rows);
        assert_eq!(all["hits"].as_array().unwrap().len(), 10);
        assert_eq!(all["query"], "通勤");
        assert!(summary(11, &rows[..9])["hits"].is_null());
        assert!(summary(9, &rows[..9])["hits"].is_array());
        rows.swap(2, 10);
        assert!(summary(11, &rows)["hits"].is_null());
    }
}
