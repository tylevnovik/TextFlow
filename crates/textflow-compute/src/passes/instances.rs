//! Extra result sets keep their native row types. Their on-disk representation
//! is a regular table alongside the historical canonical keys.
use super::*;
use serde::{Serialize, Serializer};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Instance {
    pub(crate) label: String,
    pub(crate) base: &'static str,
    pub(crate) rows: Box<Tables>,
}
impl Instance {
    pub(crate) fn view(&self, limit: usize) -> Result<(usize, Vec<Value>)> {
        self.rows.view(self.base, limit)
    }
}

macro_rules! typed {
    ($($field:ident),+) => {
        impl Serialize for Instance{
            fn serialize<S:Serializer>(&self,serializer:S)->std::result::Result<S::Ok,S::Error>{
                match self.base{
                    $(stringify!($field)=>self.rows.$field.serialize(serializer),)+
                    key=>self.rows.extra.get(key).ok_or_else(||serde::ser::Error::custom("missing analysis output"))?.serialize(serializer)
                }
            }
        }
        impl Tables {
            /// Before publication the projection contains only canonical base
            /// rows. Move disjoint columns without converting typed numbers.
            pub(crate) fn split_projection(&mut self,to:&mut Self,take:impl Fn(&str)->bool){
                $(
                    if !self.$field.is_empty() && take(stringify!($field)){
                        debug_assert!(to.$field.is_empty());
                        to.$field=std::mem::take(&mut self.$field);
                    }
                )+
                if !self.group_membership.is_empty() && take("institution_group_summary"){
                    to.group_membership=std::mem::take(&mut self.group_membership);
                }
                to.extra.extend(self.extra.extract_if(..,|name,_|take(name)));
            }
            fn transfer(&mut self,src:&mut Self,key:&'static str)->Result<usize>{
                if key=="institution_group_summary"{
                    self.group_membership=std::mem::take(&mut src.group_membership);
                }
                Ok(match key{
                    $(stringify!($field)=>{
                        self.$field=std::mem::take(&mut src.$field);
                        self.$field.len()
                    },)+
                    other=>{
                        let rows=src.extra.remove(other).with_context(||format!("缺少分析输出 {other}"))?;
                        let len=rows.len();
                        self.extra.insert(key,rows);
                        len
                    }
                })
            }
        }
    }
}
typed!(
    frequency_table,
    term_document_table,
    term_year_table,
    cooccurrence_table,
    similarity_table,
    selected_feature_terms,
    keyword_result,
    institution_keyword_cooccurrence,
    clustering_result,
    keyword_cluster_result,
    topic_summary_table,
    institution_topic_cooccurrence,
    audit_table,
    filtered_documents
);

impl Tables {
    /// Count private group indices in the same budgets as public rows.
    pub fn group_index_bytes(&self) -> usize {
        self.instances.values().fold(
            std::mem::size_of_val(self.group_membership.as_ref()),
            |size, i| size.saturating_add(i.rows.group_index_bytes()),
        )
    }
    /// An archive may contain several independent projections of the same kind.
    pub fn group_masks(&self, summary: &str) -> Option<&[u32]> {
        let masks = if summary == "institution_group_summary" {
            &self.group_membership
        } else {
            &self.instances.get(summary)?.rows.group_membership
        };
        (!masks.is_empty()).then_some(masks)
    }
    pub fn group_rows(&self, table: &str) -> Option<impl Iterator<Item = usize> + '_> {
        let base = super::result_base(table);
        let data = if table == base {
            self
        } else {
            &self.instances.get(table)?.rows
        };
        let mut docs = None;
        let mut topics = None;
        match base {
            "clustering_result" => docs = Some(data.clustering_result.iter().map(|m| m.cluster_id)),
            "document_topic_table" => {
                topics = Some(
                    data.extra
                        .get(base)?
                        .iter()
                        .map(|m| m["topic_id"].as_u64().map_or(usize::MAX, |id| id as usize)),
                )
            }
            _ => return None,
        }
        Some(
            docs.into_iter()
                .flatten()
                .chain(topics.into_iter().flatten()),
        )
    }
    /// Borrow the original typed rows without materializing a second JSON table.
    /// Used while packaging results, before the complete rows leave memory.
    pub fn document_coverage(&self, route: usize, members: &str) -> Option<serde_json::Value> {
        let key = super::result_key("filtered_documents", route);
        let docs = if route == 1 {
            &self.filtered_documents
        } else {
            &self.instances.get(&key)?.rows.filtered_documents
        };
        if docs.is_empty() {
            return None;
        }
        let base = super::result_base(members);
        let table = if members == base {
            self
        } else {
            &self.instances.get(members)?.rows
        };
        let ids: std::collections::HashSet<&str> = match base {
            "clustering_result" => table
                .clustering_result
                .iter()
                .map(|r| r.doc_id.as_ref())
                .collect(),
            "document_topic_table" => table
                .extra
                .get(base)?
                .iter()
                .filter_map(|v| v["doc_id"].as_str())
                .collect(),
            _ => return None,
        };
        let mut missing = 0;
        let mut empty = 0;
        let mut examples = Vec::new();
        for doc in docs {
            if !ids.contains(doc.doc_id.as_ref()) {
                missing += 1;
                empty += usize::from(doc.filtered_tokens.is_empty());
                if examples.len() < 12 {
                    examples.push(serde_json::json!({"doc_id":doc.doc_id,"token_count":doc.filtered_tokens.len()}));
                }
            }
        }
        Some(
            serde_json::json!({"source":key,"members":members,"input":docs.len(),"assigned":docs.len()-missing,
            "missing":missing,"empty":empty,"examples":examples}),
        )
    }

    pub(crate) fn publish_from(
        &mut self,
        src: &mut Self,
        base: &'static str,
        local: usize,
        binding: &AnalysisBinding,
    ) -> Result<usize> {
        if local == 1 {
            return self.publish(src, base, binding);
        }
        let mut instance = src
            .instances
            .remove(&result_key(base, local))
            .context("分支中缺少指定结果")?;
        self.publish(&mut instance.rows, base, binding)
    }
    pub(crate) fn publish(
        &mut self,
        src: &mut Self,
        base: &'static str,
        binding: &AnalysisBinding,
    ) -> Result<usize> {
        if binding.ordinal == 1 {
            return self.transfer(src, base);
        }
        let mut rows = Box::<Tables>::default();
        let len = rows.transfer(src, base)?;
        let key = result_key(base, binding.ordinal);
        let title = exchange::table_label(base);
        let label =
            if exchange::is_default_branch_label(base, &binding.label, binding.ordinal as u64) {
                format!("{title} · {}", binding.ordinal)
            } else {
                format!("{title} · {} {}", binding.ordinal, binding.label)
            };
        self.instances.insert(key, Instance { label, base, rows });
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_keyword_exports_print_the_generated_ordinal_once() -> Result<()> {
        for (base, label, expected) in [
            ("keyword_result", "关键词提取", "关键词 · 2"),
            ("keyword_result", "关键词提取 · 2", "关键词 · 2"),
            ("keyword_result", "材料 · 2", "关键词 · 2 材料 · 2"),
            ("semantic_keywords", "语义关键词 · 2", "语义关键词 · 2"),
            ("semantic_keywords", "同义筛选", "语义关键词 · 2 同义筛选"),
            (
                "semantic_keywords",
                "语义关键词 · 8",
                "语义关键词 · 2 语义关键词 · 8",
            ),
        ] {
            let mut source = Tables::default();
            source.extra.insert("semantic_keywords", vec![]);
            let mut output = Tables::default();
            let binding = AnalysisBinding {
                node_id: "second".into(),
                operator: operator(base).unwrap().into(),
                ordinal: 2,
                label: label.into(),
            };
            output.publish(&mut source, base, &binding)?;
            assert_eq!(output.instances[&result_key(base, 2)].label, expected);
        }
        Ok(())
    }
}
