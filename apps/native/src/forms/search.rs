//! A transient list of form controls. Index the labels and instructions, not
//! the user's typed text, chosen values or table records.
use super::*;
use std::collections::{HashMap, HashSet};

pub(crate) struct FieldSummary<'a> {
    pub key: &'a str,
    pub title: String,
    pub group: &'a str,
    pub hint: String,
    pub aliases: String,
}

impl Item {
    pub(super) fn instruction(&self, target: &str, value: &str) -> Option<String> {
        let label = &self.label;
        Some(match &self.kind {
            Kind::Flag => {
                let action = if value == "true" {
                    "勾选"
                } else {
                    "取消勾选"
                };
                format!("要设置「{target}」，请先{action}「{label}」。")
            }
            Kind::Pick(options) => {
                let (_, choice) = options.iter().find(|(v, _)| v == value)?;
                format!("要设置「{target}」，可先将「{label}」改为「{choice}」。")
            }
            _ => return None,
        })
    }

    fn field_hint(&self) -> &str {
        let hint = self.current_hint().trim();
        if !hint.is_empty() {
            return hint;
        }
        match &self.kind {
            Kind::Flag => "勾选或取消",
            Kind::Number(_) => "输入数值或用加减按钮调整",
            Kind::Combo(_) => "手动填写或从列表选择",
            Kind::Checklist(..) => "从候选列表选择",
            Kind::Table(_) => "逐行编辑表格",
            Kind::Multi(_) => "编辑多行文字",
            Kind::Pick(_) if self.key.starts_with("source-") => "选择对应的原始列",
            Kind::Pick(_) | Kind::Cards(_) => "选择一项",
            Kind::Line if self.required => "必填文字",
            Kind::Line => "输入文字",
            Kind::Info => "",
        }
    }
}

impl Form {
    pub(crate) fn searchable(&self) -> bool {
        matches!(self.intent, Intent::Edit(_))
            && self
                .fields
                .iter()
                .any(|f| !f.key.is_empty() && !matches!(f.kind, Kind::Info))
    }

    // Non-node forms can supply a custom visibility rule. Try a single
    // change against a detached copy, using the form's actual options.
    pub(super) fn conditional_destination(
        &self,
        requested: usize,
    ) -> Option<(usize, Option<String>)> {
        let visible = self.field_visibility.as_ref()?;
        let target = &self.fields[requested];
        let mut trial = self.fields.clone();
        for (i, control) in self.fields.iter().enumerate() {
            if i == requested || !self.active(i) {
                continue;
            }
            let mut reveals = |value: &str| {
                if control.value == value {
                    return false;
                }
                trial[i].value = value.into();
                visible(&trial, &target.key)
            };
            let value = match &control.kind {
                Kind::Flag => {
                    let next = if control.value == "true" {
                        "false"
                    } else {
                        "true"
                    };
                    reveals(next).then_some(next)
                }
                Kind::Pick(options) => options
                    .iter()
                    .find(|(v, _)| reveals(v))
                    .map(|(v, _)| v.as_str()),
                _ => continue,
            };
            if let Some(value) = value {
                return Some((i, Some(control.instruction(&target.label, value)?)));
            }
            trial[i].value.clone_from(&control.value);
        }
        None
    }

    pub(crate) fn field_options(&self) -> Vec<FieldSummary<'_>> {
        let mut counts = HashMap::new();
        for field in &self.fields {
            if !field.key.is_empty() {
                *counts.entry(field.label.as_str()).or_insert(0usize) += 1;
            }
        }
        let mut seen = HashSet::new();
        let mut group = "";
        let mut options = Vec::new();
        for (i, item) in self.fields.iter().enumerate() {
            if let Some(section) = self.section(i) {
                group = section;
            }
            let key = item.key.as_str();
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            let Some((index, instruction)) = self.destination(i) else {
                continue;
            };
            let tab = self.node_tab(i).unwrap_or("当前表单");
            let title = if let Some(number) = key.strip_prefix("required-")
                && let Some(source) = i.checked_sub(1).map(|n| &self.fields[n])
                && source.key.strip_prefix("source-") == Some(number)
            {
                format!("{} · {}", source.label, item.label)
            } else if item.label.is_empty() {
                key.to_owned()
            } else if counts.get(item.label.as_str()).is_some_and(|&n| n > 1) {
                format!("{} · {key}", item.label)
            } else {
                item.label.clone()
            };
            let help = item.field_hint();
            let hint = if index == i {
                clip(help.lines().next().unwrap_or_default(), 32)
            } else {
                format!("先调整「{}」", self.fields[index].label)
            };
            let aliases = format!(
                "{} {} {tab} {key} {help} {}",
                self.title,
                self.node_kind().unwrap_or_default(),
                instruction.unwrap_or_default()
            );
            options.push(FieldSummary {
                key,
                title,
                group: if group.is_empty() { tab } else { group },
                hint,
                aliases,
            });
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, CoachTarget, Form, Item, point, px, size};

    #[test]
    fn reveal_only_scrolls_clipped_rows_and_clamps_to_the_viewport() {
        let rect = |y, height| Bounds::new(point(px(0.), px(y)), size(px(300.), px(height)));
        let viewport = rect(120., 240.);
        let reveal =
            |y, height| CoachTarget::offset(px(-100.), px(500.), viewport, rect(y, height));
        assert_eq!(reveal(155., 55.), px(-100.));
        assert_eq!(reveal(-20., 55.), px(0.));
        assert_eq!(reveal(480., 60.), px(-370.));
        assert_eq!(reveal(870., 60.), px(-500.));
        assert_eq!(reveal(420., 350.), px(-394.));
    }

    #[test]
    fn reveal_keeps_guidance_out_of_the_field_and_stops_at_hidden_controls() {
        let mut form = Form::new(
            "筛选",
            vec![
                Item::flag("advanced", "高级设置", false).hint("展开更多选项。"),
                Item::line("limit", "数量上限", "3").hint("填正整数。"),
            ],
        )
        .show_fields_when(|fields, key| key != "limit" || fields[0].value == "true");
        let prerequisite = form.coach_target(1).unwrap();
        assert!(prerequisite.visible(&form, false));
        assert!(!prerequisite.visible(&form, true));
        assert!(prerequisite.hint.unwrap().contains("数量上限"));
        assert_eq!(form.fields[0].current_hint(), "展开更多选项。");
        assert_eq!(form.fields[0].value, "false");

        form.fields[0].value = "true".into();
        let target = form.coach_target(1).unwrap();
        assert_eq!(target.index, 1);
        assert!(target.visible(&form, false));
        assert!(target.hint.is_none());
        form.fields[0].value = "false".into();
        assert!(!target.visible(&form, false));
        assert_eq!(form.fields[1].current_hint(), "填正整数。");
        assert_eq!(form.fields[1].value, "3");
    }

    #[test]
    fn custom_visibility_previews_a_real_option_without_changing_the_form() {
        let mut form = Form::new(
            "语义模板",
            vec![
                Item::pick(
                    "source",
                    "接入位置",
                    "existing",
                    vec![
                        ("existing".into(), "复用结果".into()),
                        ("raw".into(), "语料输入".into()),
                    ],
                ),
                Item::line("model", "向量模型", "预设"),
                Item::flag("rerank", "重排", false),
                Item::line("limit", "重排数量", "5"),
                Item::line("fixed", "不可用字段", ""),
            ],
        )
        .show_fields_when(|fields, key| match key {
            "model" => fields[0].value == "raw",
            "limit" => fields[2].value == "true",
            "fixed" => false,
            _ => true,
        })
        .commit("确定", |_, _, _, _| Ok(()));
        assert!(form.searchable());
        assert_eq!(form.field_options().len(), 4);
        let target = form.coach_target(1).unwrap();
        assert_eq!(target.index, 0);
        assert!(target.hint.unwrap().contains("语料输入"));
        assert_eq!(form.coach_target(3).unwrap().index, 2);
        assert_eq!(form.fields[0].value, "existing");
        assert_eq!(form.fields[2].value, "false");
        assert!(form.coach_target(4).is_none());
    }

    #[test]
    fn read_only_and_note_only_forms_have_no_field_button() {
        let read = Form::new("详情", vec![Item::line("key", "名称", "")]);
        assert!(!read.searchable());
        let note =
            Form::new("确认", vec![Item::note("消息", "")]).commit("确定", |_, _, _, _| Ok(()));
        assert!(!note.searchable());
    }
}
