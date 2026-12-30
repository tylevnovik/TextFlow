use super::*;
use crate::{result_base, retrieval};

// Verify the immutable record before reading. Neither today's table nor an
// unverified, short preview is a substitute for a missing historical ranking.
fn load(db: &rusqlite::Connection, artifact: &Value, count: usize) -> Option<Value> {
    let id = artifact["artifact_id"].as_str()?;
    let meta = ProjectSource::artifact_from_db(db, id, Some(10)).ok()?;
    if count > 256
        || ["run_id", "node_id", "row_count", "kind"]
            .iter()
            .any(|k| meta[*k] != artifact[*k])
    {
        return None;
    }
    if rows(&meta["rows"]).len() >= count.min(10) {
        return Some(meta["rows"].clone());
    }
    let values = ProjectSource::artifact_from_db(db, id, None).ok()?;
    (values.as_array()?.len() == count).then_some(values)
}

fn rankings(db: Option<&rusqlite::Connection>, run: &Value) -> Vec<Value> {
    rows(&run["artifacts"])
        .iter()
        .filter(|a| {
            a["kind"] == "table"
                && a["run_id"] == run["run_id"]
                && retrieval::is_search(field(a, "result_key"))
        })
        .map(|a| {
            let key = field(a, "result_key");
            let count = a["row_count"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok());
            let records = db.and_then(|conn| count.and_then(|n| load(conn, a, n)));
            let mut v = retrieval::ranking(
                &run["execution_plan"],
                key,
                count.unwrap_or(0),
                rows(records.as_ref().unwrap_or(&Value::Null)),
            );
            if records.is_none() {
                v["hits"] = Value::Null;
            }
            v["node_id"] = a["node_id"].clone();
            v
        })
        .collect()
}

// Prefer stable graph identities: an edited query must remain comparable
// even after a branch was inserted or removed and its result key changed.
fn pair(left: Vec<Value>, mut right: Vec<Value>) -> Vec<Value> {
    let mut pairs = vec![];
    for a in left {
        let matching = right.iter().position(|b| {
            result_base(field(&a, "key")) == result_base(field(b, "key"))
                && if !field(&a, "node_id").is_empty() {
                    a["node_id"] == b["node_id"]
                } else {
                    a["key"] == b["key"]
                }
        });
        let b = matching.map(|i| right.remove(i));
        pairs.push(json!({"left":a,"right":b}));
    }
    pairs.extend(right.into_iter().map(|b| json!({"left":null,"right":b})));
    pairs
}

pub(super) fn compare(
    db: Option<&rusqlite::Connection>,
    left: &Value,
    right: &Value,
) -> Vec<Value> {
    pair(rankings(db, left), rankings(db, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_query_follows_its_node_across_removed_and_new_branches() {
        let table = |id, key, query| json!({"node_id":id,"key":key,"query":query});
        let pairs = pair(
            vec![
                table("gone", "semantic_search", "a"),
                table("q", "semantic_search__2", "b"),
            ],
            vec![
                table("q", "semantic_search", "c"),
                table("new", "semantic_rerank", "c"),
            ],
        );
        assert_eq!(pairs.len(), 3);
        assert!(pairs[0]["right"].is_null());
        assert_eq!(pairs[1]["left"]["query"], "b");
        assert_eq!(pairs[1]["right"]["query"], "c");
        assert!(pairs[2]["left"].is_null());
    }
}
