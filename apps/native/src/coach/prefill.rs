//! A proposal is local to one form. Only known scalar choices are eligible.
//! The catalog is checked again before creating a node or changing its form.
use textflow_core::{model::string, workflow::Param};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Prefill {
    Number(String),
    Switch(bool),
    Choice { key: String, title: String },
}

impl Prefill {
    pub(crate) fn resolve(kind: &str, p: &Param, text: &str) -> Option<Self> {
        if crate::graph::project_binding(kind, &p.param_id).is_some() {
            return None;
        }
        let text = text.trim();
        match p.kind.as_str() {
            "number" if text.len() <= 24 && text.parse::<f64>().is_ok_and(f64::is_finite) => {
                Some(Self::Number(text.into()))
            }
            "boolean" => match text.to_ascii_lowercase().as_str() {
                "开启" | "打开" | "启用" | "是" | "勾选" | "true" | "on" => {
                    Some(Self::Switch(true))
                }
                "关闭" | "禁用" | "停用" | "否" | "取消勾选" | "false" | "off" => {
                    Some(Self::Switch(false))
                }
                _ => None,
            },
            "enum" if !text.is_empty() => {
                let mut hits = p.options.iter().filter_map(|option| {
                    let key = string(&option["value"]);
                    let title = string(&option["label"]);
                    (text.eq_ignore_ascii_case(&key) || text.eq_ignore_ascii_case(&title))
                        .then_some(Self::Choice { key, title })
                });
                let first = hits.next()?;
                hits.next().is_none().then_some(first)
            }
            _ => None,
        }
    }

    pub(crate) fn value(&self) -> &str {
        match self {
            Self::Number(value) | Self::Choice { key: value, .. } => value,
            Self::Switch(true) => "true",
            Self::Switch(false) => "false",
        }
    }

    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Number(value) | Self::Choice { title: value, .. } => value,
            Self::Switch(true) => "开启",
            Self::Switch(false) => "关闭",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn param(kind: &str) -> Param {
        serde_json::from_value(json!({"kind":kind,"param_id":"example","label":"示例参数"}))
            .unwrap()
    }
    #[test]
    fn only_explicit_supported_values_can_be_prefilled() {
        let number = param("number");
        assert_eq!(
            Prefill::resolve("", &number, "0.02").unwrap().value(),
            "0.02"
        );
        for bad in ["", "NaN", "1e400", "一次改为3或4", "3然后执行", "3, 4"] {
            assert_eq!(Prefill::resolve("", &number, bad), None);
        }
        let flag = param("boolean");
        assert_eq!(
            Prefill::resolve("", &flag, "关闭"),
            Some(Prefill::Switch(false))
        );
        assert_eq!(
            Prefill::resolve("", &flag, "TRUE"),
            Some(Prefill::Switch(true))
        );
        assert_eq!(Prefill::resolve("", &flag, "关闭并执行"), None);
        assert_eq!(Prefill::resolve("", &param("string"), "3"), None);
    }
    #[test]
    fn choices_use_whole_values_and_never_guess_at_a_shared_label() {
        let mut p = param("enum");
        p.options = vec![json!({"value":"rank","label":"词图 · 共现"})];
        for value in ["词图 · 共现", "Rank"] {
            let v = Prefill::resolve("", &p, value).unwrap();
            assert_eq!((v.value(), v.label()), ("rank", "词图 · 共现"));
        }
        assert_eq!(Prefill::resolve("", &p, "共现"), None);
        p.options
            .push(json!({"value":"other","label":"词图 · 共现"}));
        assert_eq!(Prefill::resolve("", &p, "词图 · 共现"), None);
        p.param_id = "resource_mode".into();
        assert_eq!(Prefill::resolve("corpus_input", &p, "rank"), None);
    }
}
