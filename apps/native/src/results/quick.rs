use super::*;
use crate::forms::FieldRole;
use anyhow::{Context as _, Result, ensure};
mod diagnostics;
pub(crate) use diagnostics::Repeat as QuickRepeat;
mod keywords;

/// UI-only data. Keep form values for this project, and retain the corpus
/// indices only while its quick result is open (the grid now contains results).
#[derive(Default)]
pub(crate) struct QuickSession {
    last: Value,
    pub(crate) pending: Value,
    pub(crate) indices: Vec<usize>,
}

impl QuickSession {
    /// Preserve disabled controls across successful edits. A one-click retry
    /// has no editor, so it only replaces the inputs it actually submitted.
    fn remember(&mut self, context: &mut serde_json::Map<String, Value>) {
        if let Some(Value::Object(hidden)) = context.remove("inactive_controls") {
            self.last = Value::Object(hidden);
        }
        if let Some(active) = context.get("form_values").and_then(Value::as_object) {
            if let Value::Object(prior) = &mut self.last {
                prior.extend(active.clone());
            } else {
                self.last = Value::Object(active.clone());
            }
        }
    }
}

fn restore_fields(fields: &mut [Item], prior: &Value) {
    for item in fields {
        if item.key.is_empty() || item.key == "preview_three" {
            continue;
        }
        if let Some(value) = prior.get(&item.key).filter(|v| !v.is_null()) {
            item.value = string(value);
        }
    }
}

fn quick_request(form: Value, mut ids: Value) -> Result<(Value, Value)> {
    let options = options(&form)?;
    ensure!(!rows(&ids).is_empty(), "当前没有可统计的文档");
    let mut context = json!({"include_dictionary":form["dictionary"]==true});
    if form["preview_three"] == true {
        let sample = Value::Array(rows(&ids).iter().take(3).cloned().collect());
        context["all_doc_ids"] = std::mem::replace(&mut ids, sample);
    }
    let request =
        json!({"doc_ids":ids,"include_dictionary":context["include_dictionary"],"options":options});
    context["doc_ids"] = ids;
    context["form_values"] = form;
    Ok((request, context))
}

pub(super) fn quick_keys(meta: &Value) -> Vec<&str> {
    textflow_core::export::quick_result_keys(&meta["result_counts"]).collect()
}

fn options(v: &Value) -> Result<Value> {
    let mut out = json!({"apply_regex_rules":v["regex"]==true && v["dictionary"]==true,
        "include_tokens":true,"audit":true,"filter_numeric_tokens":v["numbers"]==true});
    if v["clusters"] == true {
        let k = field(v, "cluster_k")
            .trim()
            .parse::<usize>()
            .context("聚类数须为 1 至 32 的整数")?;
        ensure!((1..=32).contains(&k), "聚类数须为 1 至 32 的整数");
        out["document_clusters"] = true.into();
        out["keyword_clusters"] = true.into();
        out["institution_topics"] = true.into();
        out["cluster_k"] = k.into();
    }
    let keywords = v["keywords"] == true;
    out["keywords"] = keywords.into();
    out["feature_terms"] = keywords.into();
    out["institution_keywords"] = keywords.into();
    if keywords && let Some(method) = v["keyword_method"].as_str().filter(|&s| s != "engine") {
        out["keyword_method"] = method.into();
    }
    if keywords {
        keywords::configure(v, &mut out)?;
    }
    out["similarity"] = (v["similarity"] == true).into();
    if v["similarity"] == true {
        if let Some(method) = v["similarity_method"].as_str() {
            out["similarity_method"] = method.into();
        }
        let threshold = field(v, "min_similarity")
            .trim()
            .parse::<f64>()
            .context("最低相似度须填写 0 至 1 之间的数字")?;
        ensure!(
            (0.0..=1.0).contains(&threshold),
            "最低相似度须在 0 至 1 之间"
        );
        out["min_similarity"] = threshold.into();
    }
    for (key, label) in [
        ("min_token_length", "最小词长"),
        ("min_term_frequency", "最低词频"),
        ("cooccurrence_window", "共现窗口"),
        ("min_cooccurrence", "最低共现次数"),
    ] {
        if key == "cooccurrence_window"
            && v.get(key).is_none()
            && matches!(
                v["cooccurrence_unit"].as_str(),
                Some("document" | "sentence")
            )
        {
            continue;
        }
        if key == "min_token_length" && v["short_reviews"] == true {
            out[key] = 1.into();
            continue;
        }
        let n = field(v, key)
            .trim()
            .parse::<usize>()
            .with_context(|| format!("{label}须为正整数"))?;
        ensure!(n > 0, "{label}须为正整数");
        ensure!(
            key != "cooccurrence_window" || n <= 128,
            "共现窗口不能超过 128"
        );
        out[key] = n.into();
    }
    for key in ["cooccurrence_unit", "cross_sentence", "cooccurrence_score"] {
        if let Some(value) = v.get(key) {
            out["tuning"][key] = value.clone();
        }
    }
    if v.get("pair_min_docs").is_some() {
        let n = field(v, "pair_min_docs")
            .trim()
            .parse::<usize>()
            .context("词对最少覆盖篇数须为正整数")?;
        ensure!(n > 0, "词对最少覆盖篇数须为正整数");
        out["tuning"]["pair_min_docs"] = n.into();
    }
    for (enabled, prefix) in [
        (keywords, "institution_keyword"),
        (v["clusters"] == true, "institution_topic"),
    ] {
        if !enabled {
            continue;
        }
        for key in ["counting", "aliases", "delimiters"] {
            if let Some(value) = v.get(format!("institution_keyword_{key}")) {
                out["tuning"][format!("{prefix}_{key}")] = value.clone();
            }
        }
    }
    diagnostics::preparation_options(v, &mut out)?;
    Ok(out)
}

fn pair_summary(o: &Value) -> String {
    let t = &o["tuning"];
    let scope = match field(t, "cooccurrence_unit") {
        "document" => "每篇文档只计一次".to_owned(),
        "sentence" => "每句只计一次，同一篇可计多次".to_owned(),
        _ if o["cooccurrence_window"] == 1 => {
            "滑窗只有 1 个词，无法形成词对。请改为至少 2 个词".to_owned()
        }
        _ => format!(
            "滑窗宽度 {}，{}。逐词开始，保留短尾窗，同一篇可计多次",
            o["cooccurrence_window"],
            if t["cross_sentence"] == false {
                "不跨句"
            } else {
                "允许跨句"
            }
        ),
    };
    let method = match field(t, "cooccurrence_score") {
        "count" => "次数",
        "share" => "保留词对中的占比",
        "pmi" => "PMI",
        "npmi" => "NPMI",
        "llr" => "LLR",
        _ => "ln(1 + 次数)",
    };
    let minimum = t["pair_min_docs"].as_u64().unwrap_or(1);
    format!(
        "{scope}\n至少共现 {} 次，覆盖 {minimum} 篇，分值为 {method}。单篇或小样本可先将两项门槛都设为 1。",
        o["min_cooccurrence"]
    )
}

fn institution_summary(o: &Value) -> String {
    let (tables, prefix) = match (
        o["institution_keywords"] == true,
        o["institution_topics"] == true,
    ) {
        (true, true) => ("机构关键词和机构主题", "institution_keyword"),
        (true, false) => ("机构关键词", "institution_keyword"),
        (false, true) => ("机构主题", "institution_topic"),
        (false, false) => return "本次未统计机构关键词和机构主题。".into(),
    };
    let t = &o["tuning"];
    let mode = match field(t, &format!("{prefix}_counting")) {
        "first" => "只计首家",
        "fractional" => "去重后每家均分 1 篇",
        "full" => "去重后每家各计 1 篇",
        _ => return format!("{tables}按整格统计，不拆分或合并别名。"),
    };
    let delimiters = field(t, &format!("{prefix}_delimiters"));
    let aliases = field(t, &format!("{prefix}_aliases")).trim();
    let aliases = if aliases.is_empty() {
        "未设置别名".to_owned()
    } else {
        format!("别名按完整名称匹配\n{}", clip(aliases, 256))
    };
    format!("{tables}按「{delimiters}」中的任一字符拆分，{mode}。{aliases}")
}

impl Studio {
    fn pair_fields(&self) -> Vec<Item> {
        let mut fields = Vec::new();
        fields.extend(self.method_picker("cooccurrence_analysis", "cooccurrence_unit"));
        fields.push(
            Item::line("cooccurrence_window", "共现窗口（1 至 128 个词）", "5")
                .required()
                .hint("宽度 1 无法容纳两个不同词。建议至少 2，窗口越宽，越容易重复计数。"),
        );
        fields.extend(self.method_picker("cooccurrence_analysis", "cross_sentence"));
        fields.push(
            Item::line("min_cooccurrence", "最低共现次数", "2")
                .required()
                .hint("按所选单位计数。单篇或小样本可先设为 1。"),
        );
        fields.push(
            Item::line("pair_min_docs", "词对最少覆盖篇数", "1")
                .required()
                .hint("同一篇内重复共现只计为一篇。希望至少两篇同时支持时填 2。"),
        );
        fields.extend(self.method_picker("cooccurrence_analysis", "cooccurrence_score"));
        if let Some(mut item) = self.method_picker(
            "institution_keyword_analysis",
            "institution_keyword_counting",
        ) {
            item.value = "full".into();
            fields.push(item);
        }
        for key in [
            "institution_keyword_delimiters",
            "institution_keyword_aliases",
        ] {
            fields.extend(self.method_picker("institution_keyword_analysis", key));
        }
        fields
    }

    pub fn quick_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.grid.job.is_some() {
            self.notice.attention("请先等待当前任务和列表更新完成");
            cx.notify();
            return;
        }
        let adjusting = self.analysis.quick.is_some();
        let visible = if adjusting {
            &self.quick_session.indices
        } else {
            &self.grid.items.visible
        };
        let ids = visible
            .iter()
            .filter_map(|&i| self.ws.corpus.get(i))
            .map(|doc| field(doc, "doc_id").to_owned())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            self.notice.attention("当前没有可统计的文档");
            cx.notify();
            return;
        }
        let mut fields = vec![
            Item::flag("preview_three", "先试切前 3 篇", false).hint(
                "只分析开头 3 篇。在结果页点「试切过程」看原文如何分成词。确认后可以用相同设置统计全部。",
            ),
            Item::flag("short_reviews", "中文短评预设 · 保留单字和否定搭配", false)
                .hint("将最小词长设为 1，整体保留“不满意”等常见搭配。词频不能直接当作满意人数。"),
            Item::flag("dictionary", "应用项目中已启用的词表", true),
            Item::flag("regex", "同时应用正则替换规则", true),
            Item::flag("numbers", "排除纯数字", false),
            Item::flag("keywords", "提取特征词、关键词和机构共现", true),
        ];
        keywords::append(self, &mut fields, &ids);
        fields.push(Item::flag(
            "similarity",
            "查找最相似的 200 对文档",
            ids.len() <= 5000 && ids.len() > 1,
        ));
        fields.extend(self.method_picker("similarity_analysis", "similarity_method"));
        fields.extend([
            Item::flag(
                "clusters",
                "聚类文档与特征词，按文档组统计机构主题",
                ids.len() >= 2 && ids.len() <= 5000,
            ),
            Item::line("min_token_length", "最小词长", "2")
                .required()
                .hint("填 2 时，单个字不会单独计入统计。需要保留单字时填 1。"),
            Item::line("min_term_frequency", "最低词频", "1")
                .required()
                .hint("按整批文档累计。填 2 时，只出现过一次的词会被过滤。"),
            Item::line("min_similarity", "最低相似度（0 至 1）", "0.2")
                .hint("文档较多时，查找相似文档可能需要较长时间。"),
            Item::line("cluster_k", "聚类数（1 至 32）", "4")
                .hint("采用球面 K 均值。剔除空文档并合并重复方向后，实际组数可能较少。"),
        ]);
        fields.extend(self.pair_fields());
        fields.extend(self.quick_preparation_fields());
        let n = count(ids.len());
        let input = self.ws.corpus.input_size(visible.iter().copied());
        let sample = self.ws.corpus.input_size(visible.iter().copied().take(3));
        let prior = &self.quick_session.last;
        restore_fields(&mut fields, prior);
        let reuse = if adjusting {
            "沿用统计前的文档范围和参数。再次统计会替换当前预览。"
        } else if prior.is_object() {
            "已沿用本项目上次的参数，范围以当前列表为准。"
        } else {
            "对当前列表在本机分词，计算词频、文档、年份与共现。"
        };
        let snapshot = self.ws.clone();
        self.show(
            Form::new(format!("快速统计 · {n} 篇"), fields)
                .with_role(forms::FormRole::QuickOptions)
                .show_fields_when(keywords::quick_visible)
                .forecast(move |v| {
                    snapshot.quick_forecast(
                        if v["preview_three"] == true {
                            sample
                        } else {
                            input
                        },
                        v["dictionary"] == true,
                        &options(v)?,
                    )
                })
                .detail(format!(
                    "{reuse}可单独导出或转成流程草稿。临时统计不写入运行记录。"
                ))
                .commit_with_drafts("开始统计", move |s, v, hidden, w, cx| {
                    s.submit_quick(v, json!(ids), hidden, w, cx)
                }),
            w,
            cx,
        )
    }

    fn submit_quick(
        &mut self,
        form_values: Value,
        ids: Value,
        hidden: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(self.busy.is_none(), "请等待当前任务完成");
        let (request, mut context) = quick_request(form_values, ids)?;
        if hidden.is_object() {
            context["inactive_controls"] = hidden;
        }
        if let Some(meta) = &self.analysis.quick {
            context["return_query"] = meta["return_query"].clone();
            context["return_sort"] = meta["return_sort"].clone();
            // A one-click retry may resubmit just the trial documents. Keep
            // the original selection available for “统计全部”.
            if context["form_values"]["preview_three"] == true
                && rows(&meta["all_doc_ids"]).len() > rows(&context["all_doc_ids"]).len()
            {
                context["all_doc_ids"] = meta["all_doc_ids"].clone();
            }
        } else {
            context["return_query"] = json!(self.query);
            context["return_sort"] = json!(self.grid.items.sort);
            self.quick_session
                .indices
                .clone_from(&self.grid.items.visible);
        }
        self.quick_session.pending = context;
        self.send(Op::QuickAnalyze, request, w, cx);
        Ok(())
    }

    pub fn show_quick(&mut self, mut meta: Value, w: &mut Window, cx: &mut Context<Self>) {
        if let Value::Object(mut context) = self.quick_session.pending.take() {
            self.quick_session.remember(&mut context);
            if let Some(summary) = meta.as_object_mut() {
                summary.extend(context);
            }
        } else {
            meta["return_query"] = json!(self.query);
            meta["return_sort"] = json!(self.grid.items.sort);
        }
        let key = quick_keys(&meta)
            .first()
            .copied()
            .unwrap_or_default()
            .to_string();
        self.analysis = Analysis {
            quick: Some(meta),
            key,
            chart: true,
            ..Default::default()
        };
        self.go(Page::Results, w, cx);
        // The results page is the destination even for a trial. It exposes
        // the sample size, the trace and the option to run on all documents.
    }

    pub fn back_to_corpus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.analysis.quick.is_some() {
            self.go(Page::Corpus, w, cx);
        }
    }

    pub fn export_quick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(meta) = &self.analysis.quick {
            let form = Self::quick_export_options(
                meta,
                &self.analysis.key,
                self.export_view_filtered(),
                self.result_subsets(
                    &self.analysis.key,
                    meta["result_counts"][&self.analysis.key]
                        .as_u64()
                        .unwrap_or_default(),
                ),
            );
            self.show(form, w, cx)
        }
    }
    pub(crate) fn quick_details(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = &self.analysis.quick else {
            return;
        };
        let o = &meta["options"];
        let pipeline = if meta["include_dictionary"] != true {
            "原文清洗 → 规范化 → 分词 → 词项过滤 → 统计。未使用项目词表。"
        } else if o["apply_regex_rules"] == true {
            "原文清洗 → 规范化及正则替换 → 分词 → 词典处理 → 词项过滤 → 统计"
        } else {
            "原文清洗 → 规范化 → 分词 → 词典处理 → 词项过滤 → 统计。未应用正则替换。"
        };
        let fields = vec![
            Item::note(
                "分析范围",
                format!(
                    "{} 篇文档，{} 个保留词项，{} 条启用规则",
                    meta["document_count"], meta["token_count"], meta["enabled_rules"]
                ),
            ),
            Item::note("分词与过滤", diagnostics::summary(meta)),
            Item::note(
                "流水线",
                format!(
                    "{pipeline}\n最多 {} 个工作线程，在本机统计。",
                    meta["parallelism"]
                ),
            ),
            Item::note(
                "过滤与共现",
                format!(
                    "最小词长 {}，最低词频 {}，{}纯数字\n{}",
                    o["min_token_length"],
                    o["min_term_frequency"],
                    if o["filter_numeric_tokens"] == true {
                        "排除"
                    } else {
                        "保留"
                    },
                    pair_summary(o)
                ),
            ),
            Item::note(
                "特征与关联",
                format!(
                    "{}\n{}",
                    if o["keywords"] == true {
                        keywords::summary(meta)
                    } else {
                        "未提取关键词".to_owned()
                    },
                    if o["similarity"] == true {
                        format!(
                            "{}，阈值 {}，最多 {} 对文档",
                            meta["similarity_label"].as_str().unwrap_or("余弦相似度"),
                            o["min_similarity"],
                            o["similarity_top_k"]
                        )
                    } else {
                        "未检索相似文档".to_owned()
                    }
                ),
            ),
            Item::note(
                "聚类",
                if o["document_clusters"] == true {
                    let groups = &meta["clusters"];
                    format!(
                        "球面 K 均值 · 目标 {} 组\n文档 {} 组，排除 {} 篇空向量文档，特征词 {} 组。散点使用前两条主成分近似投影。{}",
                        o["cluster_k"],
                        groups["documents"]["groups"],
                        groups["documents"]["zero_rows"],
                        groups["terms"]["groups"],
                        if groups["documents"]["converged"] == false
                            || groups["terms"]["converged"] == false
                        {
                            "部分分组已达迭代上限。"
                        } else {
                            ""
                        }
                    )
                } else {
                    "未启用文档和特征词聚类".to_owned()
                },
            ),
            Item::note("机构计数", institution_summary(o)),
            Item::fact(
                FieldRole::InputFingerprint,
                "输入指纹 · SHA-256",
                field(meta, "input_sha256"),
            ),
            Item::note(
                "引擎",
                format!(
                    "{} {} · 耗时 {:.1} 毫秒（不含读写文件）",
                    field(meta, "engine"),
                    field(meta, "version"),
                    meta["duration_ms"].as_f64().unwrap_or_default()
                ),
            ),
        ];
        self.show(Form::new("统计详情",fields).with_role(forms::FormRole::QuickDetails).detail("导出默认只保存当前表的 CSV。要留存本次参数和全部明细，选「完整复核」并勾选 JSON。分享前请核对规则命中和逐篇内容。"),w,cx)
    }
    pub(super) fn quick_banner(&self, meta: &Value, p: Palette, cx: &Context<Self>) -> Div {
        row()
            .px(px(10.))
            .h(px(36.))
            .rounded(px(10.))
            .bg(tint(teal(p), 17))
            .flex_shrink_0()
            .gap(px(10.))
            .child(dot(teal(p)))
            .child(bold("临时统计", 13., teal(p)))
            .when(self.panel_width > 455. && self.panel_width <= 640., |d| {
                d.child(tiny(format!("{} 篇", meta["document_count"]), p))
            })
            .when(self.panel_width > 640., |d| {
                d.child(tiny(
                    format!(
                        "{} 篇  ·  {} 个词项  ·  Rust  {:.0} ms",
                        meta["document_count"],
                        count(meta["token_count"].as_u64().unwrap_or_default() as usize),
                        meta["duration_ms"].as_f64().unwrap_or_default()
                    ),
                    p,
                ))
            })
            .child(gap())
            .when(self.panel_width > 940., |d| {
                d.child(
                    tiny("离开此页会结束预览", p).when(self.orb_on_page(), |note| {
                        self.orb_exclusion(note.relative())
                    }),
                )
            })
            .when(meta["doc_ids"].is_array(), |d| {
                d.child(
                    row()
                        .gap(px(10.))
                        .flex_shrink_0()
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("quick-resume", &_bounds, _cx)
                        })
                        .child(
                            link("quick-adjust", "继续调整", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.quick_form(w, cx))),
                        )
                        .child(
                            link("quick-draft", "转为流程草稿", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.quick_draft(w, cx))),
                        ),
                )
            })
            .child(
                link("quick-details", "统计详情", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.quick_details(w, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Item, QuickSession, institution_summary, options, pair_summary, quick_keys, quick_request,
        restore_fields,
    };
    use anyhow::Result;
    use serde_json::json;
    #[test]
    fn successful_adjustments_keep_hidden_drafts_out_of_requests_and_result_metadata() -> Result<()>
    {
        let mut session = QuickSession::default();
        let form = json!({
            "keywords":false,"dictionary":false,"short_reviews":true,"preview_three":true,
            "min_term_frequency":"1","cooccurrence_unit":"sentence","min_cooccurrence":"1"
        });
        let ids = json!(["3", "2", "1", "4"]);
        let (request, mut context) = quick_request(form.clone(), ids.clone())?;
        context["inactive_controls"] = json!({
            "regex":false,"keyword_method":"yake","yake_include_keywords":false,
            "cooccurrence_window":"unsubmitted","min_token_length":"3","protect_negations":false,
            "institution_keyword_aliases":"A=B\nC=D"
        });
        session.remember(context.as_object_mut().unwrap());
        assert!(context.get("inactive_controls").is_none());
        assert_eq!(context["form_values"], form);
        let effective = &request["options"];
        assert_eq!(effective["min_token_length"], 1);
        assert_eq!(effective["protect_negations"], true);
        assert!(effective.get("keyword_method").is_none());
        assert!(effective.get("cooccurrence_window").is_none());
        assert!(
            effective["tuning"]
                .get("institution_keyword_aliases")
                .is_none()
        );
        let mut all = form.clone();
        all["preview_three"] = false.into();
        let (full, mut retry) = quick_request(all, ids.clone())?;
        assert_eq!(full["doc_ids"], ids);
        session.remember(retry.as_object_mut().unwrap());
        let mut fields = [
            Item::flag("regex", "", true),
            Item::line("keyword_method", "", "engine"),
            Item::flag("yake_include_keywords", "", true),
            Item::line("min_token_length", "", "2"),
            Item::line("cooccurrence_window", "", "5"),
            Item::line("institution_keyword_aliases", "", ""),
            Item::flag("preview_three", "", false),
        ];
        restore_fields(&mut fields, &session.last);
        assert_eq!(
            fields.map(|f| f.value),
            [
                "false",
                "yake",
                "false",
                "3",
                "unsubmitted",
                "A=B\nC=D",
                "false"
            ]
        );
        Ok(())
    }

    #[test]
    fn trial_scope_and_adjustment_are_separate_from_the_result_grid() {
        let form = json!({"min_token_length":"2","min_term_frequency":"2","cooccurrence_window":"5","min_cooccurrence":"3",
            "dictionary":false,"regex":true,"preview_three":true});
        let ids = json!(["007", "003", "001", "005"]);
        let (request, context) = quick_request(form.clone(), ids.clone()).unwrap();
        assert_eq!(request["doc_ids"], json!(["007", "003", "001"]));
        assert_eq!(context["doc_ids"], request["doc_ids"]);
        assert_eq!(context["all_doc_ids"], ids);
        assert_eq!(context["form_values"], form);
        assert_eq!(context["include_dictionary"], false);
        let mut items = vec![
            Item::flag("dictionary", "词表", true),
            Item::line("min_term_frequency", "最低词频", "1"),
            Item::flag("preview_three", "试切", false),
        ];
        restore_fields(&mut items, &context["form_values"]);
        assert_eq!(
            [
                items[0].value.as_str(),
                items[1].value.as_str(),
                items[2].value.as_str()
            ],
            ["false", "2", "false"]
        );
    }
    #[test]
    fn document_pairs_skip_hidden_window_and_both_institution_tables_use_same_rules() -> Result<()>
    {
        let mut input = json!({"min_token_length":"1","min_term_frequency":"1","min_cooccurrence":"1",
            "cooccurrence_unit":"document","cooccurrence_score":"pmi","pair_min_docs":"2",
            "keywords":true,"clusters":true,"cluster_k":"2",
            "institution_keyword_counting":"fractional","institution_keyword_aliases":"A=B","institution_keyword_delimiters":";"});
        let out = options(&input)?;
        assert_eq!(out["tuning"]["pair_min_docs"], 2);
        assert_eq!(out["tuning"]["institution_topic_aliases"], "A=B");
        assert_eq!(out["tuning"]["institution_keyword_counting"], "fractional");
        assert!(pair_summary(&out).contains("每篇文档"));
        let summary = institution_summary(&out);
        assert!(summary.contains("机构关键词和机构主题") && summary.contains("均分 1 篇"));
        assert!(summary.contains("「;」") && summary.contains("A=B"));
        input["keywords"] = false.into();
        let topics = options(&input)?;
        assert!(institution_summary(&topics).contains("均分 1 篇"));
        assert!(
            topics["tuning"]
                .get("institution_keyword_counting")
                .is_none()
        );
        input["institution_keyword_counting"] = "whole".into();
        assert!(institution_summary(&options(&input)?).contains("整格"));
        input["pair_min_docs"] = "0".into();
        assert!(options(&input).is_err());
        Ok(())
    }

    #[test]
    fn checks_quick_thresholds_and_only_offers_nonempty_tables() {
        let mut v = json!({"min_token_length":"2","min_term_frequency":"1","cooccurrence_window":"128","min_cooccurrence":"3","dictionary":false,"regex":true});
        let o = options(&v).unwrap();
        assert_eq!(o["cooccurrence_window"], 128);
        assert_eq!(o["apply_regex_rules"], false);
        v["keywords"] = json!(true);
        v["similarity"] = json!(true);
        v["min_similarity"] = json!("NaN");
        assert!(options(&v).is_err());
        v["min_similarity"] = json!("0.33");
        let o = options(&v).unwrap();
        assert_eq!(o["min_similarity"], 0.33);
        assert_eq!(o["institution_keywords"], true);
        v["keyword_method"] = json!("positionrank");
        v["similarity_method"] = json!("dice");
        let configured = options(&v).unwrap();
        assert_eq!(configured["keyword_method"], "positionrank");
        assert_eq!(configured["similarity_method"], "dice");
        v["keywords"] = false.into();
        v["similarity"] = false.into();
        let disabled = options(&v).unwrap();
        assert!(disabled.get("keyword_method").is_none());
        assert!(disabled.get("similarity_method").is_none());
        v["cooccurrence_window"] = json!("129");
        assert!(options(&v).is_err());
        v["cooccurrence_window"] = json!("5");
        v["min_term_frequency"] = json!("0");
        assert!(options(&v).is_err());
        let meta = json!({"result_counts":{"frequency_table":3,"term_year_table":0,
            "filtered_documents":4,"group_compare_table":5}});
        assert_eq!(
            quick_keys(&meta),
            [
                "frequency_table",
                "filtered_documents",
                "group_compare_table"
            ]
        );
    }
}
