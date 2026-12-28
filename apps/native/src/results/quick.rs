use super::*;
use anyhow::{Context as _, Result, ensure};

pub(super) fn quick_keys(meta: &Value) -> Vec<&'static str> {
    textflow_core::QUICK_TABLES
        .into_iter()
        .filter(|k| meta["result_counts"][*k].as_u64().unwrap_or(0) > 0)
        .collect()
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
    Ok(out)
}

impl Studio {
    pub fn quick_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let ids = self
            .grid
            .items
            .visible
            .iter()
            .map(|i| field(&self.ws.corpus[*i], "doc_id").to_owned())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            self.notice.attention("当前没有可统计的文档");
            cx.notify();
            return;
        }
        let mut fields = vec![
            Item::flag("dictionary", "应用项目中已启用的词表", true),
            Item::flag("regex", "同时应用正则替换规则", true),
            Item::flag("numbers", "排除纯数字", false),
            Item::flag("keywords", "提取特征词、关键词和机构共现", true),
        ];
        fields.extend(self.method_picker("keyword_extraction", "keyword_method"));
        fields.push(Item::flag(
            "similarity",
            "查找最相似的 200 对文档",
            ids.len() <= 5000 && ids.len() > 1,
        ));
        fields.extend(self.method_picker("similarity_analysis", "similarity_method"));
        fields.extend([
            Item::flag(
                "clusters",
                "聚类文档与特征词，统计机构主题",
                ids.len() >= 2 && ids.len() <= 5000,
            ),
            Item::line("min_token_length", "最小词长", "2").required(),
            Item::line("min_term_frequency", "最低词频", "1").required(),
            Item::line("cooccurrence_window", "共现窗口（1 至 128 个词）", "5").required(),
            Item::line("min_cooccurrence", "最低共现次数", "2").required(),
            Item::line("min_similarity", "最低相似度（0 至 1）", "0.2")
                .hint("文档较多时，查找相似文档可能需要较长时间。"),
            Item::line("cluster_k", "聚类数（1 至 32）", "4")
                .hint("采用球面 K 均值。剔除空文档并合并重复方向后，实际组数可能较少。"),
        ]);
        let n = count(ids.len());
        let input = self
            .ws
            .corpus
            .input_size(self.grid.items.visible.iter().copied());
        let snapshot = self.ws.clone();
        self.show(Form::new(format!("快速统计 · {n} 篇"),fields)
            .forecast(move |v|snapshot.quick_forecast(input,v["dictionary"]==true,&options(v)?))
            .detail("对筛选后的文档在本机分词，计算词频、文档、年份与共现。分词结果可能与工作流不同。可单独导出，不写入运行记录。")
            .commit("开始统计",move|s,v,w,cx|{
                s.send(Op::QuickAnalyze,json!({"doc_ids":ids,"include_dictionary":v["dictionary"],"options":options(&v)?}),w,cx);
                Ok(())
            }),w,cx)
    }

    pub fn show_quick(&mut self, mut meta: Value, w: &mut Window, cx: &mut Context<Self>) {
        meta["return_query"] = json!(self.query);
        meta["return_sort"] = json!(self.grid.items.sort);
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
    }

    pub fn back_to_corpus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = &self.analysis.quick else {
            return;
        };
        let query = field(meta, "return_query").to_owned();
        let sort = serde_json::from_value(meta["return_sort"].clone()).unwrap_or_default();
        self.go(Page::Corpus, w, cx);
        self.grid.items.sort = sort;
        self.query = query.clone();
        self.search
            .update(cx, |input, cx| input.set_value(query, w, cx));
        self.rebuild_grid(cx);
    }

    pub fn export_quick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(meta) = &self.analysis.quick {
            self.send(
                Op::ExportQuick,
                json!({"input_sha256":meta["input_sha256"]}),
                w,
                cx,
            )
        }
    }
    pub(crate) fn quick_details(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = &self.analysis.quick else {
            return;
        };
        let o = &meta["options"];
        let fields = vec![
            Item::note(
                "分析范围",
                format!(
                    "{} 篇文档，{} 个保留词项，{} 条启用规则",
                    meta["document_count"], meta["token_count"], meta["enabled_rules"]
                ),
            ),
            Item::note(
                "流水线",
                format!(
                    "原文清洗 → 规范化 → 分词 → 词典处理 → 词项过滤 → 统计\n最多 {} 个工作线程，共享一次统计扫描。",
                    meta["parallelism"]
                ),
            ),
            Item::note(
                "过滤与共现",
                format!(
                    "最小词长 {}，最低词频 {}，{}纯数字\n共现窗口 {}，最低共现次数 {}",
                    o["min_token_length"],
                    o["min_term_frequency"],
                    if o["filter_numeric_tokens"] == true {
                        "排除"
                    } else {
                        "保留"
                    },
                    o["cooccurrence_window"],
                    o["min_cooccurrence"]
                ),
            ),
            Item::note(
                "特征与关联",
                format!(
                    "{}\n{}",
                    if o["keywords"] == true {
                        format!(
                            "{}，每篇前 {} 个关键词，项目取前 {} 个",
                            meta["keyword_label"].as_str().unwrap_or("TF-IDF"),
                            o["top_k_per_doc"],
                            o["top_k_project"]
                        )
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
            Item::note("输入指纹 · SHA-256", field(meta, "input_sha256")),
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
        self.show(Form::new("统计详情",fields).detail("离开分析结果页后将结束预览。导出可保留完整参数、规则命中记录、逐篇分词和所有非空数据表。"),w,cx)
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
            .child(tiny(
                format!(
                    "{} 篇  ·  {} 个词项  ·  Rust  {:.0} ms",
                    meta["document_count"],
                    count(meta["token_count"].as_u64().unwrap_or_default() as usize),
                    meta["duration_ms"].as_f64().unwrap_or_default()
                ),
                p,
            ))
            .child(gap())
            .when(self.panel_width > 800., |d| {
                d.child(tiny("离开此页会结束预览", p))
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
    use super::{options, quick_keys};
    use serde_json::json;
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
        let keys = quick_keys(
            &json!({"result_counts":{"frequency_table":3,"term_year_table":0,"filtered_documents":4}}),
        );
        assert_eq!(keys, ["frequency_table", "filtered_documents"]);
    }
}
