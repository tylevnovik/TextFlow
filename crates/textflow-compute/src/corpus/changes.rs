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
}
impl Change {
    pub(super) fn new(doc: &Document, decision: &'static str) -> Self {
        Self {
            doc_id: doc.doc_id.clone(),
            decision,
            retained_doc_id: None,
            criterion: None,
            field: None,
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
