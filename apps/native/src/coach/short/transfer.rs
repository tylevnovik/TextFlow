//! A saved result must belong to this run and include the actual table.
//! A report thumbnail, an old export or a cancelled dialog is not a receipt.
use super::*;

fn delivered(v: &Value, count: u64) -> bool {
    count > 0
        && FormRole::receipt(v) == FormRole::QuickReceipt
        && rows(&v["tables"])
            .iter()
            .any(|t| t["key"] == TABLE && t["rows"] == count)
        && rows(&v["files"]).iter().any(|f| {
            let path = std::path::Path::new(field(f, "path"));
            match field(f, "format") {
                "csv" => path
                    .file_name()
                    .is_some_and(|name| name == "frequency_table.csv"),
                "xlsx" => path.extension().is_some_and(|ext| ext == "xlsx"),
                _ => false,
            }
        })
}

impl Studio {
    pub(in crate::coach) fn short_saving(&self) -> bool {
        self.analysis.evidence.is_none()
            && self.analysis.key == TABLE
            && self.analysis.quick.as_ref().is_some_and(|m| {
                m["document_count"] == ARTICLES
                    && self
                        .coach
                        .short_read
                        .visits
                        .compared_in(field(m, "input_sha256"))
            })
    }

    pub(in crate::coach) fn observe_short_export(&mut self, op: Op, v: &Value) {
        if op == Op::ExportQuick
            && self.short_active()
            && self.short_saving()
            && let Some(meta) = self.analysis.quick.as_ref()
        {
            let count = meta["result_counts"][TABLE].as_u64().unwrap_or(0);
            self.coach.short_read.delivery = Some(if delivered(v, count) { count } else { 0 });
        }
    }

    pub(super) fn short_export_editor(&self, e: &Editor) -> bool {
        self.short_saving()
            && (e.form.has_role(FormRole::QuickExport)
                || e.form.has_role(FormRole::QuickReceipt)
                    && self.coach.short_read.delivery.is_some())
    }

    pub(super) fn saving_hint(&self, e: &Editor) -> Hint {
        if e.form.has_role(FormRole::QuickExport) {
            if !e
                .form
                .fields
                .iter()
                .any(|f| f.key == "scope" && f.value == "current")
            {
                return Hint::new(
                    Cue::Target(Subject::Field("scope".into())),
                    "这次只需要词频表",
                    "在「导出范围」里选择「仅当前表」。选「完整复核」会带上逐篇明细，分享前要逐项核对。",
                );
            }
            if !checked(e, "csv") && !checked(e, "xlsx") {
                return Hint::new(
                    Cue::Target(Subject::Field("csv".into())),
                    "保留表格里的每一行",
                    "勾选 CSV 或 Excel 就能保存整张表。只选图片或网页时，可能只看得到排名靠前的词。",
                );
            }
            return Hint::new(
                Cue::Target(Subject::Action),
                "保存整张词频表",
                "核对范围和文件格式后，点「开始导出」。完成后，窗口会列出保存位置和文件名。",
            )
            .explain(Scene::Export);
        }
        if self.coach.short_read.delivery == Some(0) {
            return Hint::control(
                "form-cancel",
                "还没有保存整张词频表",
                "关闭这个窗口，重新点「导出统计」，把范围设为当前表，再勾选 CSV 或 Excel。",
            );
        }
        Hint::control(
            "form-cancel",
            "文件已经保存在电脑上",
            "点「关闭」回到词频表。以后可从项目的导出文件夹找到这份表格。",
        )
        .explain(Scene::Receipt)
    }

    pub(super) fn after_comparison(&self) -> Hint {
        if self.coach.short_read.delivery.is_some_and(|n| n > 0) {
            return Hint::new(Cue::Finish,
                "下一份资料单独建项目",
                "收起后点「返回语料库」，按 Ctrl+N 新建项目。用交通规定练习时，做完可以按 F1 搜“自己再做一次”核对结果。").explain(Scene::Transfer);
        }
        Hint::control(
            "export-quick",
            "把这次统计保存成表格",
            "快速统计的结果是临时的。点「导出统计」，就能选择要保存的表格和文件格式。",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{delivered, json};
    #[test]
    fn only_the_delivered_frequency_table_finishes_the_case() {
        let mut v = json!({"quick_scope":"current","tables":[{"key":"frequency_table","rows":4}],
            "files":[{"format":"csv","path":"results/frequency_table.csv"}]});
        assert!(delivered(&v, 4));
        assert!(!delivered(&v, 5));
        for flag in ["review_export", "chart_export"] {
            let mut unrelated = v.clone();
            unrelated[flag] = json!(true);
            assert!(!delivered(&unrelated, 4));
        }
        for (format, file, ok) in [
            ("png", "table.png", false),
            ("csv", "other.csv", false),
            ("xlsx", "report.xlsx", true),
            ("html", "report.html", false),
        ] {
            v["files"] = json!([{"format":format,"path":file}]);
            assert_eq!(delivered(&v, 4), ok);
        }
    }
}
