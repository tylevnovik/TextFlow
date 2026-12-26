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
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(f64::from(*b)),
        _ => v.as_f64(),
    }
    .filter(|x| x.is_finite())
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
    rhs: Option<f64>,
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
    pub(super) fn new(op: &'a Operator, values: &[Value]) -> Self {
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
