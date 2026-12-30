//! Freeze the visible order for both exports and reuse in a workflow. The project
//! worker binds it to an immutable artifact, quick statistics to input_sha256.
use super::*;
use anyhow::Context as _;
use std::sync::Arc;

#[derive(Clone)]
struct Entry(&'static str, &'static str, Arc<[usize]>);

#[derive(Clone, Default)]
pub(crate) struct Subsets {
    source: String,
    total: usize,
    entries: Vec<Entry>,
}
pub(super) fn choosing(k: &str) -> bool {
    matches!(k, "visible" | "selected" | "marked")
}
pub(super) fn non_tabular(k: &str) -> bool {
    matches!(
        k,
        "png" | "svg" | "html" | "json" | "confirm_partial" | "include_audit" | "from_snapshot"
    )
}
impl Studio {
    pub(crate) fn result_subsets(&self, active: &str, total: u64) -> Subsets {
        if active.is_empty()
            || total == 0
            || self.grid.job.is_some()
            || self.record_count() as u64 != total
            || !match self.page {
                Page::Results => {
                    self.analysis.key == active
                        && self.analysis.comparison.is_none()
                        && self.analysis.evidence.is_none()
                        && self.analysis.loading.is_none()
                }
                Page::History => self.history.tab == 4,
                _ => false,
            }
        {
            return Subsets::default();
        }
        let marks = if self.page == Page::Results {
            self.analysis.marked_rows()
        } else {
            vec![]
        };
        Subsets::new(
            active,
            total as usize,
            &self.grid.items.visible,
            self.grid.items.selected,
            marks,
        )
    }
}
impl Subsets {
    pub(super) fn new(
        key: &str,
        total: usize,
        visible: &[usize],
        selected: Option<usize>,
        marks: Vec<usize>,
    ) -> Self {
        let mut set = Self {
            source: key.into(),
            total,
            entries: vec![],
        };
        if !visible.is_empty() && visible.iter().copied().ne(0..total) {
            set.entries
                .push(Entry("visible", "按当前显示顺序", visible.into()));
        }
        if !marks.is_empty() {
            set.entries
                .push(Entry("marked", "只取图中选集", marks.into()));
        }
        if let Some(row) = selected.filter(|i| visible.contains(i)) {
            set.entries
                .push(Entry("selected", "只取选中行", vec![row].into()));
        }
        set
    }
    pub(crate) fn limited(mut self, count: usize) -> Self {
        self.entries.retain(|entry| entry.2.len() <= count);
        self
    }
    pub(crate) fn indices(&self, scope: &str) -> anyhow::Result<&[usize]> {
        self.entries
            .iter()
            .find(|e| e.0 == scope)
            .map(|entry| entry.2.as_ref())
            .context("选集已变化，请关闭窗口并重新选择")
    }
    pub(crate) fn extend(&self, choices: &mut Vec<(String, String)>) {
        for Entry(id, label, indices) in &self.entries {
            choices.push((
                id.to_string(),
                format!("{label} · {} / {} 行", indices.len(), self.total),
            ));
        }
    }
    pub(super) fn preview(&self, items: &[Item]) -> Option<(String, String)> {
        let key = value(items, "scope");
        let Entry(_, label, indices) = self.entries.iter().find(|e| e.0 == key)?;
        let formats = checked(items);
        let n = formats
            .iter()
            .filter(|&&f| matches!(f, "csv" | "xlsx"))
            .count();
        let title = if n == 0 {
            "请勾选 CSV 或 Excel".into()
        } else {
            format!(
                "{label} · 导出 {} / {} 行 · {n} 个文件",
                indices.len(),
                self.total
            )
        };
        let order = if key == "visible" {
            "保持筛选和排序后的顺序"
        } else {
            "按原表顺序"
        };
        Some((
            title,
            format!(
                "仅含「{}」的选定记录，{order}，保留全部列。分数、排名和比例仍以原表为准。请核对原文和个人信息。",
                result_name(&self.source)
            ),
        ))
    }
    pub(super) fn request(&self, scope: &str) -> anyhow::Result<Value> {
        if !choosing(scope) {
            return Ok(Value::Null);
        }
        Ok(json!({"kind":scope,"key":self.source,"total":self.total,"rows":self.indices(scope)?}))
    }
}

#[cfg(test)]
mod tests {
    use super::Subsets;
    use serde_json::json;
    #[test]
    fn preserves_filter_order_and_marks_without_falling_back_to_all_rows() {
        let mut rows = [4, 0, 1];
        let s = Subsets::new("frequency_table", 838, &rows, Some(0), vec![0, 4]);
        rows.reverse();
        assert_eq!(s.request("visible").unwrap()["rows"], json!([4, 0, 1]));
        assert_eq!(s.request("selected").unwrap()["rows"], json!([0]));
        assert_eq!(s.request("marked").unwrap()["rows"], json!([0, 4]));
        assert!(s.request("current").unwrap().is_null());
        let limited = s.limited(2);
        assert!(limited.indices("visible").is_err());
        assert_eq!(limited.indices("selected").unwrap(), &[0]);
        assert_eq!(limited.indices("marked").unwrap(), &[0, 4]);
        let s = Subsets::new("frequency_table", 3, &[0, 1, 2], None, vec![]);
        assert!(s.request("visible").is_err());
    }
}
