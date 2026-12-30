use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<crate::Contract>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub default: Value,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Number,
    Text,
    Bool,
}
impl Kind {
    fn accepts(self, v: &Value) -> bool {
        match self {
            Self::Text => v.as_str().is_some_and(|v| v.len() <= 4096),
            Self::Number => v.is_number(),
            Self::Bool => v.is_boolean(),
        }
    }
}
fn valid(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.contains(char::is_control)
}
impl Manifest {
    pub fn validate(&self) -> Result<()> {
        ensure!(valid(&self.id) && label(&self.name), "插件编号或名称无效");
        ensure!(
            !self.version.is_empty()
                && self.version.len() <= 32
                && self
                    .version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')),
            "插件版本无效"
        );
        ensure!(
            self.description.len() <= 1024 && self.params.len() <= 16,
            "插件最多定义 16 个参数，说明限 1024 字节"
        );
        if let Some(schema) = &self.schema {
            schema.validate()?;
        }
        let mut keys = BTreeSet::new();
        for p in &self.params {
            ensure!(
                valid(&p.key) && keys.insert(&p.key) && label(&p.label),
                "插件参数重名或格式不正确"
            );
            ensure!(
                p.kind.accepts(&p.default),
                "插件参数「{}」默认值类型不正确",
                p.label
            );
        }
        Ok(())
    }
    pub fn configure(&self, params: &Value) -> Result<Value> {
        let input = params.as_object().context("插件参数须为对象")?;
        ensure!(
            input
                .keys()
                .all(|k| self.params.iter().any(|p| &p.key == k)),
            "含有未声明的插件参数"
        );
        let mut result = json!({});
        for p in &self.params {
            let v = input.get(&p.key).unwrap_or(&p.default);
            ensure!(
                p.kind.accepts(v),
                "参数「{}」的类型错误或超出长度限制",
                p.label
            );
            result[&p.key] = v.clone();
        }
        Ok(result)
    }
}
