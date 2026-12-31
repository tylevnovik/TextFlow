//! Optional exact row counts accompanying a comparison of two archived runs.
//! The operation owns its query. An observer can only supply a missing one.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RowMatch<'a> {
    pub table: &'a str,
    pub column: &'a str,
    pub value: &'a str,
}

impl<'a> RowMatch<'a> {
    pub fn supply_if_absent(self, request: &mut Value) {
        if let Some(fields) = request.as_object_mut() {
            fields.entry("match_rows").or_insert_with(|| json!(self));
        }
    }

    pub(crate) fn requested(payload: &'a Value) -> Option<Self> {
        Self::deserialize(payload.get("match_rows")?).ok()
    }

    /// Missing evidence or a different query cannot be interpreted as zero.
    /// Callers also verify the two run IDs before using the count.
    pub fn counts(self, comparison: &Value) -> Option<(u64, u64)> {
        let observed = comparison.get("matched_rows")?;
        let query = RowMatch::deserialize(observed.get("query")?).ok()?;
        (query == self).then_some(())?;
        Some((observed["left"].as_u64()?, observed["right"].as_u64()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUERY: RowMatch<'_> = RowMatch {
        table: "frequency_table",
        column: "term",
        value: "lens",
    };

    #[test]
    fn preexisting_selection_and_explicit_null_take_precedence() {
        let mut request = json!({"left_run_id":"a","right_run_id":"b"});
        QUERY.supply_if_absent(&mut request);
        let other = RowMatch {
            value: "mirror",
            ..QUERY
        };
        other.supply_if_absent(&mut request);
        assert_eq!(RowMatch::requested(&request), Some(QUERY));
        assert_eq!(request["left_run_id"], "a");
        request["match_rows"] = Value::Null;
        QUERY.supply_if_absent(&mut request);
        assert!(RowMatch::requested(&request).is_none());
    }

    #[test]
    fn only_counts_for_the_observed_question_qualify() {
        let mut result = json!({"matched_rows":{"query": QUERY, "left":8, "right":0}});
        assert_eq!(QUERY.counts(&result), Some((8, 0)));
        let other = RowMatch {
            table: "other",
            ..QUERY
        };
        assert_eq!(other.counts(&result), None);
        result["matched_rows"]["right"] = Value::Null;
        assert_eq!(QUERY.counts(&result), None);
        result["matched_rows"]["right"] = json!(1);
        result["matched_rows"]["query"] = Value::Null;
        assert_eq!(QUERY.counts(&result), None);
    }
}
