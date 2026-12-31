//! A field key belongs to the editor payload. A read-only value has no key,
//! and a mapping picker only carries a positional one. Identify their meaning
//! when building the form without changing editing, copying or hit targets.
use super::{Form, FormRole, Item, Kind};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldRole {
    #[default]
    General,
    Title,
    DocumentId,
    Body,
    Year,
    Institution,
    ExtraMetadata,
    SourceColumns,
    Regex,
    InputFingerprint,
    RunId,
    RunScope,
    WorkflowVersion,
    DictionaryVersion,
    RequestFile,
    Parameters,
    Timings,
    ProjectInputs,
    MemoryEstimate,
    ModelRequirements,
    FileOutputs,
    DisabledNodes,
    ExecutionOrder,
    ExportDirectory,
    MissingFormats,
    RunChanges,
    ArtifactCounts,
}

impl FieldRole {
    pub(crate) fn column(key: &str) -> Self {
        match key {
            "title" => Self::Title,
            "doc_id" => Self::DocumentId,
            "raw_text" => Self::Body,
            "year" => Self::Year,
            "institution" => Self::Institution,
            "extra_metadata" => Self::ExtraMetadata,
            _ => Self::General,
        }
    }
}

impl Item {
    pub(crate) fn with_field(mut self, role: FieldRole) -> Self {
        self.field_role = role;
        self
    }

    pub(crate) fn fact(role: FieldRole, label: &str, value: impl Into<String>) -> Self {
        Self::note(label, value).with_field(role)
    }
}

impl Form {
    pub(crate) fn document_value(&self, role: FieldRole) -> Option<&str> {
        if !self.has_role(FormRole::DocumentDetails) || role == FieldRole::General {
            return None;
        }
        let mut fields = self
            .fields
            .iter()
            .filter(|item| item.field_role == role && matches!(item.kind, Kind::Info));
        let field = fields.next()?;
        fields.next().is_none().then_some(field.value.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Studio;
    use serde_json::json;

    #[test]
    fn document_fields_identify_the_source_without_using_visible_copy_or_editor_keys() {
        let mut form = Studio::details_form(
            "详情",
            &json!({
                "id": "source #4", "doc_id":"p00004", "year":2024, "institution":"学院",
                "raw_text":"记录", "extra_metadata":{"year":2017}, "文档编号":"misleading"
            }),
        );
        assert_eq!(form.document_value(FieldRole::DocumentId), None);
        form = form.with_role(FormRole::DocumentDetails);
        for item in &mut form.fields {
            item.label = "文档编号".into();
            assert!(item.key.is_empty() && matches!(item.kind, Kind::Info));
        }
        assert_eq!(form.document_value(FieldRole::DocumentId), Some("p00004"));
        assert_eq!(form.document_value(FieldRole::Body), Some("记录"));
        assert_eq!(form.document_value(FieldRole::Year), Some("2024"));
        assert_eq!(form.document_value(FieldRole::Institution), Some("学院"));
        assert!(
            form.document_value(FieldRole::ExtraMetadata)
                .unwrap()
                .contains("2017")
        );
        assert_eq!(form.document_value(FieldRole::General), None);
        form.fields
            .push(Item::fact(FieldRole::Body, "duplicate", "另一个来源"));
        assert_eq!(form.document_value(FieldRole::Body), None);
    }
}
