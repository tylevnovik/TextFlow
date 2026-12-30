//! Optional v1 metadata. An input is a required subset, an output is the
//! complete ordered schema. A declared role is a hint, never a permission to
//! infer a research question, read another table, or skip execution.
use crate::MAX_COLUMNS;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    #[serde(default)]
    pub input: Vec<Column>,
    pub output: Vec<Column>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deterministic: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub key: String,
    pub kind: ColumnKind,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKind {
    Text,
    Number,
    Integer,
    Bool,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Id,
    DocumentId,
    Term,
    Label,
    Weight,
    Count,
    Score,
    Year,
    Group,
    Source,
    Target,
    Value,
}
impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Id => "标识",
            Self::DocumentId => "文档编号",
            Self::Term => "词项",
            Self::Label => "标签",
            Self::Weight => "权重",
            Self::Count => "计数",
            Self::Score => "分数",
            Self::Year => "年份",
            Self::Group => "分组",
            Self::Source => "起点",
            Self::Target => "终点",
            Self::Value => "值",
        }
    }
    fn compatible(self, kind: ColumnKind) -> bool {
        use ColumnKind::*;
        match self {
            Self::Term => kind == Text,
            Self::Weight | Self::Score => matches!(kind, Number | Integer),
            Self::Count | Self::Year => kind == Integer,
            Self::Id | Self::DocumentId | Self::Source | Self::Target | Self::Group => {
                matches!(kind, Text | Integer)
            }
            Self::Label | Self::Value => true,
        }
    }
}
impl ColumnKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "文本",
            Self::Number => "数值",
            Self::Integer => "整数",
            Self::Bool => "开关",
        }
    }
    fn accepts(self, v: &Value) -> bool {
        match self {
            Self::Text => v.is_string(),
            Self::Number => v.is_number(),
            Self::Integer => v.is_i64() || v.is_u64(),
            Self::Bool => v.is_boolean(),
        }
    }
}
impl Column {
    pub fn describe(&self) -> String {
        let mut parts = vec![self.kind.label()];
        if let Some(role) = self.role {
            parts.push(role.label());
        }
        if let Some(unit) = self.unit.as_deref() {
            parts.push(unit);
        }
        if self.nullable {
            parts.push("可空");
        }
        format!("{}（{}）", self.key, parts.join(" · "))
    }
}
impl Contract {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(!self.output.is_empty(), "插件声明的输出列不能为空");
        for (side, cols) in [("输入", &self.input), ("输出", &self.output)] {
            ensure!(
                cols.len() <= MAX_COLUMNS,
                "插件{side}声明超过 {MAX_COLUMNS} 列"
            );
            let mut keys = BTreeSet::new();
            for c in cols {
                ensure!(
                    !c.key.trim().is_empty()
                        && c.key.len() <= 160
                        && !c.key.contains(char::is_control)
                        && keys.insert(&c.key),
                    "插件{side}列名无效或重复"
                );
                ensure!(
                    c.unit.as_deref().is_none_or(|u| !u.trim().is_empty()
                        && u.len() <= 64
                        && !u.contains(char::is_control)),
                    "插件{side}列「{}」单位无效",
                    c.key
                );
                if let Some(role) = c.role {
                    ensure!(
                        role.compatible(c.kind),
                        "插件{side}列「{}」的{}类型不适用于{}角色",
                        c.key,
                        c.kind.label(),
                        role.label()
                    );
                }
            }
        }
        Ok(())
    }
    pub fn description(&self) -> [(&'static str, String); 3] {
        let describe = |cols: &[Column]| {
            cols.iter()
                .map(Column::describe)
                .collect::<Vec<_>>()
                .join("、")
        };
        [
            (
                "必需输入列",
                if self.input.is_empty() {
                    "未限定列名".into()
                } else {
                    describe(&self.input)
                },
            ),
            ("全部输出列", describe(&self.output)),
            (
                "作者声明",
                match self.deterministic {
                    Some(true) => "相同输入和设置应产生相同结果",
                    Some(false) => "重复执行可能得到不同结果",
                    None => "未声明结果能否重复",
                }
                .into(),
            ),
        ]
    }
    pub fn output_names(&self) -> Vec<String> {
        self.output.iter().map(|c| c.key.clone()).collect()
    }
    pub fn check_header(&self, columns: &[String]) -> Result<()> {
        for col in &self.input {
            ensure!(
                columns.contains(&col.key),
                "插件输入表缺少「{}」列，需要{}",
                col.key,
                col.kind.label()
            );
        }
        Ok(())
    }
    pub(crate) fn check_input(&self, rows: &[Value]) -> Result<()> {
        check_rows("输入", &self.input, rows, false)
    }
    pub(crate) fn check_output(&self, rows: &[Value]) -> Result<()> {
        check_rows("输出", &self.output, rows, true)
    }
}
fn check_rows(side: &str, cols: &[Column], rows: &[Value], exact: bool) -> Result<()> {
    for (index, row) in rows.iter().enumerate() {
        let n = index + 1;
        let obj = row
            .as_object()
            .with_context(|| format!("插件{side}第 {n} 行不是表格记录"))?;
        for c in cols {
            let v = obj
                .get(&c.key)
                .with_context(|| format!("插件{side}第 {n} 行缺少「{}」列", c.key))?;
            if v.is_null() && c.nullable {
                continue;
            }
            ensure!(
                c.kind.accepts(v),
                "插件{side}第 {n} 行「{}」应为{}{}",
                c.key,
                c.kind.label(),
                if c.nullable {
                    "或空值"
                } else {
                    "且不能为空"
                }
            );
            if c.role == Some(Role::Count) {
                ensure!(v.is_u64(), "插件{side}第 {n} 行「{}」计数不能为负", c.key);
            }
        }
        if exact && obj.len() != cols.len() {
            let extra = obj
                .keys()
                .find(|name| !cols.iter().any(|c| c.key == **name))
                .context("插件输出列数不匹配")?;
            anyhow::bail!("插件输出第 {n} 行含未声明列「{extra}」");
        }
    }
    Ok(())
}
