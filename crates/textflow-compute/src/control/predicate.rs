use crate::numeric::Numeric;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) fn field<'a>(row: &'a Value, name: &str) -> &'a Value {
    if let Some(v) = row.get(name) {
        return v;
    }
    let mut next = row;
    for part in name.split('.') {
        let Some(value) = next.get(part) else {
            return &row["extra_metadata"][name];
        };
        next = value;
    }
    next
}
fn number(v: &Value) -> Option<Numeric> {
    match v {
        Value::Bool(b) => Some(Numeric::Integer(i128::from(*b))),
        _ => Numeric::read(v),
    }
}
fn text(v: &Value) -> String {
    match v {
        Value::Bool(true) => String::from("True"),
        Value::Bool(false) => String::from("False"),
        _ => textflow_files::value_text(v),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    #[default]
    In,
    NotIn,
    Contains,
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
}

// The result gate receives a numeric threshold from Studio. JSON preserves
// 0 and 0.0 as different spellings, but they denote the same measurement.
impl Operator {
    pub(super) fn accepts_metric(&self, observed: &Value, threshold: &Value) -> bool {
        if observed.is_null() {
            return false;
        }
        if threshold.is_number() && matches!(self, Self::Eq | Self::Neq) {
            let Some((x, y)) = Numeric::read(observed).zip(Numeric::read(threshold)) else {
                return false;
            };
            return (x == y) == matches!(self, Self::Eq);
        }
        // String thresholds in saved requests and row-level condition routing
        // preserve identifiers, including leading zeros.
        Predicate::new(self, std::slice::from_ref(threshold)).matches(observed)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Condition {
    pub source_kind: String,
    pub field: String,
    pub operator: Operator,
    pub values_text: String,
    pub values: Vec<Value>,
    pub value: Value,
}

pub(crate) struct Predicate<'a> {
    op: &'a Operator,
    labels: Vec<String>,
    members: HashSet<String>,
    rhs: Option<Numeric>,
}
impl Condition {
    pub(crate) fn compile(&self) -> Result<Predicate<'_>> {
        ensure!(!self.field.trim().is_empty(), "请填写条件路由的比较字段");
        let mut values = self
            .values
            .iter()
            .filter(|v| !text(v).trim().is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if values.is_empty() {
            if self.value.is_null() || self.value == "" {
                values.extend(
                    self.values_text
                        .split([',', '\n', '，'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(Value::from),
                );
            } else {
                values.push(self.value.clone());
            }
        }
        Ok(Predicate::new(&self.operator, &values))
    }
    pub(crate) fn summary(
        &self,
        test: &Predicate<'_>,
        hit: usize,
        miss: usize,
        corpus: bool,
    ) -> Value {
        let total = hit + miss;
        json!({"source_kind":self.source_kind,"field":self.field,"operator":self.operator,
            "values":test.labels,"matched_count":hit,"unmatched_count":miss,"corpus_input_count":if corpus {total} else {0},
            "table_input_count": if corpus {0} else {total}})
    }
}
impl<'a> Predicate<'a> {
    fn new(op: &'a Operator, values: &[Value]) -> Self {
        let labels = values
            .iter()
            .map(text)
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        let rhs = values.first().and_then(number);
        let members = labels.iter().cloned().collect();
        Self {
            op,
            labels,
            members,
            rhs,
        }
    }
    pub(crate) fn matches(&self, v: &Value) -> bool {
        use Operator::*;
        match self.op {
            In => self.members.contains(&text(v)),
            NotIn => !self.members.contains(&text(v)),
            Eq | Neq => {
                (text(v) == self.labels.first().map_or("", String::as_str)) == matches!(self.op, Eq)
            }
            Contains => {
                let cell = text(v);
                self.labels.iter().any(|s| cell.contains(s))
            }
            op => {
                let Some((x, y)) = number(v).zip(self.rhs) else {
                    return false;
                };
                match op {
                    Gt => x > y,
                    Gte => x >= y,
                    Lt => x < y,
                    Lte => x <= y,
                    _ => unreachable!(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CorpusProgram, TableStep, Tables};

    #[test]
    fn large_integers_in_corpus_filter_and_both_router_outputs() -> Result<()> {
        let base = 1_u64 << 53;
        let input = json!([
            {"doc_id":"a","metadata":{"n":base}},
            {"doc_id":"b","metadata":{"n":base + 1}},
            {"doc_id":"c","metadata":{"n":base + 2}},
            {"doc_id":"missing"}
        ]);
        let cfg = json!({"field":"n","operator":"gt","values_text":base.to_string()});
        for (action, unmatched, expected) in [
            (
                json!({"step":"process","config":{"step":"filter_by_metadata","config":cfg}}),
                false,
                ["b", "c"],
            ),
            (
                json!({"step":"conditional_router","config":cfg}),
                false,
                ["b", "c"],
            ),
            (
                json!({"step":"conditional_router","config":cfg}),
                true,
                ["a", "missing"],
            ),
        ] {
            let graph: CorpusProgram = serde_json::from_value(json!({
                "root":"input", "stages":[{"id":"test","inputs":[{"node":"input"}],"action":action}],
                "output":{"node":"test","unmatched":unmatched}
            }))?;
            let mut docs = serde_json::from_value(input.clone())?;
            graph.run(
                &mut docs,
                &mut Tables::default(),
                &mut Default::default(),
                true,
                &Default::default(),
            )?;
            assert_eq!(
                docs.iter().map(|d| d.doc_id.as_str()).collect::<Vec<_>>(),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn large_integers_in_table_router_and_metric_gate() -> Result<()> {
        let base = -(1_i64 << 53);
        let mut tables = Tables::default();
        let hit = json!({"n":(base - 1).to_string()});
        let miss = json!({"n":base});
        tables
            .extra
            .insert("records", vec![hit.clone(), miss.clone(), json!({})]);
        let step: TableStep = serde_json::from_value(json!({
            "inputs":{"table_in":"records"},
            "action":{"step":"conditional_router","config":{"field":"n","operator":"lt","value":base}}
        }))?;
        step.run(
            &mut tables,
            &mut Default::default(),
            true,
            &Default::default(),
        )?;
        assert_eq!(tables.extra["matched_table"], [hit]);
        assert_eq!(tables.extra["unmatched_table"], [miss, json!({})]);
        assert!(Operator::Gt.accepts_metric(&json!(u64::MAX), &json!(u64::MAX - 1)));
        assert!(!Operator::Gte.accepts_metric(&json!(i64::MIN), &json!(i64::MIN + 1)));
        Ok(())
    }
}
