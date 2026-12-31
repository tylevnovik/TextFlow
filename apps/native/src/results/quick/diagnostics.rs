//! The quick trial and full run share the request builder. Preview only the
//! selected documents, never extra rows from the result grid or the corpus.
use super::*;

pub(super) fn preparation_options(v: &Value, out: &mut Value) -> Result<()> {
    out["preview_stages"] = (v["preview_three"] == true).into();
    out["protect_negations"] =
        (v["short_reviews"] == true || v["protect_negations"] == true).into();
    out["normalize_time_expr"] = (v["normalize_time_expr"] == true).into();
    for key in ["phrase_matching", "language_mode", "tokenizer_backend"] {
        if let Some(value) = v[key].as_str() {
            out[key] = value.into();
        }
    }
    if v["english_lemma"] == true {
        out["english_lemma"] = true.into();
        out["lemma_exceptions_text"] = field(v, "lemma_exceptions_text").trim().into();
    }
    if let Some(text) = v["min_document_frequency"].as_str() {
        let n = text
            .trim()
            .parse::<usize>()
            .context("最少出现文档数须为正整数")?;
        ensure!(n > 0, "最少出现文档数须为正整数");
        out["min_document_frequency"] = n.into();
    }
    if let Some(text) = v["max_token_length"].as_str() {
        let n = text
            .trim()
            .parse::<usize>()
            .context("最大词长须为非负整数，0 表示不限")?;
        ensure!(
            n == 0 || n as u64 >= out["min_token_length"].as_u64().unwrap_or(1),
            "最大词长不能小于最小词长，填 0 表示不限"
        );
        out["max_token_length"] = n.into();
    }
    Ok(())
}

fn reason(key: &str) -> &'static str {
    match key {
        "before_filter_length" => "切词长度不足",
        "exclusion" => "排除词",
        "stopwords" => "停用词",
        "min_length" => "短于最小词长",
        "max_length" => "超过最大词长",
        "numeric" => "纯数字",
        "min_tf" => "低于最低词频",
        "min_df" => "未达到最少篇数",
        "pos" => "词性过滤",
        "language" => "语言过滤片段",
        "unrecognized" => "未识别字符",
        _ => "其他",
    }
}
fn number(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_default()
}

fn reasons(stats: &Value) -> String {
    let mut parts = vec![];
    for key in [
        "min_length",
        "max_length",
        "min_tf",
        "min_df",
        "before_filter_length",
        "numeric",
        "stopwords",
        "exclusion",
        "pos",
        "language",
        "unrecognized",
    ] {
        let n = number(stats, key);
        if n > 0 {
            parts.push(format!("{} {n}", reason(key)));
        }
    }
    if parts.is_empty() {
        "未发现词项被过滤".into()
    } else {
        parts.join("，")
    }
}

pub(super) fn summary(meta: &Value) -> String {
    let s = &meta["preparation"];
    let o = &meta["options"];
    let matching = match field(o, "phrase_matching") {
        "legacy" => "旧版兼容，允许子串",
        "substring" => "允许词内子串",
        _ => "按词界",
    };
    let language = match field(o, "language_mode") {
        "auto" => "自动",
        "zh" => "中文",
        "en" => "英文",
        _ => "多语混合",
    };
    let tokenizer = match field(o, "tokenizer_backend") {
        "character" => "汉字逐字切分",
        "jieba_exact" => "Jieba 仅词典",
        _ => "Jieba 词典与新词识别",
    };
    let time = if o["normalize_time_expr"] == true {
        "开"
    } else {
        "关"
    };
    let mut lines = vec![
        format!(
            "非空原文 {} 篇 → 清洗 {} 篇 → 规范化 {} 篇",
            number(s, "input_documents"),
            number(s, "clean_documents"),
            number(s, "normalized_documents")
        ),
        format!("{language}，{tokenizer}，时间表达式规范化{time}。"),
        format!(
            "切词 {} 篇 / {} 词次 → {} {} 篇 / {} 词次 → 保留 {} 篇 / {} 词次",
            number(s, "tokenized_documents"),
            number(s, "tokenized_terms"),
            if meta["include_dictionary"] == true {
                "词典"
            } else {
                "跳过词典"
            },
            number(s, "dictionary_documents"),
            number(s, "dictionary_terms"),
            number(meta, "document_count").saturating_sub(number(s, "empty_documents")),
            number(meta, "token_count")
        ),
        format!(
            "{} 篇未保留词项。{}",
            number(s, "empty_documents"),
            reasons(s)
        ),
        format!(
            "短语{matching}。最小词长 {}，最大词长 {}，最少出现 {} 篇。",
            number(o, "min_token_length"),
            o["max_token_length"]
                .as_u64()
                .map_or("不限".to_owned(), |v| v.to_string()),
            o["min_document_frequency"].as_u64().unwrap_or(1)
        ),
    ];
    if o["protect_negations"] == true {
        lines.push(
            "已保留连续的否定搭配，如“不满意”“没问题”。词频统计出现次数，不能推断态度或人数。"
                .to_owned(),
        );
    }
    if o["english_lemma"] == true {
        let exceptions = field(o, "lemma_exceptions_text");
        lines.push(format!(
            "英文词形还原已开启，保留词形列表为「{}」。",
            if exceptions.is_empty() {
                "空"
            } else {
                exceptions
            }
        ));
    }
    lines.join("\n")
}

fn tokens(row: &Value, key: &str) -> String {
    let values = rows(&row[key]);
    if values.is_empty() {
        return "（无词项）".into();
    }
    values
        .iter()
        .filter_map(Value::as_str)
        .map(|s| clip(s, 80))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn trace_lines(row: &Value, keyword_source: Option<&Value>) -> String {
    let mut lines = vec![
        format!("原文    {}", field(row, "raw_text")),
        format!("清洗    {}", field(row, "clean_text")),
        format!("规范化    {}", field(row, "normalized_text")),
        format!("切词    {}", tokens(row, "tokens")),
        format!("词典处理    {}", tokens(row, "applied_tokens")),
        format!("最终保留    {}", tokens(row, "filtered_tokens")),
        reasons(&row["preparation"]),
    ];
    let examples = rows(&row["drop_examples"])
        .iter()
        .map(|pair| {
            format!(
                "{}（{}）",
                pair[0].as_str().unwrap_or_default(),
                reason(pair[1].as_str().unwrap_or_default())
            )
        })
        .collect::<Vec<_>>();
    if !examples.is_empty() {
        lines.push(format!("过滤示例    {}", examples.join("、")));
    }
    for hit in rows(&row["word_rules"]) {
        let kind = dictionary::dictionary_label(field(hit, "rule_type"));
        let to = if hit["action"] == "drop" {
            "移除"
        } else {
            hit["target_term"].as_str().unwrap_or("保留")
        };
        let source = if hit["rule_type"] == "review_negation" {
            field(hit, "rule_key")
        } else {
            field(hit, "source_term")
        };
        lines.push(format!(
            "词序 {} · {kind}    {} → {to}",
            hit["position"], source
        ));
    }
    if let Some(src) = keyword_source {
        for (key, label) in [("title", "YAKE 标题"), ("keyword_field", "YAKE 导入关键词")] {
            if let Some(value) = src[key].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("{label}    {value}"));
            }
        }
    }
    lines.join("\n")
}

#[derive(Clone, Copy)]
pub(crate) enum Repeat {
    KeepSingles,
    Full,
}

impl Repeat {
    pub(crate) fn available(self, meta: &Value) -> bool {
        match self {
            Self::KeepSingles => {
                number(&meta["preparation"], "min_length") > 0
                    && number(&meta["options"], "min_token_length") > 1
                    && number(&meta["preparation"], "empty_documents") > 0
            }
            Self::Full => {
                meta["form_values"]["preview_three"] == true
                    && rows(&meta["all_doc_ids"]).len() > rows(&meta["doc_ids"]).len()
            }
        }
    }
}

fn repeat_request(meta: &Value, mode: Repeat) -> Result<(Value, Value)> {
    let mut values = meta["form_values"].clone();
    ensure!(values.is_object(), "未找到上次参数，请重新打开快速统计");
    let ids = if meta["all_doc_ids"].is_array() {
        &meta["all_doc_ids"]
    } else {
        &meta["doc_ids"]
    };
    ensure!(!rows(ids).is_empty(), "未找到原统计范围，请重新选择语料");
    match mode {
        Repeat::KeepSingles => values["min_token_length"] = "1".into(),
        Repeat::Full => values["preview_three"] = false.into(),
    }
    Ok((values, ids.clone()))
}

fn warning(meta: &Value) -> String {
    let s = &meta["preparation"];
    let empty = number(s, "empty_documents");
    if number(meta, "token_count") == 0 {
        if number(s, "min_length") > 0 {
            format!(
                "{empty} 篇未保留词项，{} 个词短于最小词长 {}。",
                number(s, "min_length"),
                meta["options"]["min_token_length"]
            )
        } else if number(s, "normalized_documents") == 0 {
            "清洗或规范化后正文为空，请核对原文及正则规则。".to_owned()
        } else {
            format!("未保留词项。{}，请调整筛选条件。", reasons(s))
        }
    } else if meta["form_values"]["preview_three"] == true {
        format!(
            "试切了 {} / {} 篇。下方只显示试切结果。",
            meta["document_count"],
            rows(&meta["all_doc_ids"]).len()
        )
    } else if empty == 0 {
        format!(
            "有 {} 个字符未能切词，可在统计详情核对各步数量。",
            number(s, "unrecognized")
        )
    } else {
        format!("{empty} 篇未保留词项。{}", reasons(s))
    }
}

impl Studio {
    pub(super) fn quick_preparation_fields(&self) -> Vec<Item> {
        [
            ("tokenize", "language_mode"),
            ("tokenize", "tokenizer_backend"),
            ("tokenize", "phrase_matching"),
            ("tokenize", "protect_negations"),
            ("tokenize", "english_lemma"),
            ("tokenize", "lemma_exceptions_text"),
            ("normalize_text", "normalize_time_expr"),
            ("filter_terms", "max_token_length"),
            ("filter_terms", "min_document_frequency"),
        ]
        .into_iter()
        .filter_map(|(kind, key)| self.method_picker(kind, key))
        .collect()
    }

    fn repeat_quick(&mut self, mode: Repeat, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let meta = self.analysis.quick.as_ref().context("请重新选择语料")?;
        let (values, ids) = repeat_request(meta, mode)?;
        self.submit_quick(values, ids, Value::Null, w, cx)
    }

    pub(crate) fn quick_retry(&mut self, mode: Repeat, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.repeat_quick(mode, w, cx) {
            self.notice.attention(err.to_string());
            cx.notify();
        }
    }

    pub(crate) fn quick_trace(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.analysis.quick.as_ref() else {
            return;
        };
        let mut fields = Vec::new();
        if let Some(first) = rows(&meta["stage_previews"]).first() {
            let excerpt = |key| clip(&tokens(first, key), 42);
            fields.push(Item::note(
                "第 1 篇的开头 · 斜线分隔每个词",
                format!(
                    "原文　{}\n分词　{}\n保留　{}",
                    clip(field(first, "raw_text"), 29),
                    excerpt("tokens"),
                    excerpt("filtered_tokens")
                ),
            ));
        }
        for (i, sample) in rows(&meta["stage_previews"]).iter().take(3).enumerate() {
            let src = rows(&meta["keyword_sources"])
                .iter()
                .find(|r| r["doc_id"] == sample["doc_id"]);
            let title = field(sample, "title");
            fields.push(Item::note(
                &format!(
                    "第 {} 篇 · {}",
                    i + 1,
                    clip(
                        if title.is_empty() {
                            field(sample, "doc_id")
                        } else {
                            title
                        },
                        50
                    )
                ),
                trace_lines(sample, src),
            ));
        }
        fields.push(Item::note("各步剩余文档与词次", summary(meta)));
        let total = rows(&meta["all_doc_ids"]).len();
        let mut form=Form::new(format!("试切结果 · {} / {total} 篇",meta["document_count"]),fields)
            .detail("先对照开头，再向下看每篇的处理过程。每篇最多显示 350 字，每步最多 50 个词，匹配与过滤各举 10 例。词的位置从 0 开始。");
        if Repeat::Full.available(meta) {
            form = form
                .with_role(forms::FormRole::TrialWithFullRun)
                .commit("统计全部", |s, _, w, cx| {
                    s.repeat_quick(Repeat::Full, w, cx)
                });
        }
        self.show(form, w, cx);
    }

    pub(crate) fn quick_has_diagnostic(meta: &Value) -> bool {
        meta["form_values"]["preview_three"] == true
            || number(&meta["preparation"], "empty_documents") > 0
            || number(&meta["preparation"], "unrecognized") > 0
    }

    pub(crate) fn quick_diagnostic(
        &self,
        meta: &Value,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !Self::quick_has_diagnostic(meta) {
            return None;
        }
        let trial = meta["form_values"]["preview_three"] == true;
        let hint = warning(meta);
        Some(
            row()
                .flex_shrink_0()
                .gap(px(6.))
                .px(px(6.))
                .h(px(32.))
                .rounded(px(9.))
                .bg(tint(p.blue, 14))
                .child(icon(Icon::Info, 14., p.blue))
                .child(tiny(hint, p).min_w_0().flex_1())
                .when(trial, |d| {
                    d.child(
                        link("quick-trace", "试切过程", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.quick_trace(w, cx))),
                    )
                })
                .when(Repeat::KeepSingles.available(meta), |d| {
                    d.child(
                        link("quick-keep-one", "用词长 1 重试", p)
                            .guided(self, p)
                            .on_click(
                                cx.listener(|s, _, w, cx| {
                                    s.quick_retry(Repeat::KeepSingles, w, cx)
                                }),
                            ),
                    )
                })
                .when(Repeat::Full.available(meta), |d| {
                    d.child(
                        link("quick-all", "统计全部", p).guided(self, p).on_click(
                            cx.listener(|s, _, w, cx| s.quick_retry(Repeat::Full, w, cx)),
                        ),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Repeat, options, repeat_request, trace_lines, warning};
    use serde_json::json;
    #[test]
    fn trial_explains_negation_dictionary_drops_and_keyword_inputs() {
        let sample = json!({
            "raw_text":"不太好 the","tokens":["不太好","the"],"applied_tokens":["不太好"],
            "filtered_tokens":["不太好"],"preparation":{"stopwords":1},
            "word_rules":[{"rule_type":"review_negation","rule_key":"不 + 太 + 好","target_term":"不太好","action":"protect","position":0},
                          {"rule_type":"stopwords","source_term":"the","target_term":"the","action":"drop","position":1}]
        });
        let notes = trace_lines(
            &sample,
            Some(&json!({"title":"标题文本","keyword_field":"输入字段"})),
        );
        assert!(notes.contains("不 + 太 + 好 → 不太好"));
        assert!(notes.contains("the → 移除"));
        assert!(notes.contains("标题文本") && notes.contains("输入字段"));
    }

    #[test]
    fn retry_retains_scope_options_and_only_exits_trial_for_full_run() {
        let meta = json!({"doc_ids":["3","1","8"],"all_doc_ids":["3","1","8","2"],"form_values":{"preview_three":true,"dictionary":true,"min_token_length":"2","min_term_frequency":"1"},"preparation":{"min_length":4,"empty_documents":4},"token_count":0,"options":{"min_token_length":2}});
        assert!(warning(&meta).contains("4 个词短于最小词长 2"));
        let (v, ids) = repeat_request(&meta, Repeat::KeepSingles).unwrap();
        assert_eq!(ids, meta["all_doc_ids"]);
        assert_eq!(v["min_token_length"], "1");
        assert_eq!(v["preview_three"], true);
        let (v, ids) = repeat_request(&meta, Repeat::Full).unwrap();
        assert_eq!(ids, meta["all_doc_ids"]);
        assert_eq!(v["preview_three"], false);
        assert_eq!(v["dictionary"], true);
        assert_eq!(v["min_token_length"], "2");
    }
    #[test]
    fn preset_works_even_when_minimum_field_is_hidden_and_traces_remain_opt_in() {
        let mut values = json!({"short_reviews":true,"min_term_frequency":"1","cooccurrence_window":"5","min_cooccurrence":"2"});
        let out = options(&values).unwrap();
        assert_eq!(out["min_token_length"], 1);
        assert_eq!(out["protect_negations"], true);
        assert_eq!(out["preview_stages"], false);
        values["preview_three"] = true.into();
        assert_eq!(options(&values).unwrap()["preview_stages"], true);
    }
}
