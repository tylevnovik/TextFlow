//! Identity of the live form, independent of user-editable labels, translated
//! captions and coincidental field names. Never serialized into a project.
use super::{Form, Value};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum FormRole {
    #[default]
    General,
    NewProject,
    ProjectFromTemplate,
    ProjectSettings,
    DuplicateProject,
    SaveTemplate,
    ChooseTemplate,
    ReaderOptions,
    PickBody,
    Mapping,
    LoadMapping,
    SaveMapping,
    SaveSpec,
    DocumentEditor,
    DocumentDetails,
    SourceDocument,
    NewSheet,
    AddEntry,
    EditEntry,
    EntryDetails,
    QuickOptions,
    TrialWithFullRun,
    QuickDetails,
    QuickExport,
    RunExport,
    HistoryExport,
    QuickReceipt,
    RunReceipt,
    OtherReceipt,
    WorkflowInput,
    WorkflowSettings,
    NodeLibrary,
    Connect {
        source: String,
    },
    WorkflowCheck {
        ready: bool,
    },
    ComponentVersion,
    SemanticTask,
    SemanticSettings,
    RunDetails,
    CompareRuns,
    RunComparison,
    Experiment,
    ExperimentValues,
    Review,
    ReviewTerms,
    ReviewDetails,
    PluginDetails,
    InstallPlugin,
}

impl FormRole {
    pub(crate) fn receipt(export: &Value) -> Self {
        if export["chart_export"] == true || export["review_export"] == true {
            Self::OtherReceipt
        } else if let Some(scope) = export.get("quick_scope") {
            match scope.as_str() {
                Some("current" | "summary" | "full") => Self::QuickReceipt,
                _ => Self::OtherReceipt,
            }
        } else if export["run_id"].as_str().is_some_and(|id| !id.is_empty()) {
            Self::RunReceipt
        } else {
            Self::OtherReceipt
        }
    }

    pub(crate) fn is_receipt(&self) -> bool {
        matches!(
            self,
            Self::QuickReceipt | Self::RunReceipt | Self::OtherReceipt
        )
    }
}

impl Form {
    pub(crate) fn with_role(mut self, role: FormRole) -> Self {
        self.role = role;
        self
    }

    pub(crate) fn role(&self) -> &FormRole {
        &self.role
    }

    pub(crate) fn has_role(&self, role: FormRole) -> bool {
        self.role == role
    }

    pub(crate) fn displays_source(&self, id: &str, original: &str) -> bool {
        self.is_document()
            && matches!(
                self.fields.as_slice(),
                [_, shown_id, body] if shown_id.value == id && body.value == original
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Item, json};

    #[test]
    fn the_source_reader_requires_the_displayed_id_and_text() {
        let mut reader = Form::document("查看全文", "同名文章", "A24", Item::note("原文", "甲"));
        assert!(reader.displays_source("A24", "甲"));
        assert!(!reader.displays_source("A25", "甲"));
        assert!(!reader.displays_source("A24", "乙"));
        reader.title = "更新过的阅读窗口".into();
        assert!(reader.displays_source("A24", "甲"));
        let unrelated = Form::new("原始文档", reader.fields);
        assert!(!unrelated.displays_source("A24", "甲"));
    }

    #[test]
    fn only_run_and_quick_table_receipts_can_finish_those_exports() {
        let run = json!({"workflow_name":"词频","run_id":"r1"});
        assert_eq!(
            FormRole::receipt(&json!({"quick_scope":"current"})),
            FormRole::QuickReceipt
        );
        assert_eq!(FormRole::receipt(&run), FormRole::RunReceipt);
        for receipt in [
            json!({"run_id":"r1","chart_export":true}),
            json!({"run_id":"r1","review_export":true}),
            json!({"quick_scope":"current","chart_export":true}),
            json!({"quick_scope":"unrecognized"}),
            json!({"run_id":""}),
            json!({"files":[{"format":"csv"}]}),
        ] {
            assert_eq!(FormRole::receipt(&receipt), FormRole::OtherReceipt);
        }
    }

    #[test]
    fn only_the_original_parameter_editor_can_edit_the_node() {
        let node = |copy| {
            Form::new(
                "新建项目",
                vec![
                    Item::line("_label", "名称", ""),
                    Item::flag("_enabled", "启用", true),
                    Item::line("body", "正文", ""),
                ],
            )
            .node("tokenize", copy, 3, vec![])
        };
        let mut original = node(false);
        original.confirm = "换过名字的应用按钮";
        assert!(original.edits_node("tokenize"));
        assert!(!original.edits_node("filter_terms"));
        let mut copy = node(true);
        copy.confirm = "应用修改";
        assert!(!copy.edits_node("tokenize"));
    }
}
