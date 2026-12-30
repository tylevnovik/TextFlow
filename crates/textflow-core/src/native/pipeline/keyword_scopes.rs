//! Keyword ranges share a single extraction. Persist only requested slices
//! with an explicit row map to the unmodified, ordered parent snapshot.
use super::{Plan, history::Table};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use textflow_compute::{KEYWORD_SCOPES, Tables, exchange::table_label, frame, result_base};
use textflow_files::Sheet;

pub(super) type Previews = BTreeMap<String, (usize, Value)>;

pub(super) struct Scopes {
    keys: Vec<String>,
    pub(super) previews: Previews,
}

impl Plan {
    pub(super) fn keyword_scopes(&self, tables: &Tables) -> Result<Scopes> {
        let mut scopes = Scopes {
            keys: vec![],
            previews: Previews::new(),
        };
        let used = self
            .ordered()
            .flat_map(|n| self.inputs(n))
            .filter(|(n, port, _)| {
                n.node_type == "keyword_extraction" && KEYWORD_SCOPES.contains(port)
            })
            .map(|(n, port, _)| (n.node_id.as_str(), port))
            .collect::<HashSet<_>>();
        for n in self
            .ordered()
            .filter(|n| n.node_type == "keyword_extraction")
        {
            for out in &n.outputs {
                let port = out.port_id.as_str();
                if !KEYWORD_SCOPES.contains(&port) {
                    continue;
                }
                let key = self.result_key(n, port);
                if used.contains(&(n.node_id.as_str(), port))
                    || self.target_output(n, port).is_some()
                {
                    scopes.keys.push(key);
                } else {
                    let (count, preview) = tables.view(&key, 5)?;
                    scopes.previews.insert(key, (count, Value::Array(preview)));
                }
            }
        }
        Ok(scopes)
    }
}
impl Scopes {
    pub(super) fn write<'a>(
        &'a self,
        tables: &'a Tables,
        sheets: &mut Vec<Sheet<'a>>,
    ) -> Result<()> {
        for key in &self.keys {
            let projection = tables.scoped_keywords(key)?;
            let mut s = Sheet::typed(key, table_label(result_base(key)), projection.rows)?;
            if s.fields.is_empty() {
                s.fields = frame::columns(key).iter().map(|s| s.to_string()).collect();
            }
            sheets.push(s);
        }
        Ok(())
    }
    pub(super) fn attach(&self, source: &Tables, tables: &mut [Table]) -> Result<()> {
        for key in &self.keys {
            let table = tables
                .iter_mut()
                .find(|t| &t.key == key)
                .context("缺少关键词范围快照")?;
            let range = source.scoped_keywords(key)?;
            table.attach_range(&range.source, range.offset)?;
        }
        Ok(())
    }
}
