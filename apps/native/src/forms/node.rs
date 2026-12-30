//! Parameter pages share controls with the other desktop forms. Only the
//! node editor has a second page, conditional fields and restorable defaults.
use super::*;
use textflow_core::workflow::{Tier, parameter_tier};

#[derive(Clone, Copy)]
pub struct Step {
    min: Option<f64>,
    max: Option<f64>,
    step: f64,
    default: f64,
}
impl Step {
    pub(super) fn new(ui: Option<&Value>, initial: &Value) -> Self {
        let bound = |key: &str| ui.and_then(|d| d[key].as_f64());
        Self {
            min: bound("min"),
            max: bound("max"),
            step: bound("step")
                .filter(|&s| s > 0.)
                .unwrap_or_else(|| if initial.is_f64() { 0.01 } else { 1. }),
            default: initial.as_f64().unwrap_or_default(),
        }
    }
    fn range(&self) -> String {
        match (self.min, self.max) {
            (Some(a), Some(b)) => format!("{a} – {b}"),
            (Some(a), None) => format!("≥ {a}"),
            (None, Some(b)) => format!("≤ {b}"),
            _ => String::new(),
        }
    }
    fn shift(&self, key: &str, current: &str, up: bool) -> String {
        let mut v = current
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map_or(self.default, |n| {
                n + if up { self.step } else { -self.step }
            });
        if key == "rank_window" && v == 1. {
            v = if up { 2. } else { 0. };
        }
        if let Some(lo) = self.min {
            v = v.max(lo);
        }
        if let Some(hi) = self.max {
            v = v.min(hi);
        }
        if self.step.fract() == 0. {
            return format!("{v:.0}");
        }
        format!("{v:.12}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
    // The library Stepper emits integers. Treat these as relative steps so
    // manually typed fractions, nullable fields and disjoint ranges keep their
    // original meaning. Shift-click and held buttons read the latest input.
    fn adjust(&self, key: &str, current: &str, delta: i64) -> String {
        let mut value = current.to_owned();
        for _ in 0..delta.unsigned_abs().min(10) {
            value = self.shift(key, &value, delta > 0);
        }
        value
    }
    fn limits(&self, current: &str) -> std::ops::RangeInclusive<i64> {
        let value = current.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        let at_min = value.is_some() && value == self.min;
        let at_max = value.is_some() && value == self.max;
        (if at_min { 0 } else { -10 })..=(if at_max { 0 } else { 10 })
    }
}
pub(super) struct Panel {
    kind: String,
    copy: bool,
    end: usize,
    defaults: Vec<Item>,
    pub(super) details: bool,
    pub(super) tier: Tier,
    pub(super) restore: bool,
}

// Rendering, validation and guided navigation must agree. A dependency gives
// one valid route to reveal the field, never a value to apply automatically.
enum Visibility {
    Shown,
    Hidden,
    Requires(&'static str, &'static str),
}

impl Form {
    pub(crate) fn node_kind(&self) -> Option<&str> {
        self.node.as_ref().map(|n| n.kind.as_str())
    }
    pub fn node(mut self, kind: &str, copy: bool, end: usize, defaults: Vec<Item>) -> Self {
        self.node = Some(Panel {
            kind: kind.into(),
            copy,
            end,
            defaults,
            details: end == 2 && !copy,
            tier: Tier::Basic,
            restore: false,
        });
        // A specialised node may have only tuning parameters. Never open a blank page.
        if let Some(panel) = self.node.as_ref() {
            let tier = (2..end)
                .filter(|&i| self.active(i))
                .map(|i| panel.level(i, &self.fields[i]))
                .min()
                .unwrap_or_default();
            self.node.as_mut().unwrap().tier = tier;
        }
        self
    }
    pub(super) fn active(&self, i: usize) -> bool {
        matches!(self.visibility(i), Visibility::Shown)
    }
    fn visibility(&self, i: usize) -> Visibility {
        use self::Visibility::*;
        let show = |on: bool| if on { Shown } else { Hidden };
        if let Some(visible) = &self.field_visibility {
            return show(visible(&self.fields, &self.fields[i].key));
        }
        let Some(panel) = &self.node else {
            return Shown;
        };
        if i < 2 || i >= panel.end {
            return Shown;
        }
        let item = &self.fields[i];
        let key = item.key.as_str();
        let get = |name: &str| {
            self.fields[2..panel.end]
                .iter()
                .find(|f| f.key == name)
                .map_or("", |f| f.value.as_str())
        };
        let method = get("keyword_method");
        let require = |on: bool, key: &'static str, value: &'static str| {
            if on { Shown } else { Requires(key, value) }
        };
        let equals =
            |key: &'static str, value: &'static str| require(get(key) == value, key, value);
        let ranker = matches!(
            method,
            "textrank" | "positionrank" | "topicrank" | "multipartiterank"
        );
        match (panel.kind.as_str(), key) {
            ("institution_topic_analysis", "topic_model_k" | "institution_topic_algorithm") => {
                equals("institution_topic_basis", "refit")
            }
            ("table_input", "table_text") => equals("artifact_id", ""),
            ("fill_missing", "data_type" | "replacement") => equals("missing_mode", "fill"),
            ("fill_missing", "new_field") => equals("missing_mode", "flag"),
            ("aggregate_rows" | "pivot_rows", "value_field") => {
                require(get("aggregation") != "count", "aggregation", "sum")
            }
            ("filter_rows", "values_text") => require(
                !matches!(get("operator"), "missing" | "present"),
                "operator",
                "eq",
            ),
            ("derive_column", "other_field" | "constant") => require(
                !matches!(get("calculation"), "length" | "ln" | "trim" | "lowercase")
                    && (key == "other_field" || get("other_field").is_empty()),
                "calculation",
                "add",
            ),
            ("corpus_input", "selected_doc_ids" | "preserve_selection_order") => {
                equals("mode", "selected_documents")
            }
            (
                "corpus_input",
                "year_from" | "year_to" | "source_values" | "institution_values"
                | "category_values",
            ) => equals("mode", "filtered_subset"),
            ("tokenize", "ngram_min" | "ngram_max") => equals("enable_ngrams", "true"),
            ("cooccurrence_analysis", "cooccurrence_window" | "cross_sentence") => {
                equals("cooccurrence_unit", "window")
            }
            ("community_detection", "leiden_seed" | "leiden_resolution" | "leiden_restarts") => {
                equals("community_method", "leiden")
            }
            ("build_network", "edge_source") => equals("binary_edges", "false"),
            ("graph_metrics", "path_distance") => equals("unweighted_paths", "false"),
            (
                "institution_keyword_analysis",
                "institution_keyword_aliases" | "institution_keyword_delimiters",
            ) => require(
                get("institution_keyword_counting") != "whole",
                "institution_keyword_counting",
                "full",
            ),
            (
                "institution_topic_analysis",
                "institution_topic_aliases" | "institution_topic_delimiters",
            ) => require(
                get("institution_topic_counting") != "whole",
                "institution_topic_counting",
                "full",
            ),
            ("tokenize", "lemma_exceptions_text") => equals("english_lemma", "true"),
            ("semantic_keywords", "mmr_lambda") => equals("mmr", "true"),
            (
                "semantic_search",
                "bm25_k1" | "bm25_b" | "rrf_constant" | "semantic_weight" | "lexical_weight",
            ) => equals("hybrid", "true"),
            ("normalize_text", "regex_rule_priority") => equals("apply_regex_rules", "true"),
            ("normalize_text", "normalization_order") if get("normalize_numbers") != "true" => {
                Requires("normalize_numbers", "true")
            }
            ("normalize_text", "normalization_order") => equals("normalize_time_expr", "true"),
            ("sample_corpus", "seed") => equals("sample_mode", "random"),
            ("sample_corpus", "sample_size") => {
                require(get("_sample_by") != "ratio", "_sample_by", "size")
            }
            ("sample_corpus", "sample_ratio") => equals("_sample_by", "ratio"),
            ("split_corpus", "seed") => equals("split_strategy", "ratio"),
            ("keyword_extraction", "project_scoring") => require(
                !matches!(method, "c_value" | "nc_value"),
                "keyword_method",
                "tfidf",
            ),
            (
                "keyword_extraction",
                "yake_include_title" | "yake_include_keywords" | "yake_max_words",
            ) => require(matches!(method, "yake" | "auto"), "keyword_method", "yake"),
            ("keyword_extraction", "rank_window" | "rank_damping" | "rank_iterations") => {
                require(ranker, "keyword_method", "textrank")
            }
            ("keyword_extraction", "term_support") => require(
                ranker || matches!(method, "rake" | "c_value" | "nc_value"),
                "keyword_method",
                "rake",
            ),
            ("keyword_extraction", "nc_context_weight") => equals("keyword_method", "nc_value"),
            ("topic_modeling", "nmf_iterations") => equals("topic_algorithm", "nmf"),
            ("topic_modeling", "lda_iterations") => equals("topic_algorithm", "lda"),
            ("focus_terms", "selected_only") => require(
                get("term_source") != "keywords",
                "term_source",
                "feature_terms",
            ),
            ("focus_terms", "project_keywords_only") => require(
                get("term_source") != "feature_terms",
                "term_source",
                "keywords",
            ),
            ("save_csv" | "save_png" | "save_xlsx" | "save_html_report", _) => {
                let switch = match panel.kind.as_str() {
                    "save_csv" => "export_csv",
                    "save_png" => "export_png",
                    "save_xlsx" => "export_xlsx",
                    _ => "export_html_report",
                };
                require(key == switch || get(switch) != "false", switch, "true")
            }
            _ => Shown,
        }
    }
    pub(super) fn visible(&self, i: usize) -> bool {
        self.active(i)
            && self.node.as_ref().is_none_or(|panel| {
                panel.details == panel.is_detail(i, &self.fields[i])
                    && panel.level(i, &self.fields[i]) <= panel.tier
            })
    }
    /// Resolve a catalog parameter against the controls actually built by
    /// graph::commands::fields. A checklist, table or legacy scalar may replace
    /// the text control. Never change a setting to make a hidden field appear.
    pub(super) fn coach_index(&self, key: &str) -> Option<usize> {
        if key.is_empty() {
            return None;
        }
        let find = |name: &str| self.fields.iter().position(|field| field.key == name);
        find(key).or_else(|| match (self.node_kind()?, key) {
            ("filter_by_metadata", "values_text") => find("values").or_else(|| find("conditions")),
            ("filter_by_metadata", "field" | "operator") => find("conditions"),
            ("filter_by_metadata", "conditions") => find("_additional_conditions"),
            ("conditional_router", "values_text") => find("values").or_else(|| find("value")),
            ("deduplicate_documents", "dedupe_keys_text")
            | ("group_compare", "comparison_groups_text")
            | ("join_results", "join_keys_text")
            | ("select_dictionary_tables", "selected_table_ids_text")
            | ("split_corpus", "splits_text")
            | ("overlay_dictionary_rules", "overlay_rows_text") => find(key.strip_suffix("_text")?),
            _ => None,
        })
    }
    pub(super) fn destination(&self, requested: usize) -> Option<(usize, Option<String>)> {
        if self
            .library
            .as_ref()
            .is_some_and(|l| !l.can_target(requested))
        {
            return None;
        }
        Some(match self.visibility(requested) {
            Visibility::Shown => (requested, None),
            Visibility::Hidden if self.field_visibility.is_some() => {
                return self.conditional_destination(requested);
            }
            Visibility::Hidden => return None,
            Visibility::Requires(name, value) => {
                let i = self.fields.iter().position(|field| field.key == name)?;
                if !self.active(i) {
                    return None;
                }
                let hint = self.fields[i].instruction(&self.fields[requested].label, value)?;
                (i, Some(hint))
            }
        })
    }
    pub(super) fn coach_target(&mut self, requested: usize) -> Option<CoachTarget> {
        let (index, hint) = self.destination(requested)?;
        if let Some(panel) = self.node.as_mut() {
            panel.details = panel.is_detail(index, &self.fields[index]);
            panel.tier = panel.tier.max(panel.level(index, &self.fields[index]));
        }
        Some(CoachTarget {
            index,
            requested,
            hint,
            proposal: None,
            pending: Rc::new(Cell::new(true)),
        })
    }
    pub(super) fn node_tab(&self, i: usize) -> Option<&'static str> {
        self.node.as_ref().map(|panel| {
            if panel.is_detail(i, &self.fields[i]) {
                "节点与连线"
            } else {
                match panel.level(i, &self.fields[i]) {
                    Tier::Basic => "参数设置",
                    Tier::Advanced => "参数设置 · 高级",
                    Tier::Expert => "参数设置 · 专家",
                }
            }
        })
    }
    pub(super) fn section(&self, i: usize) -> Option<&'static str> {
        let panel = self.node.as_ref()?;
        if panel.is_detail(i, &self.fields[i]) || i < 2 {
            return None;
        }
        Some(match (panel.kind.as_str(), self.fields[i].key.as_str()) {
            ("tokenize", "use_custom_lexicon") => "词典与短语",
            ("tokenize", "english_lemma") => "英文处理",
            ("tokenize", "keep_original_order") => "词序与组合词",
            ("keyword_extraction", "top_k_project") => "项目汇总",
            ("keyword_extraction", "yake_include_title") => "YAKE 候选短语",
            ("keyword_extraction", "rank_window") => "词图排序",
            ("keyword_extraction", "term_support")
                if matches!(
                    self.fields[2].value.as_str(),
                    "rake" | "c_value" | "nc_value"
                ) =>
            {
                "短语筛选"
            }
            ("clean_text", "normalize_whitespace") => "格式与字符",
            ("normalize_metadata", "split_delimiters") => "拆分与年份",
            ("dictionary_input", "apply_standard_terms") => "词项映射与过滤",
            ("filter_terms", "filter_numeric_tokens") => "保留与排除",
            _ => return None,
        })
    }
}
impl Panel {
    fn level(&self, i: usize, field: &Item) -> Tier {
        if self.is_detail(i, field) || i < 2 {
            Tier::Basic
        } else {
            parameter_tier(&self.kind, &field.key)
        }
    }
    fn last_level(&self, form: &Form) -> Tier {
        (2..self.end)
            .map(|i| self.level(i, &form.fields[i]))
            .max()
            .unwrap_or_default()
    }
    pub(super) fn levels(
        &self,
        form: &Form,
        p: Palette,
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Option<Div> {
        let max = self.last_level(form);
        if self.details || max == Tier::Basic {
            return None;
        }
        let select = cx.listener(|s, &tier: &Tier, w, cx| {
            let Some(e) = s.editor.as_mut() else { return };
            if let Some(node) = e.form.node.as_mut() {
                node.tier = tier;
            }
            e.expanded = None;
            e.guide.take();
            reset(&e.scroll);
            e.focus(w, cx);
            cx.notify();
        });
        let label = |level: Tier| (level.label(), self.tier == level, level);
        let options = if max == Tier::Expert {
            let levels = [Tier::Basic, Tier::Advanced, Tier::Expert];
            let tabs = Tabs::labels("node-tiers", p, levels.map(label), false, select);
            probe_segments(
                row().flex_shrink_0().child(tabs),
                levels.map(|level| level.id().into()),
                studio,
            )
        } else {
            let levels = [Tier::Basic, Tier::Advanced];
            let tabs = Tabs::labels("node-tiers", p, levels.map(label), false, select);
            probe_segments(
                row().flex_shrink_0().child(tabs),
                levels.map(|level| level.id().into()),
                studio,
            )
        };
        let hidden = (2..self.end)
            .filter(|&i| form.active(i) && self.level(i, &form.fields[i]) > self.tier)
            .count();
        let detail = if hidden == 0 {
            "显示全部适用参数".to_owned()
        } else {
            format!("另有 {hidden} 项，沿用当前值")
        };
        Some(
            row()
                .w_full()
                .h(px(39.))
                .px(px(22.))
                .pb(px(5.))
                .gap(px(12.))
                .flex_shrink_0()
                .child(options)
                .child(tiny(detail, p).min_w_0().truncate()),
        )
    }
    fn is_detail(&self, i: usize, field: &Item) -> bool {
        (!self.copy && (i < 2 || matches!(field.kind, Kind::Info))) || i >= self.end
    }
    pub(super) fn tab_target(&self, index: usize, item: &Item) -> Option<&'static str> {
        let detail = self.is_detail(index, item);
        if !self.copy && self.end != 2 && self.details != detail {
            return Some(if detail {
                "node-details"
            } else {
                "node-settings"
            });
        }
        let need = self.level(index, item);
        (need > self.tier).then_some(need.id())
    }
    pub(super) fn tabs(&self, p: Palette, studio: &Studio, cx: &Context<Studio>) -> Div {
        let pages = if self.copy || self.end == 2 {
            let (label, id) = if self.details {
                ("节点与连线", "node-details")
            } else {
                ("参数设置", "node-settings")
            };
            probe(row().child(GlassForm::new(p).section(label)), id)
        } else {
            let tabs = Tabs::icon_labels(
                "node-pages",
                p,
                [
                    (Icon::SlidersHorizontal, "参数设置", !self.details, false),
                    (Icon::Workflow, "节点与连线", self.details, true),
                ],
                false,
                cx.listener(|s, &details: &bool, w, cx| {
                    let Some(e) = s.editor.as_mut() else {
                        return;
                    };
                    if let Some(n) = e.form.node.as_mut() {
                        n.details = details;
                    }
                    e.expanded = None;
                    reset(&e.scroll);
                    e.focus(w, cx);
                    cx.notify();
                }),
            );
            probe_segments(
                row().w(px(284.)).flex_shrink_0().child(tabs),
                ["node-settings".into(), "node-details".into()],
                studio,
            )
        };
        row()
            .px(px(22.))
            .h(px(49.))
            .gap(px(6.))
            .flex_shrink_0()
            .w_full()
            .child(pages)
            .child(gap())
            .when(!self.details && !self.defaults.is_empty(), |d| {
                d.child(probe(
                    div().child(
                        GlassForm::new(p)
                            .tool("node-defaults", Icon::RefreshCw, "恢复默认参数")
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(e) = s.editor.as_mut() {
                                    e.reset_parameters(w, cx);
                                }
                            })),
                    ),
                    "node-defaults",
                ))
            })
    }
    pub(super) fn footer(&self, p: Palette, cx: &Context<Studio>) -> Div {
        row()
            .gap(px(8.))
            .min_w_0()
            .child(
                GlassForm::new(p)
                    .link("node-help", "参数说明  F1")
                    .on_click(cx.listener(|s, _, w, cx| s.open_guide(w, cx))),
            )
            .child(if self.restore {
                text("将应用默认参数", 12., teal(p)).truncate()
            } else {
                tiny("Ctrl + Enter 确认", p)
            })
    }
}
impl Editor {
    fn reset_parameters(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(panel) = self.form.node.as_mut() else {
            return;
        };
        let defaults = panel.defaults.clone();
        let end = 2 + defaults.len();
        self.controls.splice(
            2..panel.end,
            defaults
                .iter()
                .map(|item| Self::make_control(item, false, w, cx)),
        );
        self.form.fields.splice(2..panel.end, defaults);
        panel.end = end;
        panel.restore = true;
        panel.details = false;
        self.coach = None;
        self.expanded = None;
        self.guide.take();
        self.error = None;
        reset(&self.scroll);
        self.focus(w, cx);
        cx.notify();
    }
    pub(super) fn number(
        &self,
        input: &Entity<InputState>,
        item: &Item,
        p: Palette,
        studio: &Studio,
        cx: &Context<Studio>,
    ) -> Div {
        let Kind::Number(step) = item.kind else {
            unreachable!()
        };
        let stepper = {
            let key = item.key.clone();
            let input = input.clone();
            let current = input.read(cx).value();
            Stepper::new(
                "number-step",
                format!("{}，当前值 {}，调整步数", item.label, current),
                0,
                step.limits(current.as_str()),
                cx.listener(move |s, &delta: &i64, w, cx| {
                    let value = step.adjust(&key, input.read(cx).value().as_str(), delta);
                    input.update(cx, |state, cx| state.set_value(value, w, cx));
                    if let Some(e) = s.editor.as_mut() {
                        e.error = None;
                    }
                    cx.notify();
                }),
            )
        };
        let hint = item.current_hint();
        let range = if item.key == "rank_window" && step.min == Some(0.) && step.max == Some(64.) {
            "0 或 2 – 64".to_owned()
        } else {
            step.range()
        };
        let description = col()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .child(
                row()
                    .gap(px(9.))
                    .child(bold(item.label.clone(), 13.5, p.ink).line_height(px(19.)))
                    .when(!range.is_empty(), |d| {
                        d.child(tiny(range, p).flex_shrink_0())
                    }),
            )
            .when(!hint.is_empty(), |d| {
                d.child(GlassForm::new(p).hint(hint.to_owned()).line_height(px(18.)))
            });
        row()
            .w_full()
            .gap(px(7.))
            .flex_shrink_0()
            .child(description)
            .child(
                self.mark_probe(
                    studio,
                    col()
                        .w(px(102.))
                        .flex_shrink_0()
                        .child(Input::new(input).h(px(35.)).aria_label(item.label.clone())),
                    format!("form-input-{}", item.key),
                ),
            )
            .child(
                probe_segments(
                    row().flex_shrink_0().child(stepper),
                    [
                        format!("form-sub-{}", item.key),
                        format!("form-add-{}", item.key),
                    ],
                    studio,
                )
                .id(("form-stepper", input.entity_id())),
            )
    }
    pub(super) fn preferred_height(&self) -> f32 {
        let mut ordinary = 0f32;
        let mut details = 0f32;
        for (i, (f, control)) in self.form.fields.iter().zip(&self.controls).enumerate() {
            if self.form.node.is_none()
                && self.form.field_visibility.is_some()
                && !self.form.active(i)
            {
                continue;
            }
            let extra = if f.current_hint().is_empty() { 0. } else { 24. };
            let mut h = match &f.kind {
                Kind::Pick(_) if f.expandable => 65.,
                Kind::Cards(cards) => 34. + 71. * (cards.len().div_ceil(2) as f32),
                Kind::Line => 78.,
                Kind::Multi(h) => h + 47.,
                Kind::Table(_) => {
                    if let Control::Table(t) = control {
                        t.height() + 44.
                    } else {
                        80.
                    }
                }
                Kind::Number(_) => 48. - if extra > 0. { 11. } else { 0. },
                Kind::Checklist(..) => 64.,
                Kind::Info => {
                    74. + 24. * ((f.value.chars().count() / 38 + f.value.lines().count()) as f32)
                }
                _ => 51.,
            } + extra;
            if let Some(n) = &self.form.node {
                if n.is_detail(i, f) {
                    details += h;
                    continue;
                }
                if !self.form.active(i) || n.level(i, f) > n.tier {
                    continue;
                }
                if self.form.section(i).is_some() {
                    h += 32.;
                }
            }
            ordinary += h;
        }
        // Keep both pages anchored at the same place, even on a short form.
        let caption = if self.form.detail.is_empty() { 0. } else { 55. };
        if let Some(n) = &self.form.node {
            let reserve = match n.kind.as_str() {
                "corpus_input" => 314.,
                "semantic_keywords" | "topic_modeling" => 312.,
                "keyword_extraction" | "tokenize" if n.tier == Tier::Basic => 290.,
                "keyword_extraction" | "tokenize" => 460.,
                _ => 0.,
            };
            (ordinary + caption).max(details).max(reserve)
                + 196.
                + if n.last_level(&self.form) > Tier::Basic {
                    39.
                } else {
                    0.
                }
        } else {
            ordinary + caption + 152.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, Item, Step};
    use serde_json::json;
    #[test]
    fn precise_steps_respect_bounds_and_skip_invalid_window() {
        let s = Step::new(Some(&json!({"min":0,"max":1,"step":0.01})), &json!(0.2));
        assert_eq!(s.shift("weight", "0.29", true), "0.3");
        assert_eq!(s.shift("weight", "0", false), "0");
        assert_eq!(s.shift("weight", "0.999", true), "1");
        let w = Step::new(None, &json!(0));
        assert_eq!(w.shift("rank_window", "0", true), "2");
        assert_eq!(w.shift("rank_window", "2", false), "0");
    }
    #[test]
    fn stepper_uses_relative_counts_without_rounding_the_manual_value() {
        let s = Step::new(Some(&json!({"min":0,"max":1,"step":0.01})), &json!(0.2));
        assert_eq!(s.adjust("weight", "0.295", 1), "0.305");
        assert_eq!(s.adjust("weight", "0.295", -10), "0.195");
        assert_eq!(s.adjust("weight", "0.99", 10), "1");
        assert_eq!(s.adjust("weight", "invalid", 1), "0.2");
        assert_eq!(s.limits("0.00"), 0..=10);
        assert_eq!(s.limits("1"), -10..=0);
        assert_eq!(s.limits(""), -10..=10);
        let w = Step::new(None, &json!(0));
        assert_eq!(w.adjust("rank_window", "0", 10), "11");
        assert_eq!(w.adjust("rank_window", "11", -10), "0");
    }
    #[test]
    fn pair_and_network_settings_hide_only_inactive_controls() {
        for (kind, key, on, off, dependent) in [
            (
                "cooccurrence_analysis",
                "cooccurrence_unit",
                "window",
                "sentence",
                "cooccurrence_window",
            ),
            (
                "cooccurrence_analysis",
                "cooccurrence_unit",
                "window",
                "document",
                "cross_sentence",
            ),
            (
                "build_network",
                "binary_edges",
                "false",
                "true",
                "edge_source",
            ),
            (
                "graph_metrics",
                "unweighted_paths",
                "false",
                "true",
                "path_distance",
            ),
            (
                "community_detection",
                "community_method",
                "leiden",
                "label_propagation",
                "leiden_restarts",
            ),
            (
                "institution_keyword_analysis",
                "institution_keyword_counting",
                "full",
                "whole",
                "institution_keyword_aliases",
            ),
            (
                "institution_topic_analysis",
                "institution_topic_counting",
                "fractional",
                "whole",
                "institution_topic_delimiters",
            ),
        ] {
            let mut form = Form::new(
                "",
                vec![
                    Item::note("", ""),
                    Item::note("", ""),
                    Item::line(key, "", on),
                    Item::line(dependent, "", "11"),
                ],
            )
            .node(kind, false, 4, vec![]);
            assert!(form.active(3), "{kind}/{dependent}");
            form.fields[2].value = off.into();
            assert!(!form.active(3), "{kind}/{dependent}");
            form.fields[2].value = on.into();
            assert_eq!(form.fields[3].value, "11");
        }
    }
    #[test]
    fn switching_algorithms_preserves_other_parameter_drafts() {
        let mut f = Form::new(
            "关键词",
            vec![
                Item::note("", ""),
                Item::note("", ""),
                Item::line("keyword_method", "", "yake"),
                Item::line("rank_window", "", "5"),
                Item::line("yake_max_words", "", "2"),
                Item::line("nc_context_weight", "", "0.3"),
            ],
        )
        .node("keyword_extraction", false, 6, vec![]);
        assert!(f.visible(2) && !f.visible(4));
        f.node.as_mut().unwrap().tier = super::Tier::Expert;
        assert!(f.visible(4) && !f.visible(3) && !f.visible(5));
        f.fields[2].value = "textrank".into();
        assert!(f.visible(3) && !f.visible(4) && !f.visible(5));
        f.fields[2].value = "nc_value".into();
        assert!(f.visible(5) && !f.visible(3) && !f.visible(4));
        assert_eq!(f.fields[3].value, "5");
    }
    #[test]
    fn coaching_changes_pages_without_changing_settings() {
        let mut form = Form::new(
            "分词",
            vec![
                Item::line("_label", "", "原名称"),
                Item::flag("_enabled", "", true),
                Item::flag("enable_ngrams", "生成 n-gram", false),
                Item::line("ngram_min", "最少词数", "2"),
            ],
        )
        .node("tokenize", false, 4, vec![]);
        let label = form.coach_index("_label").unwrap();
        assert_eq!(form.coach_target(label).unwrap().index, 0);
        assert!(form.visible(0) && !form.visible(2));
        let min = form.coach_index("ngram_min").unwrap();
        let dependency = form.coach_target(min).unwrap();
        assert_eq!(dependency.index, 2);
        assert!(dependency.hint.unwrap().contains("生成 n-gram"));
        assert_eq!(dependency.requested, min);
        assert_eq!(form.fields[2].value, "false");
        assert!(!form.visible(0) && form.visible(2) && !form.visible(3));
        form.fields[2].value = "true".into();
        let target = form.coach_target(min).unwrap();
        assert_eq!(target.index, 3);
        assert!(target.hint.is_none());
        assert_eq!(form.fields[3].value, "2");
    }
    #[test]
    fn coaching_follows_each_required_option_and_respects_picker_labels() {
        let mut form = Form::new(
            "归一化",
            vec![
                Item::note("", ""),
                Item::note("", ""),
                Item::flag("normalize_numbers", "数字", false),
                Item::flag("normalize_time_expr", "时间", false),
                Item::line("normalization_order", "归一化顺序", "numbers_first"),
            ],
        )
        .node("normalize_text", false, 5, vec![]);
        for i in [2, 3] {
            assert!(!form.active(4));
            assert_eq!(form.coach_target(4).unwrap().index, i);
            form.fields[i].value = "true".into();
        }
        assert_eq!(form.coach_target(4).unwrap().index, 4);
        assert!(form.active(4));
        let mut form = Form::new(
            "抽样",
            vec![
                Item::note("", ""),
                Item::note("", ""),
                Item::pick(
                    "_sample_by",
                    "依据",
                    "size",
                    vec![("ratio".into(), "按比例".into())],
                ),
                Item::line("sample_ratio", "比例", "0.2"),
            ],
        )
        .node("sample_corpus", false, 4, vec![]);
        let target = form.coach_target(3).unwrap();
        assert_eq!(target.index, 2);
        assert!(target.hint.unwrap().contains("按比例"));
        assert_eq!(form.fields[2].value, "size");
        form.fields[2].kind = super::Kind::Pick(vec![]);
        assert!(form.coach_target(3).is_none());
    }
    #[test]
    fn coaching_resolves_only_existing_controls_and_known_node_aliases() {
        let mut form = Form::new(
            "映射",
            vec![
                Item::note("", ""),
                Item::note("", ""),
                Item::line("body", "", ""),
            ],
        );
        assert_eq!(form.coach_index(""), None);
        assert_eq!(form.coach_index("body_text"), None);
        assert_eq!(form.coach_index("body"), Some(2));
        assert_eq!(form.coach_target(2).unwrap().index, 2);
        for (node, param, control) in [
            ("filter_by_metadata", "field", "conditions"),
            ("filter_by_metadata", "operator", "conditions"),
            ("filter_by_metadata", "values_text", "conditions"),
            ("filter_by_metadata", "values_text", "values"),
            ("conditional_router", "values_text", "value"),
            ("conditional_router", "values_text", "values"),
            ("deduplicate_documents", "dedupe_keys_text", "dedupe_keys"),
            (
                "group_compare",
                "comparison_groups_text",
                "comparison_groups",
            ),
            ("join_results", "join_keys_text", "join_keys"),
            (
                "select_dictionary_tables",
                "selected_table_ids_text",
                "selected_table_ids",
            ),
            ("split_corpus", "splits_text", "splits"),
            (
                "overlay_dictionary_rules",
                "overlay_rows_text",
                "overlay_rows",
            ),
            (
                "normalize_metadata",
                "country_aliases_text",
                "country_aliases_text",
            ),
        ] {
            form = form.node(node, false, 3, vec![]);
            form.fields[2].key = control.into();
            assert_eq!(form.coach_index(param), Some(2), "{node}.{param}");
            assert_eq!(form.coach_target(2).unwrap().index, 2);
            assert!(form.visible(2));
        }
    }
}
