//! Extra result sets keep their native row types. Their on-disk representation
//! is a regular table alongside the historical canonical keys.
use super::*;
use serde::{Serialize, Serializer};
use serde_json::Value;

#[derive(Debug)]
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
            fn transfer(&mut self,src:&mut Self,key:&'static str)->Result<usize>{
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
        let label = if binding.label.trim().is_empty() || binding.label == title {
            format!("{title} · {}", binding.ordinal)
        } else {
            format!("{title} · {} {}", binding.ordinal, binding.label)
        };
        self.instances.insert(key, Instance { label, base, rows });
        Ok(len)
    }
}
