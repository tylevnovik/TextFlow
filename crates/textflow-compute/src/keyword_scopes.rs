//! Every classical extractor publishes document rows before project rows.
//! Expose both as borrowed ranges. A consumer never recalculates a score,
//! and a project-only ranker can safely have an empty document projection.
use crate::{Keyword, Tables, result_base};
use anyhow::{Context, Result};

pub const KEYWORD_SCOPES: [&str; 2] = ["document_keyword_rows", "project_keyword_rows"];

pub struct KeywordRows<'a> {
    pub source: String,
    pub offset: usize,
    pub rows: &'a [Keyword],
}

impl Tables {
    /// An alias always refers to the same instance as the original table,
    /// including repeated extraction passes and independent token routes.
    pub fn scoped_keywords(&self, key: &str) -> Result<KeywordRows<'_>> {
        let base = result_base(key);
        let individual = match base {
            "document_keyword_rows" => true,
            "project_keyword_rows" => false,
            _ => anyhow::bail!("请选择逐篇关键词或项目关键词端口"),
        };
        let suffix = &key[base.len()..];
        let source = format!("keyword_result{suffix}");
        let all = if suffix.is_empty() {
            &self.keyword_result
        } else {
            &self
                .instances
                .get(&source)
                .filter(|i| i.base == "keyword_result")
                .context("找不到对应提取实例的关键词表")?
                .rows
                .keyword_result
        };
        let start = all.partition_point(|row| row.scope == "doc");
        let (offset, rows) = if individual {
            (0, &all[..start])
        } else {
            (start, &all[start..])
        };
        Ok(KeywordRows {
            source,
            offset,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(scope: &'static str) -> Keyword {
        Keyword {
            scope,
            doc_id: (scope == "doc").then(|| "D".into()),
            keyword: "a".into(),
            score: 1.,
            rank: 1,
            source_fields: "filtered_tokens",
            document_count: None,
        }
    }
    #[test]
    fn project_only_and_repeated_extractors_keep_separate_ranges() -> Result<()> {
        let mut t = Tables::default();
        t.keyword_result.push(row("project"));
        assert_eq!(t.view("document_keyword_rows", 5)?.0, 0);
        assert_eq!(t.view("project_keyword_rows", 5)?.0, 1);
        let mut r = Box::<Tables>::default();
        r.keyword_result
            .extend([row("doc"), row("doc"), row("project")]);
        t.instances.insert(
            "keyword_result__2".into(),
            crate::Instance {
                base: "keyword_result",
                label: "B".into(),
                rows: r,
            },
        );
        assert_eq!(t.view("document_keyword_rows__2", 1)?.0, 2);
        let view = t.scoped_keywords("project_keyword_rows__2")?;
        assert_eq!(
            (view.source.as_str(), view.offset),
            ("keyword_result__2", 2)
        );
        assert_eq!(view.rows[0].scope, "project");
        assert!(t.view("document_keyword_rows__3", 0).is_err());
        assert!(t.view("document_keyword_rows__01", 0).is_err());
        Ok(())
    }
}
