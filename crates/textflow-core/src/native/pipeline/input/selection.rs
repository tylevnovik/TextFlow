//! The workbench checks the draft against its read-only workspace. Execution
//! uses the same predicate against the transaction's fresh project data.
use crate::model::{field, rows};
use anyhow::{Context, Result, ensure};
use indexmap::IndexSet;
use serde_json::Value;

#[derive(Clone, Debug)]
pub(in crate::native::pipeline) enum Selection {
    All,
    Ids {
        ids: IndexSet<String>,
        ordered: bool,
    },
    Subset {
        start: Option<i64>,
        end: Option<i64>,
        fields: Vec<(&'static str, Vec<Value>)>,
    },
}

#[derive(Debug, PartialEq)]
pub struct InputPreview {
    pub label: &'static str,
    pub matched: usize,
    pub total: usize,
    pub years: Option<(i64, i64)>,
    pub unknown_years: usize,
    pub examples: Vec<(String, String)>,
    pub has_later_steps: bool,
    pub research_coverage: Vec<String>,
}

impl Selection {
    pub(in crate::native::pipeline) fn compile(cfg: &Value) -> Result<Self> {
        match field(cfg, "mode") {
            "all_documents" | "" => Ok(Self::All),
            "selected_documents" => {
                let ids: IndexSet<_> = rows(&cfg["selected_doc_ids"])
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .collect();
                ensure!(
                    !ids.is_empty(),
                    "手动选择范围为空，请填写文档编号或改为全部文档"
                );
                Ok(Self::Ids {
                    ids,
                    ordered: cfg["preserve_selection_order"] == true,
                })
            }
            "filtered_subset" => {
                let year = |k: &str| -> Result<Option<i64>> {
                    let v = &cfg[k];
                    if v.is_null() || v == "" {
                        Ok(None)
                    } else {
                        Ok(Some(
                            textflow_files::year(v).context("请选择有效的起止年份")?,
                        ))
                    }
                };
                let (start, end) = (year("year_from")?, year("year_to")?);
                ensure!(
                    start.zip(end).is_none_or(|(a, b)| a <= b),
                    "起始年份晚于结束年份"
                );
                let fields = [
                    ("source_values", "source"),
                    ("institution_values", "institution"),
                    ("category_values", "category_or_tag"),
                ]
                .into_iter()
                .filter_map(|(k, field)| {
                    let allowed = rows(&cfg[k]);
                    (!allowed.is_empty()).then(|| (field, allowed.to_vec()))
                })
                .collect();
                Ok(Self::Subset { start, end, fields })
            }
            other => anyhow::bail!("未知的语料范围 {other}"),
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::All => "项目全部语料",
            Self::Ids { ordered: true, .. } => "手动选择 · 按选中顺序读取",
            Self::Ids { .. } => "手动选择",
            Self::Subset { .. } => "条件筛选",
        }
    }

    /// Reduce database reads first, then reapply the exact preview predicate.
    /// Non-string lists can contain JSON null or mixed types. Do not let SQL
    /// affinity or its three-valued logic change those selections.
    pub(super) fn scan(
        &self,
        db: &rusqlite::Connection,
        mut visit: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        use rusqlite::types::Value as Param;
        let mut conditions = Vec::new();
        let mut params = Vec::<Param>::new();
        match self {
            Self::All => {}
            Self::Ids { ids, ordered } => {
                let ids = serde_json::to_string(&ids.iter().collect::<Vec<_>>())?;
                if *ordered {
                    return crate::repository::scan_corpus(
                        db,
                        "JOIN (SELECT key AS scope_order,value AS scope_id FROM json_each(?)) ON doc_id=scope_id",
                        true,
                        [ids],
                        visit,
                    );
                }
                conditions.push("doc_id IN (SELECT value FROM json_each(?))".to_string());
                params.push(ids.into());
            }
            Self::Subset { start, end, fields } => {
                if let Some(v) = start {
                    conditions.push("year >= ?".to_string());
                    params.push((*v).into());
                }
                if let Some(v) = end {
                    conditions.push("year <= ?".to_string());
                    params.push((*v).into());
                }
                for (column, allowed) in fields {
                    if matches!(*column, "source" | "institution" | "category_or_tag")
                        && allowed.iter().all(Value::is_string)
                    {
                        conditions.push(format!("{column} IN (SELECT value FROM json_each(?))"));
                        params.push(serde_json::to_string(allowed)?.into());
                    }
                }
            }
        }
        let predicate = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        crate::repository::scan_corpus(
            db,
            &predicate,
            false,
            rusqlite::params_from_iter(params),
            |row| {
                if self.matches(&row) {
                    visit(row)?
                }
                Ok(())
            },
        )
    }

    pub(in crate::native::pipeline) fn matches(&self, d: &Value) -> bool {
        match self {
            Self::All => true,
            Self::Ids { ids, .. } => ids.contains(field(d, "doc_id")),
            Self::Subset { start, end, fields } => {
                let year = d["year"].as_i64();
                if start.is_some_and(|v| year.is_none_or(|y| y < v))
                    || end.is_some_and(|v| year.is_none_or(|y| y > v))
                {
                    return false;
                }
                fields.iter().all(|(k, allowed)| allowed.contains(&d[*k]))
            }
        }
    }

    pub(in crate::native::pipeline) fn preview(
        &self,
        docs: &[Value],
        has_later_steps: bool,
    ) -> InputPreview {
        let mut p = InputPreview {
            label: self.label(),
            matched: 0,
            total: docs.len(),
            years: None,
            unknown_years: 0,
            examples: Vec::new(),
            has_later_steps,
            research_coverage: Vec::new(),
        };
        for doc in docs.iter().filter(|d| self.matches(d)) {
            p.matched += 1;
            if let Some(y) = doc["year"].as_i64() {
                p.years = Some(p.years.map_or((y, y), |(a, b)| (a.min(y), b.max(y))));
            } else {
                p.unknown_years += 1;
            }
            if let Self::Ids { ids, ordered: true } = self {
                let id = field(doc, "doc_id");
                let rank = ids.get_index_of(id);
                let at = p
                    .examples
                    .partition_point(|(v, _)| ids.get_index_of(v) < rank);
                if at < 3 {
                    p.examples
                        .insert(at, (id.to_owned(), field(doc, "title").to_owned()));
                    p.examples.truncate(3);
                }
            } else if p.examples.len() < 3 {
                p.examples
                    .push((field(doc, "doc_id").into(), field(doc, "title").into()));
            }
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn preview_and_execution_share_input_semantics() -> Result<()> {
        let data = vec![
            json!({"doc_id":"a","year":2023,"source":"X","institution":"甲","title":"摘要"}),
            json!({"doc_id":"b","year":2019,"source":"X","institution":"乙"}),
            json!({"doc_id":"c","year":2024,"source":"Y","institution":"甲"}),
            json!({"doc_id":"d","source":"X","institution":"甲"}),
        ];
        let all = Selection::compile(&json!({}))?.preview(&data, false);
        assert_eq!(
            (
                all.matched,
                all.years,
                all.unknown_years,
                all.examples.len()
            ),
            (4, Some((2019, 2024)), 1, 3)
        );
        let ids = Selection::compile(
            &json!({"mode":"selected_documents","selected_doc_ids":["d","a","a","gone"]}),
        )?
        .preview(&data, true);
        assert_eq!(
            ids.examples,
            [("a".into(), "摘要".into()), ("d".into(), "".into())]
        );
        let mut cfg =
            json!({"mode":"filtered_subset","source_values":["X"],"institution_values":["甲"]});
        assert_eq!(Selection::compile(&cfg)?.preview(&data, false).matched, 2);
        cfg["year_from"] = json!("2023");
        cfg["year_to"] = json!(2023);
        assert_eq!(Selection::compile(&cfg)?.preview(&data, false).matched, 1);
        cfg["year_from"] = json!(2024);
        assert!(Selection::compile(&cfg).is_err());
        assert!(Selection::compile(&json!({"mode":"selected_documents"})).is_err());
        Ok(())
    }
}
