//! A transient document range can be carried into a saved view or workflow
//! only by explicitly choosing to keep the current document IDs.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    All,
    View(String),
    Year(i64),
    Exact(&'static str, String),
    Missing(&'static str),
}

pub(crate) fn label(key: &str) -> &'static str {
    match key {
        "raw_text" => "正文",
        "title" => "标题",
        "institution" => "机构",
        "year" => "年份",
        "source" => "来源",
        _ => "来源类型",
    }
}

impl Scope {
    pub fn view(&self) -> Option<&str> {
        if let Self::View(id) = self {
            Some(id)
        } else {
            None
        }
    }
    /// Saved views have their own prepared matcher with document/file sets.
    pub fn matches(&self, row: &Value) -> bool {
        match self {
            Self::All | Self::View(_) => true,
            Self::Year(year) => table::year(row) == Some(*year),
            Self::Exact(key, expected) => match &row[*key] {
                Value::String(value) => value == expected,
                Value::Null => false,
                v => &string(v) == expected,
            },
            Self::Missing(key) => table::missing(row, key),
        }
    }
    fn title(&self) -> String {
        match self {
            Self::All => "全部语料".into(),
            Self::View(_) => "语料视图".into(),
            Self::Year(year) => format!("{year} 年"),
            Self::Exact(_, value) => clip(value, 14),
            Self::Missing("year") => "年份缺失或无效".into(),
            Self::Missing(key) => format!("缺少{}", label(key)),
        }
    }

    pub fn choices(&self, project: &Project, docs: &model::Corpus) -> Vec<Choice<Self>> {
        let mut choices = vec![Choice::new("全部语料", *self == Self::All, Self::All)];
        for view in &project.corpus_views {
            let scope = Self::View(field(view, "id").into());
            choices.push(Choice::new(
                clip(field(view, "name"), 16),
                self == &scope,
                scope,
            ));
        }
        let mut selected = matches!(self, Self::View(_) | Self::All);
        let mut add = |heading: &str, items: &mut dyn Iterator<Item = (Self, usize)>| {
            for (index, (scope, count)) in items.enumerate() {
                if index == 0 {
                    choices.push(Choice::heading(heading));
                }
                let active = self == &scope;
                selected |= active;
                choices.push(Choice::new(
                    format!("{} · {count} 篇", scope.title()),
                    active,
                    scope,
                ));
            }
        };
        let (key, ranks) = docs.top_sources();
        add(
            &format!("按{} · 前五项", label(key)),
            &mut ranks.iter().map(|(v, n)| (Self::Exact(key, v.clone()), *n)),
        );
        add(
            "检查字段",
            &mut docs
                .missing()
                .iter()
                .filter(|(_, n)| *n > 0)
                .map(|&(k, n)| (Self::Missing(k), n)),
        );
        add(
            "按年份",
            &mut docs
                .years()
                .iter()
                .rev()
                .filter_map(|(year, n)| Some((Self::Year(year.parse().ok()?), *n))),
        );
        // Fixing the last empty cell or changing the top five shouldn't
        // silently change the selected range to all documents.
        if !selected {
            choices.insert(1, Choice::new(self.title(), true, self.clone()));
        }
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::Scope;
    use serde_json::json;
    #[test]
    fn overview_click_checks_only_the_ranked_field() {
        let only = Scope::Exact("institution", "甲".into());
        assert!(only.matches(&json!({"institution":"甲"})));
        assert!(!only.matches(&json!({"institution":"甲乙","source":"甲","raw_text":"甲"})));
        assert!(!only.matches(&json!({"raw_text":"甲"})));
        let year = Scope::Year(2024);
        assert!(year.matches(&json!({"year":" 2024 "})));
        assert!(year.matches(&json!({"year":2024})));
        assert!(!year.matches(&json!({"title":"2024"})));
        assert!(Scope::Missing("year").matches(&json!({"year":"未填"})));
        assert!(Scope::Missing("title").matches(&json!({"title":"  "})));
        assert!(!Scope::Missing("title").matches(&json!({"title":"非空"})));
    }
}
