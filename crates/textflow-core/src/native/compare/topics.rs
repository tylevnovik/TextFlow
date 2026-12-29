//! Compare topics within the same historical workflow node. Topic numbers
//! are local to each fit and must never be used as cross-run identities.
mod load;
#[cfg(test)]
mod tests;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use textflow_compute::match_topics;

type Calendar = BTreeMap<Option<i64>, i64>;

struct Topic {
    id: usize,
    label: String,
    locked: bool,
    terms: HashSet<String>,
    // Keep the ranked prefix for inspection, not for scoring.
    preview: Vec<String>,
    years: Calendar,
}

impl Topic {
    fn overlap(&self, other: &Self) -> (usize, usize) {
        let common = self.terms.intersection(&other.terms).count();
        (common, self.terms.len() + other.terms.len() - common)
    }

    fn describe(&self, calendar: Option<&Calendar>) -> Value {
        json!({
            "topic_id":self.id,"topic_label":self.label,"label_locked":self.locked,
            "terms":self.preview,"term_count":self.terms.len(),
            "document_count":calendar.map(|_| self.years.values().sum::<i64>()),
            "undated":calendar.map(|_| self.years.get(&None).copied().unwrap_or(0))
        })
    }
}

#[derive(Default)]
struct Branch {
    meta: Value,
    topics: Vec<Topic>,
    calendar: Option<Calendar>,
}

// A same-label double lock is an explicit decision, even with zero shared
// terms. Reserve both ends first, then optimize the entire remaining matrix.
fn align(left: &[Topic], right: &[Topic]) -> Vec<Option<usize>> {
    let locked: Vec<_> = left
        .iter()
        .map(|a| {
            right
                .iter()
                .position(|b| a.locked && b.locked && a.label == b.label)
        })
        .collect();
    let scores = left
        .iter()
        .enumerate()
        .map(|(i, a)| {
            right
                .iter()
                .enumerate()
                .map(|(j, b)| {
                    if locked[i].is_some() || locked.contains(&Some(j)) || (a.locked && b.locked) {
                        return 0.;
                    }
                    let (shared, union) = a.overlap(b);
                    shared as f64 / union as f64
                })
                .collect()
        })
        .collect::<Vec<_>>();
    locked
        .into_iter()
        .zip(match_topics(&scores))
        .map(|(a, b)| a.or(b))
        .collect()
}

fn count(
    topic: Option<&Topic>,
    calendar: Option<&Calendar>,
    year: i64,
) -> (Option<i64>, Option<i64>) {
    let Some((topic, total)) = topic.zip(calendar.and_then(|c| c.get(&Some(year)))) else {
        return (None, None);
    };
    // Only a year represented elsewhere in this fit supports a real zero.
    (
        Some(topic.years.get(&Some(year)).copied().unwrap_or(0)),
        Some(*total),
    )
}

fn pair(a: &Branch, i: Option<usize>, b: &Branch, j: Option<usize>) -> Value {
    let (left, right) = (i.map(|n| &a.topics[n]), j.map(|n| &b.topics[n]));
    let mut value = json!({
        "left":left.map(|t| t.describe(a.calendar.as_ref())),
        "right":right.map(|t| t.describe(b.calendar.as_ref())),
        "basis":"unmatched","similarity":null
    });
    if let Some((x, y)) = left.zip(right) {
        let (shared, union) = x.overlap(y);
        value["basis"] = if x.locked && y.locked {
            "locked"
        } else {
            "jaccard"
        }
        .into();
        value["similarity"] = (shared as f64 / union as f64).into();
        value["shared_count"] = shared.into();
        value["union_count"] = union.into();
    }
    let years = left
        .iter()
        .chain(&right)
        .flat_map(|t| t.years.keys().flatten().copied())
        .collect::<BTreeSet<_>>();
    value["years"] = Value::Array(
        years
            .into_iter()
            .map(|year| {
                let (l, nl) = count(left, a.calendar.as_ref(), year);
                let (r, nr) = count(right, b.calendar.as_ref(), year);
                json!({"year":year,"left":l,"right":r,"delta":l.zip(r).map(|(x,y)| y-x),
            "left_total":nl,"right_total":nr})
            })
            .collect(),
    );
    value
}

fn difference(node: &str, a: &Branch, b: &Branch) -> Value {
    let available = !a.topics.is_empty() && !b.topics.is_empty();
    let mut result = json!({"node_id":node, "left":a.meta,"right":b.meta,"available":available});
    if available {
        let matches = align(&a.topics, &b.topics);
        let matched = matches.iter().flatten().count();
        let mut pairs = matches
            .iter()
            .enumerate()
            .map(|(i, &j)| pair(a, Some(i), b, j))
            .collect::<Vec<_>>();
        for j in 0..b.topics.len() {
            if !matches.contains(&Some(j)) {
                pairs.push(pair(a, None, b, Some(j)));
            }
        }
        result["matched"] = matched.into();
        result["pairs"] = Value::Array(pairs);
    }
    result
}

pub(super) fn compare(db: Option<&Connection>, left: &Value, right: &Value) -> Vec<Value> {
    let a = load::nodes(left);
    let b = load::nodes(right);
    a.union(&b)
        .map(|node| {
            let first = load::branch(db, left, node, a.contains(node));
            let last = load::branch(db, right, node, b.contains(node));
            difference(node, &first, &last)
        })
        .collect()
}
