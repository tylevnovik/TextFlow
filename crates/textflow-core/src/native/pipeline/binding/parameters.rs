//! Explain only registered settings. Keeping the display values bounded is
//! important here: queries, inline tables, plugin options and text dictionaries
//! belong to the protected project snapshot, not to every step in the log.
use super::NodeBinding;
use crate::workflow::{Node, Param, ParameterState, parameter_state, parameter_tier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use textflow_compute::Options;

#[derive(Debug, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub level: String,
    pub requested: String,
    pub value: String,
    pub source: String,
    pub condition: String,
    #[serde(default = "active")]
    pub active: bool,
}

/// Preserve the editable node, including dormant user choices. Only known
/// table parameters whose catalog conditions are false leave the plan key.
pub(in crate::native::pipeline) fn effective_config(node: &Node) -> std::borrow::Cow<'_, Value> {
    use std::borrow::Cow;
    let kind = node.node_type.as_str();
    let mut config = Cow::Borrowed(&node.config);
    if textflow_compute::frame::Step::from_kind(kind).is_some()
        && let Some(def) = crate::workflow::registry().get(kind)
    {
        let get = |k: &str| {
            node.config
                .get(k)
                .or_else(|| def.parameter(k).map(|p| &p.default_value))
                .map_or("", simple)
        };
        for p in &def.params {
            let key = p.param_id.as_str();
            if node.config.get(key).is_some()
                && parameter_state(kind, key, get) != ParameterState::Shown
                && let Some(map) = config.to_mut().as_object_mut()
            {
                map.shift_remove(key);
            }
        }
    }
    config
}

fn active() -> bool {
    true
}
fn simple(v: &Value) -> &str {
    match v {
        Value::String(s) => s,
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        _ => "",
    }
}
fn display(p: &Param, v: &Value) -> String {
    match v {
        Value::Null => "未指定".into(),
        Value::Number(n) => n.to_string(),
        Value::Bool(true) => "开".into(),
        Value::Bool(false) => "关".into(),
        Value::String(s) if s.is_empty() => "空".into(),
        Value::String(s) if p.param_id == "review_set" => crate::views::reviews::description(s),
        Value::String(s) if p.param_id == "history_rows" => {
            let n = s
                .split_once('|')
                .map_or(0, |(_, ids)| ids.split(',').count());
            format!("原表选集 · {n} 行")
        }
        Value::String(s)
            if p.kind == "enum"
                && s.len() <= 96
                && (p
                    .options
                    .iter()
                    .any(|item| item == v || item["value"] == *v)
                    || s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))) =>
        {
            p.options
                .iter()
                .find(|item| item["value"] == *v)
                .and_then(|item| item["label"].as_str())
                .unwrap_or(s)
                .into()
        }
        Value::String(s) => format!("已填写 · {} 字", s.chars().count()),
        Value::Array(a) => format!("{} 项", a.len()),
        Value::Object(m) => format!("{} 项", m.len()),
    }
}
fn effective(n: &Node, k: &str, o: &Options) -> Option<Value> {
    let v = match (n.node_type.as_str(), k) {
        ("focus_terms", "term_source") => json!(o.focus.as_ref()?.from.source()),
        ("focus_terms", "term_field") => json!(o.focus.as_ref()?.from.field()),
        ("tokenize", "phrase_matching") => json!(o.phrase_matching),
        ("tokenize", "use_phrase_lexicon") => json!(o.use_phrase_lexicon),
        ("tokenize", "preserve_domain_phrases") => {
            json!(o.preserve_domain_phrases && o.use_phrase_lexicon)
        }
        ("tokenize", "use_custom_lexicon") => json!(o.use_custom_lexicon),
        ("normalize_text", "apply_regex_rules") => json!(o.apply_regex_rules),
        ("apply_dictionary_rules", "apply_standard_terms") => json!(o.apply_standard_terms),
        ("apply_dictionary_rules", "apply_synonym_map") => json!(o.apply_synonym_map),
        ("apply_dictionary_rules", "apply_near_synonym_map") => json!(o.apply_near_synonym_map),
        ("apply_dictionary_rules", "apply_stopwords") => json!(o.apply_stopwords),
        ("apply_dictionary_rules", "check_rewritten_stopwords") => json!(o.checks_after_rewrite()),
        ("apply_dictionary_rules", "apply_exclusion_terms") => json!(o.apply_exclusion_terms),
        ("keyword_extraction", "keyword_method") => json!(o.keyword_method),
        ("keyword_clustering", "keyword_cluster_k") => {
            json!(o.branches.as_ref()?.keyword_cluster_k)
        }
        ("document_clustering", "document_cluster_k") => json!(o.cluster_k),
        ("technology_indicators", "indicator_current_year") => {
            json!(o.technology.as_ref()?.indicator_current_year)
        }
        ("semantic_neighbors", "neighbor_limit") => {
            json!(o.semantic.as_ref()?.analysis.neighbor_k())
        }
        ("semantic_duplicates", "duplicate_limit") => {
            json!(o.semantic.as_ref()?.analysis.duplicate_k())
        }
        ("semantic_search", "search_limit") => json!(o.semantic.as_ref()?.analysis.search_k()),
        ("semantic_rerank", "rerank_limit") => {
            let s = o.semantic.as_ref()?;
            let k = s.analysis.search_k();
            json!(if s.rerank_limit == 0 {
                k
            } else {
                s.rerank_limit.min(k)
            })
        }
        (s, "topic_terms") if s.starts_with("semantic_") => {
            json!(o.semantic.as_ref()?.analysis.terms_per_topic())
        }
        (s, "backend") if s.starts_with("semantic_") => json!(o.semantic.as_ref()?.backend),
        _ => return None,
    };
    Some(v)
}

impl NodeBinding {
    fn model_input(&mut self, kind: &str, plan: &crate::semantic::Plan) {
        use crate::semantic::{ClassificationSource, TextSource};
        let classifier = match kind {
            "semantic_sentiment" => Some(plan.sentiment_options.source),
            "semantic_zero_shot" => Some(plan.zero_shot_options.source),
            "semantic_stance" => Some(plan.stance_options.source),
            _ => None,
        };
        let src = if let Some(s) = classifier {
            match s {
                ClassificationSource::Body => "导入正文，仅去掉与标题相同的独立首行",
                ClassificationSource::Title => "文档标题",
                ClassificationSource::Original => "导入正文",
            }
        } else if kind == "semantic_embedding"
            && let Some(embedding) = &plan.embedding
        {
            match embedding.source {
                TextSource::Terms => {
                    self.settings
                        .insert("模型实际输入".into(), "当前词项按顺序用空格拼接".into());
                    return;
                }
                TextSource::Original => "导入正文",
                TextSource::TitleBody => "标题和导入正文，已含同名首行时不再加标题",
            }
        } else if kind == "semantic_ner" {
            "导入正文"
        } else {
            return;
        };
        self.settings.insert("模型实际输入".into(), src.into());
        self.notices.push(format!("模型读取{src}。清洗和词项过滤不会改写这份输入。需要脱敏时，请先检查语料中的标题与正文。"));
    }

    pub(super) fn resolve(&mut self, n: &Node, o: &Options) {
        let kind = n.node_type.as_str();
        self.engine = env!("CARGO_PKG_VERSION").into();
        let Some(def) = crate::workflow::registry().get(kind) else {
            if let Some(digest) = kind.strip_prefix("wasm_") {
                self.settings.insert("插件内容摘要".into(), digest.into());
                self.notices
                    .push("插件参数保存在项目快照内。这里不重复展示自定义内容。".into());
            }
            return;
        };
        let get = |k: &str| {
            if kind == "institution_topic_analysis" && k == "institution_topic_basis" {
                return if o.institution_topic_k.is_some() {
                    "refit"
                } else if o.institution_keyword_members {
                    "keyword_members"
                } else {
                    "document_members"
                };
            }
            if kind == "focus_terms"
                && k == "term_source"
                && let Some(f) = &o.focus
            {
                return f.from.source();
            }
            if k == "_sample_by" {
                return if n.config["sample_ratio"].is_number() {
                    "ratio"
                } else {
                    "size"
                };
            }
            n.config
                .get(k)
                .or_else(|| def.parameter(k).map(|p| &p.default_value))
                .map_or("", simple)
        };
        if kind == "tokenize" && o.lowercase_english && o.preserve_english_case {
            self.notices
                .push("清洗时已把英文转为小写。分词保留的是清洗后的大小写，无法还原原文。".into());
        }
        if let Some(plan) = o.semantic.as_ref()
            && kind.starts_with("semantic_")
        {
            self.model_input(kind, plan);
            self.settings
                .insert("本轮推理引擎".into(), format!("{:?}", plan.backend));
            if let Some(emb) = &plan.embedding
                && (kind == "semantic_embedding" || !crate::semantic_nodes::INPUTS.contains(&kind))
            {
                self.settings.insert(
                    "向量来源".into(),
                    format!(
                        "{} · {:?} · 每批 {} 条",
                        emb.model, emb.unit, plan.batch_size
                    ),
                );
            }
        }
        let images = if matches!(kind, "save_png" | "save_svg") {
            crate::export::ImageInputs::read(self.inputs.iter().map(|i| i.key.as_str()))
        } else {
            Default::default()
        };
        if let Some(note) = images.note() {
            self.notices.push(note.into());
        }
        for p in &def.params {
            let key = p.param_id.as_str();
            let configured = n.config.get(key);
            let requested = configured.unwrap_or(&p.default_value);
            let compiled = effective(n, key, o);
            let changed = compiled.as_ref().is_some_and(|v| v != requested);
            let value = compiled.as_ref().unwrap_or(requested);
            let mut entry = Setting {
                key: key.into(),
                label: p.label.clone(),
                level: parameter_tier(kind, key).label().into(),
                requested: configured.map_or_else(|| "未设置".into(), |v| display(p, v)),
                value: display(p, value),
                source: if configured.is_some() {
                    "节点配置"
                } else {
                    "目录默认值"
                }
                .into(),
                condition: String::new(),
                active: true,
            };
            let state = if let Some(why) = images.inactive_reason(key) {
                ParameterState::NeedsInput("render_in", why)
            } else if kind == "apply_dictionary_rules"
                && key == "check_rewritten_stopwords"
                && (!o.apply_stopwords
                    || !(o.apply_standard_terms || o.apply_synonym_map || o.apply_near_synonym_map))
            {
                ParameterState::NeedsInput(
                    "dictionary_set_in",
                    "需启用停用词和至少一类改写规则。请同时核对词表输入总开关。",
                )
            } else if kind == "network_chart"
                && key.starts_with("vertex_")
                && !self.inputs.iter().any(|i| i.port == "vertices_in")
            {
                ParameterState::NeedsInput("vertices_in", "接入顶点属性表后生效。")
            } else if kind == "focus_terms"
                && key == "project_keywords_only"
                && o.focus.as_ref().is_some_and(|f| {
                    matches!(
                        f.from,
                        textflow_compute::Candidates::DocumentKeywords
                            | textflow_compute::Candidates::ProjectKeywords
                    )
                })
            {
                ParameterState::NeedsInput(
                    "term_table_in",
                    "仅连接混合关键词表时使用。分范围端口已决定候选词的来源。",
                )
            } else {
                parameter_state(kind, key, get)
            };
            if state == ParameterState::Hidden {
                entry.active = false;
                entry.source = "当前选项未启用".into();
                entry.value = "不参与".into();
            } else if let ParameterState::NeedsInput(_, hint) = state {
                entry.source = "未启用".into();
                entry.value = "不参与".into();
                entry.active = false;
                entry.condition = hint.into();
            } else if let ParameterState::Requires(k, shows) = state {
                entry.source = "未启用".into();
                entry.value = "不参与".into();
                entry.active = false;
                entry.condition = if k == "_sample_by" {
                    "取决于抽样单位".into()
                } else if let Some(trigger) = def.parameter(k) {
                    format!(
                        "取决于「{}」 · 当前 {}",
                        trigger.label,
                        display(trigger, n.config.get(k).unwrap_or(&trigger.default_value))
                    )
                } else {
                    format!("需 {k} = {shows}")
                };
            } else if kind == "normalize_text"
                && key == "regex_rule_priority"
                && !o.apply_regex_rules
            {
                entry.source = "正则规则关闭".into();
                entry.value = "不参与".into();
                entry.active = false;
            } else if kind == "tokenize"
                && key == "phrase_matching"
                && (!o.use_phrase_lexicon || !o.preserve_domain_phrases)
            {
                entry.source = "短语保护关闭".into();
                entry.value = "不参与".into();
                entry.active = false;
            } else if changed || configured.is_none() && compiled.is_some() {
                entry.source = match (kind, key) {
                    ("focus_terms", "term_source" | "term_field") => "候选词输入端口",
                    ("keyword_extraction", "keyword_method") => "引擎默认算法",
                    ("tokenize", "phrase_matching") => "切词匹配口径",
                    ("tokenize", "preserve_domain_phrases") => "短语词表开关",
                    ("technology_indicators", "indicator_current_year") => "固定的基准年份",
                    ("semantic_rerank", "rerank_limit") => "上游检索候选上限",
                    (s, "neighbor_limit" | "duplicate_limit" | "search_limit")
                        if s.starts_with("semantic_") =>
                    {
                        "向量候选上限"
                    }
                    (s, "topic_terms") if s.starts_with("semantic_") => "每组关键词上限",
                    ("tokenize" | "apply_dictionary_rules" | "normalize_text", _)
                        if *value == false && *requested == true =>
                    {
                        "词表输入总开关"
                    }
                    _ => "编译后的参数",
                }
                .into();
            }
            if !entry.active && textflow_compute::frame::Step::from_kind(kind).is_some() {
                entry.requested.clone_from(&entry.value);
            }
            self.parameters.push(entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn explain(kind: &str, config: Value, o: &Options) -> NodeBinding {
        let mut b = NodeBinding::default();
        b.resolve(
            &Node {
                node_type: kind.into(),
                config,
                ..Default::default()
            },
            o,
        );
        b
    }
    #[test]
    fn settings_respect_compiled_switches_and_do_not_publish_private_payloads() {
        let o = Options {
            apply_stopwords: false,
            lowercase_english: true,
            preserve_english_case: true,
            ..Default::default()
        };
        let b = explain(
            "apply_dictionary_rules",
            json!({"apply_stopwords":true,"extension":"SHOULD_NOT_LEAK"}),
            &o,
        );
        let item = b
            .parameters
            .iter()
            .find(|p| p.key == "apply_stopwords")
            .unwrap();
        assert_eq!(
            (&*item.requested, &*item.value, &*item.source),
            ("开", "关", "词表输入总开关")
        );
        let saved = serde_json::to_string(&b).unwrap();
        assert!(!saved.contains("SHOULD_NOT_LEAK"));
        assert_eq!(
            serde_json::to_string(&serde_json::from_str::<NodeBinding>(&saved).unwrap()).unwrap(),
            saved
        );
        let b = explain("tokenize", json!({"enable_ngrams":false,"ngram_min":2}), &o);
        assert!(b.notices.iter().any(|s| s.contains("小写")));
        assert!(
            b.parameters
                .iter()
                .any(|p| p.key == "ngram_min" && p.value == "不参与" && !p.condition.is_empty())
        );
        let b = explain("table_input", json!({"table_text":"PRIVATE_DATA"}), &o);
        assert!(!serde_json::to_string(&b).unwrap().contains("PRIVATE_DATA"));
    }
    #[test]
    fn distinguishes_cleaned_tokens_from_classifier_source_in_same_round() {
        let mut plan = Box::<crate::semantic::Plan>::default();
        plan.embedding = Some(crate::semantic::Embedding {
            source: crate::semantic::TextSource::Terms,
            ..Default::default()
        });
        plan.stance_options.source = crate::semantic::ClassificationSource::Title;
        let o = Options {
            semantic: Some(plan),
            ..Default::default()
        };
        let stance = explain("semantic_stance", json!({"claim":"not for output"}), &o);
        assert_eq!(stance.settings["模型实际输入"], "文档标题");
        assert!(stance.notices.iter().any(|msg| msg.contains("脱敏")));
        let emb = explain("semantic_embedding", json!({}), &o);
        assert!(emb.settings["模型实际输入"].contains("当前词项"));
        assert!(emb.notices.iter().all(|msg| !msg.contains("脱敏")));
    }

    #[test]
    fn effective_limits_use_the_actual_embedding_round_and_preserve_the_request() {
        let mut o = Options::default();
        let mut sem = Box::<crate::semantic::Plan>::default();
        sem.analysis.search = true;
        sem.analysis.top_k = 7;
        sem.analysis.search_limit = 0;
        sem.embedding = Some(Default::default());
        o.semantic = Some(sem);
        let b = explain(
            "semantic_search",
            json!({"search_limit":0,"query":"SECRET_QUERY"}),
            &o,
        );
        let item = b
            .parameters
            .iter()
            .find(|p| p.key == "search_limit")
            .unwrap();
        assert_eq!((&*item.requested, &*item.value), ("0", "7"));
        assert!(b.settings.contains_key("向量来源"));
        assert!(!serde_json::to_string(&b).unwrap().contains("SECRET_QUERY"));
    }
}
