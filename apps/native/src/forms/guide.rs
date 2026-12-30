//! Resolve visible form controls without moving focus, opening a picker or
//! changing a draft. The input entities also supply the values on submission.
use super::*;
use crate::coach::Subject;

impl Form {
    fn field_index(&self, key: &str) -> Option<usize> {
        if key.is_empty() {
            return None;
        }
        self.fields.iter().position(|item| item.key == key)
    }

    fn control_for(&self, key: &str, wanted: &str, open: Option<usize>) -> Option<String> {
        let index = self.field_index(key)?;
        let item = &self.fields[index];
        if !self.active(index) || matches!(item.kind, Kind::Info | Kind::Table(_)) {
            return None;
        }
        if !self.visible(index) {
            return self
                .node
                .as_ref()?
                .tab_target(index, item)
                .map(String::from);
        }
        Some(match &item.kind {
            Kind::Line | Kind::Multi(_) | Kind::Number(_) | Kind::Combo(_) => {
                format!("form-input-{key}")
            }
            Kind::Flag => format!("form-switch-{key}"),
            Kind::Checklist(..) => format!("form-choose-{key}"),
            Kind::Pick(options) => {
                let pos = options.iter().position(|(value, _)| value == wanted)?;
                if item.expandable && open == Some(index) {
                    format!("form-option-{key}-{pos}")
                } else {
                    format!("form-select-{key}")
                }
            }
            Kind::Cards(cards) => {
                let pos = cards.iter().position(|&(value, ..)| value == wanted)?;
                format!("form-option-{key}-{pos}")
            }
            Kind::Info | Kind::Table(_) => return None,
        })
    }
}

impl Editor {
    pub(crate) fn guide_value(&self, key: &str, cx: &App) -> Option<String> {
        let index = self.form.field_index(key)?;
        let item = &self.form.fields[index];
        match self.controls.get(index)? {
            Control::Line(input) => Some(input.read(cx).value().to_string()),
            Control::Multi(input, _) => Some(input.read(cx).value().to_string()),
            Control::Table(table) => Some(table.value(cx).ok()?.to_string()),
            Control::Other => match &item.kind {
                Kind::Info => None,
                Kind::Checklist(_, values) => serde_json::to_string(values).ok(),
                _ => Some(item.value.clone()),
            },
        }
    }

    pub(crate) fn guide_target(&self, key: &str, wanted: &str) -> Option<String> {
        if self.chooser.is_some() || self.form.library.is_some() {
            return None;
        }
        self.form
            .control_for(key, wanted, self.expanded.as_ref().map(|list| list.index))
    }

    pub(crate) fn reveal_guide_target(&self, key: &str, wanted: &str) {
        let id = self.guide_target(key, wanted);
        if *self.guide.borrow() == id {
            return;
        }
        if id.is_some()
            && let Some(list) = &self.expanded
            && let Some(item) = self.form.fields.get(list.index)
            && item.key == key
            && let Kind::Pick(options) = &item.kind
            && let Some(pos) = options.iter().position(|(value, _)| value == wanted)
        {
            list.scroll
                .scroll_to_item_strict(pos, ScrollStrategy::Center);
        }
        self.guide.replace(id);
    }

    pub(super) fn mark_control<T: Styled + ParentElement>(
        &self,
        studio: &Studio,
        view: T,
        id: String,
    ) -> T {
        // In the general inspector and first-visit tour the field owns its
        // explanation. A nested input must not steal the field's hit target.
        if !(studio.practice_visible() || (cfg!(feature = "capture") && studio.prefs.orb_hidden)) {
            return studio.orb_resting_control(view);
        }
        let mut view = view.relative();
        // On its first layout the selector reveals the entire group.
        // Centering the chosen option first could scroll the label away.
        if self.guide.borrow().as_deref() == Some(id.as_str())
            && !self
                .expanded
                .as_ref()
                .is_some_and(select::Expanded::opening)
        {
            let scroll = self.scroll.clone();
            let pending = self.guide.clone();
            view = view.child(
                canvas(
                    move |bounds, w, cx| {
                        let offset = scroll.offset();
                        let viewport = scroll.bounds();
                        // A usable layout consumes this reveal. Scrolling to
                        // another field afterwards must not snap it back.
                        if viewport.size.height <= px(0.) || pending.take().is_none() {
                            return;
                        }
                        let y = reveal_offset(
                            offset.y,
                            scroll.max_offset().y,
                            viewport,
                            bounds.dilate(px(4.)),
                        );
                        if y != offset.y {
                            w.defer(cx, move |w, _| {
                                if scroll.offset() == offset && scroll.bounds() == viewport {
                                    scroll.set_offset(point(offset.x, y));
                                    w.refresh();
                                }
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        studio.orb_mark(view, Subject::Control(id.into()))
    }

    pub(super) fn mark_probe(&self, studio: &Studio, view: Div, id: impl Into<String>) -> Div {
        let id = id.into();
        self.mark_control(studio, probe(view, id.clone()), id)
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, Item, json};

    #[test]
    fn resolving_a_picker_does_not_open_it_or_choose_the_first_row() {
        let options = (0..200)
            .map(|i| (i.to_string(), format!("端口 {i}")))
            .collect();
        let form = Form::new(
            "连接",
            vec![
                Item::pick("pair", "输出 → 下游输入", "", options)
                    .expandable()
                    .required(),
                Item::pick("mode", "方式", "a", vec![("a".into(), "第一项".into())]),
            ],
        );
        assert_eq!(
            form.control_for("pair", "177", None).as_deref(),
            Some("form-select-pair")
        );
        assert_eq!(
            form.control_for("pair", "177", Some(0)).as_deref(),
            Some("form-option-pair-177")
        );
        assert_eq!(form.control_for("pair", "invalid", Some(0)), None);
        assert_eq!(form.control_for("absent", "0", None), None);
        assert_eq!(
            form.control_for("mode", "a", Some(0)).as_deref(),
            Some("form-select-mode")
        );
        assert!(form.fields[0].required && form.fields[0].value.is_empty());
        assert_eq!(form.fields[1].value, "a");
    }

    #[test]
    fn named_fields_keep_their_values_and_only_expose_real_controls() {
        let form = Form::new(
            "新建词表",
            vec![
                Item::pick(
                    "kind",
                    "词表类型",
                    "stopwords",
                    vec![
                        ("stopwords".into(), "停用词".into()),
                        ("phrase_lexicon".into(), "短语保护".into()),
                    ],
                )
                .expandable(),
                Item::line("name", "词表名称", ""),
                Item::line("body", "正文来源", "摘要").multi(94.),
                Item::flag("csv", "CSV", false),
                Item::note("说明", "只读"),
            ],
        );
        for (key, desired, control) in [
            ("kind", "phrase_lexicon", "form-option-kind-1"),
            ("name", "交通短语", "form-input-name"),
            ("body", "标题\n摘要", "form-input-body"),
            ("csv", "true", "form-switch-csv"),
        ] {
            assert_eq!(
                form.control_for(key, desired, Some(0)).as_deref(),
                Some(control)
            );
        }
        assert_eq!(form.control_for("", "", None), None);
        assert_eq!(form.fields[0].value, "stopwords");
        assert_eq!(form.fields[1].value, "");
        assert_eq!(form.fields[2].value, "摘要");
        assert_eq!(form.fields[3].value, "false");
    }

    #[test]
    fn finding_a_number_on_another_tab_leaves_the_tab_and_draft_untouched() {
        let mut form = Form::new(
            "过滤词项",
            vec![
                Item::line("_label", "名称", "过滤词项"),
                Item::line("_description", "说明", ""),
                Item::line("min_term_frequency", "最小词频", "1").number(None, &json!(1)),
            ],
        )
        .node("filter_terms", false, 3, vec![]);
        assert_eq!(
            form.control_for("_label", "", None).as_deref(),
            Some("node-details")
        );
        assert_eq!(
            form.control_for("min_term_frequency", "3", None).as_deref(),
            Some("form-input-min_term_frequency")
        );
        form.node.as_mut().unwrap().details = true;
        assert_eq!(
            form.control_for("min_term_frequency", "3", None).as_deref(),
            Some("node-settings")
        );
        assert!(form.node.as_ref().unwrap().details);
        assert_eq!(form.fields[2].value, "1");
    }
    #[test]
    fn tier_navigation_reveals_controls_without_touching_values() {
        use textflow_core::workflow::Tier;
        let mut f = Form::new(
            "关键词",
            vec![
                Item::line("_label", "名称", "实验"),
                Item::flag("_enabled", "执行", true),
                Item::line("keyword_method", "方法", "textrank"),
                Item::line("rank_window", "窗口", "12"),
                Item::line("rank_iterations", "迭代", "13"),
            ],
        )
        .node("keyword_extraction", false, 5, vec![]);
        assert!(f.visible(2) && !f.visible(3) && !f.visible(4));
        assert_eq!(
            f.control_for("rank_window", "", None).as_deref(),
            Some("node-tier-advanced")
        );
        assert_eq!(
            f.control_for("rank_iterations", "", None).as_deref(),
            Some("node-tier-expert")
        );
        assert_eq!(f.coach_target(4).unwrap().index, 4);
        assert!(f.visible(2) && f.visible(3) && f.visible(4));
        assert_eq!(f.node.as_ref().unwrap().tier, Tier::Expert);
        f.node.as_mut().unwrap().tier = Tier::Basic;
        assert!(!f.visible(4) && f.active(4));
        assert_eq!(f.fields[4].value, "13");
    }
}
