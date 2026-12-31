//! Sparse corpus exceptions from the very decisions that changed membership.
//! Never duplicate the documents themselves or re-run a predicate to explain it.
use super::*;
use std::sync::Arc;
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DocumentChanges {
    pub node: Option<String>,
    pub operation: &'static str,
    pub rows: Vec<Change>,
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Change {
    pub doc_id: String,
    #[serde(rename = "scope_reason")]
    pub decision: &'static str,
    pub retained_doc_id: Option<String>,
    pub criterion: Option<usize>,
    pub field: Option<Arc<str>>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub(super) merge: Option<Box<MergeInputs>>,
}

/// The same document ID can arrive with different metadata through two
/// arms. Keep both wire positions and node IDs on the rejected copy only.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct MergeInputs {
    retained_input: Arc<str>,
    retained_input_order: usize,
    removed_input: Arc<str>,
    removed_input_order: usize,
}
impl Change {
    pub(super) fn new(doc: &Document, decision: &'static str) -> Self {
        Self {
            doc_id: doc.doc_id.clone(),
            decision,
            retained_doc_id: None,
            criterion: None,
            field: None,
            merge: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Log(Option<Vec<Change>>);
impl Log {
    pub fn new(enabled: bool) -> Self {
        Self(enabled.then(Vec::new))
    }
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
    pub fn push(&mut self, d: &Document, reason: &'static str) {
        if let Some(rows) = &mut self.0 {
            rows.push(Change::new(d, reason));
        }
    }
    pub fn filtered(&mut self, d: &Document, rule: usize, field: &Arc<str>, reason: &'static str) {
        if let Some(rows) = &mut self.0 {
            let mut item = Change::new(d, reason);
            item.field = Some(field.clone());
            item.criterion = Some(rule + 1);
            rows.push(item);
        }
    }
    pub fn merged(&mut self, d: &Document, names: &[Arc<str>], first: usize, later: usize) {
        if let Some(rows) = &mut self.0 {
            let mut item = Change::new(d, "输入含相同文档编号，按接线顺序保留第一份");
            item.retained_doc_id = Some(d.doc_id.clone());
            item.merge = Some(Box::new(MergeInputs {
                retained_input: names[first].clone(),
                retained_input_order: first + 1,
                removed_input: names[later].clone(),
                removed_input_order: later + 1,
            }));
            rows.push(item);
        }
    }
    pub fn duplicate(&mut self, d: &Document, winner: &Document) {
        if let Some(rows) = &mut self.0 {
            let mut item = Change::new(d, "重复记录，保留同组的另一篇");
            item.retained_doc_id = Some(winner.doc_id.clone());
            rows.push(item);
        }
    }
    pub fn finish(self, t: &mut Tables, operation: &'static str) {
        if let Some(rows) = self.0.filter(|v| !v.is_empty()) {
            t.document_changes.push(DocumentChanges {
                node: None,
                operation,
                rows,
            });
        }
    }
}
