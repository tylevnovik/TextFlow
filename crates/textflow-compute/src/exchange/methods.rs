//! The report, the desktop inspector and reissued reports all read the
//! executed stage. A missing field in an old run is never today's default.
use serde_json::Value;

const UNKNOWN: &str = "未记录";

fn number(data: &Value, key: &str) -> String {
    data[key]
        .as_number()
        .map_or_else(|| UNKNOWN.into(), |n| n.to_string())
}

fn names(values: &Value) -> String {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("、")
}

fn topic_quality(data: &Value) -> String {
    let q = &data["topic_quality"];
    let mut note = format!(
        "{} 篇归入 {} 个主题，换种子复算 {} 次。{} 使用 TF-IDF，基准种子 {}，实际迭代 {} 轮。每个主题最多评估前 {} 个代表词。",
        number(q, "assigned_documents"),
        number(data, "groups"),
        number(q, "completed_runs"),
        match data["algorithm"].as_str() {
            Some("lda") => "LDA",
            Some("nmf") => "NMF",
            _ => UNKNOWN,
        },
        number(data, "seed"),
        number(data, "iterations"),
        number(q, "quality_terms")
    );
    note.push_str(&format!("一致性取 {} 篇非空文档上各词对的平均 NPMI，未共同出现计 −1，总是同时出现的全覆盖词对跳过。没有可用词对时留空。多样性为不同词数除以总词位数，独有率看本主题的词有多少未被其他主题选中。", number(q, "nonempty_documents")));
    if q["completed_runs"].as_u64().unwrap_or(0) > 0 {
        note.push_str(
            "每轮种子加 1，按代表词 Jaccard 总和最大做一一对齐。稳定性取平均重合度，未匹配计 0。",
        );
    } else if q["requested_runs"].as_u64().unwrap_or(0) > 0 {
        note.push_str("没有可评估的主题，跳过复算。");
    }
    note.push_str("在文档与主题表，按篇内权重占比最高选代表，前两名占比差最小选边界。分差小的文章宜回看原文。NMF 的相对权重不表示概率。年度占比的分母为该年已归入主题的篇数，缺年份另列。");
    let missed = q["unmatched_labels"].as_array().map_or(0, Vec::len);
    if missed > 0 {
        note.push_str(&format!(
            "有 {missed} 条命名规则未匹配，请核对编号、评估词数与代表词。"
        ));
    }
    note
}

fn technology(data: &Value) -> String {
    let (Some(end), Some(recent), Some(baseline)) = (
        data["current_year"].as_i64(),
        data["recent_years"]
            .as_i64()
            .filter(|&x| (1..=100).contains(&x)),
        data["baseline_years"]
            .as_i64()
            .filter(|&x| (1..=100).contains(&x)),
    ) else {
        return format!(
            "截止年份 {}。窗口年数或截止年未记录，无法还原区间。",
            number(data, "current_year")
        );
    };
    let Some(start) = end.checked_sub(recent - 1) else {
        return "近期起始年份无效。".into();
    };
    let Some(before) = start.checked_sub(baseline) else {
        return "对照起始年份无效。".into();
    };
    let mut note = format!(
        "截至 {end} 年，近期 {recent} 年（{start}–{end}），对照 {baseline} 年（{before}–{}）。窗口含首尾年份。增长倍数 growth_rate = (近期总词次 + 1) / (对照总词次 + 1)。",
        start - 1
    );
    if data["annualized_ratio_formula"].is_string() {
        note.push_str(&format!("年均次数比 annualized_ratio = (近期总词次 / {recent}) / (对照总词次 / {baseline})，对照为零时留空。"));
    }
    if let Some(used) = data["use_graph_metrics"].as_bool() {
        note.push_str(if used {
            "使用网络指标。"
        } else {
            "未使用网络指标。"
        });
    }
    note
}

fn classification(data: &Value) -> String {
    let t = &data["classification_thresholds"];
    format!(
        "按顺序筛选。新兴要求新颖度 ≥ {} 且增长倍数 ≥ {}。颠覆度 ≥ {} 归为颠覆，成熟度 ≥ {} 归为核心。增长倍数 ≤ {} 且成熟度 ≥ {} 归为衰退，其余继续观察。指标仅供筛选。",
        number(t, "threshold_emerging_novelty"),
        number(t, "threshold_emerging_growth"),
        number(t, "threshold_disruptive"),
        number(t, "threshold_core"),
        number(t, "threshold_declining_growth"),
        number(t, "threshold_declining_maturity")
    )
}

fn evaluation(data: &Value) -> String {
    let weight = data["document_weight"].as_str();
    let space = match data["space"].as_str() {
        Some("projection") => "二维投影",
        Some("tfidf") if weight == Some("binary") => "原聚类向量（词项出现与否）",
        Some("tfidf") if weight == Some("sqrt") => "原聚类向量（TF-IDF 平方根）",
        Some("tfidf") => "TF-IDF 特征空间",
        None if data["dimensions"][0] == "x" && data["dimensions"][1] == "y" => "二维投影",
        _ => UNKNOWN,
    };
    let metric = match data["metric"].as_str() {
        Some("euclidean") => "欧氏距离",
        Some("manhattan") => "曼哈顿距离",
        Some("cosine") => "余弦距离",
        _ => UNKNOWN,
    };
    let mut note = format!("聚类评估空间为{space}，使用的距离为{metric}。");
    if data["space"] == "projection" {
        let source = match weight {
            Some("binary") => "词项出现与否",
            Some("sqrt") => "TF-IDF 平方根",
            Some("tfidf") => "TF-IDF",
            _ => UNKNOWN,
        };
        note.push_str(&format!("投影前的文档权重为{source}。"));
        if data["metric"] == "cosine" {
            note.push_str("投影原点与自身的距离按 0 计，与其他点按 1 计。");
        }
    }
    if let Some(n) = data["active_features"].as_u64() {
        note.push_str(&format!("拟合使用 {n} 个词项"));
        if let Some(width) = data["matrix_width"].as_u64().filter(|&width| width > n) {
            note.push_str(&format!("（筛选前 {width} 个）"));
        }
        note.push('。');
    }
    if let Some(n) = data["excluded_empty"].as_u64().filter(|&n| n > 0) {
        note.push_str(&format!("排除 {n} 篇零向量文档。"));
    }
    if data["population"] == 0 {
        note.push_str("没有有效文档，未执行聚类评估。请检查分词、停用词和特征筛选。");
        if data["requested_stability_runs"]
            .as_u64()
            .is_some_and(|n| n > 0)
        {
            note.push_str("未执行稳定性复算。");
        }
        return note;
    }
    if let (Some(k), Some(n)) = (data["requested_k"].as_u64(), data["cluster_count"].as_u64())
        && k == n
    {
        note.push_str(&format!("当前 K = {k}，实际分为 {n} 组。"));
    }
    let sample = data["sample_count"]
        .as_u64()
        .or_else(|| data["silhouette_samples"].as_u64())
        .map_or_else(|| UNKNOWN.to_string(), |n| format!("{n} 篇"));
    if let Some(n) = data["population"].as_u64() {
        note.push_str(&format!("有效文档 {n} 篇，轮廓系数取样 {sample}。"));
    } else {
        note.push_str(&format!("轮廓系数取样 {sample}。"));
    }
    if let Some(reason) = data["evaluation_note"].as_str() {
        note.push_str(reason);
        note.push('。');
    }
    if let Some(ks) = data["evaluated_ks"].as_array().filter(|ks| !ks.is_empty()) {
        let values = ks
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("、");
        note.push_str(&format!(
            "另行拟合的候选 K 为 {values}，门禁读取当前分组的总体指标。"
        ));
    }
    if let Some(planned) = data["requested_stability_runs"].as_u64().filter(|&n| n > 0) {
        let runs = number(data, "stability_runs");
        let total = number(data, "stability_total_runs");
        let seed = number(data, "evaluation_seed");
        note.push_str(&format!(
            "每个 K 计划复算 {planned} 次，当前分组实际复算 {runs} 次，含候选共 {total} 次。"
        ));
        if data["stability_total_runs"].as_u64().is_some_and(|n| n > 0) {
            note.push_str(&format!("每个 K 从种子 {seed} 起逐次加 1，改变首个中心。调整兰德指数（ARI）与同一 K 的确定性分组逐次比较。"));
        }
    } else if let Some(n) = data["stability_runs"].as_u64().filter(|&n| n > 0) {
        note.push_str(&format!("稳定性评估 {n} 次。"));
    }
    note
}

fn similarity(data: &Value) -> String {
    let method = match data["similarity_method"].as_str() {
        Some("cosine") => "余弦相似度比较 TF-IDF 向量方向",
        Some("jaccard") => "Jaccard 比较交集和并集的词数，每篇同一词只计一次",
        Some("dice") => "Dice 比较两倍交集与两篇去重词数之和",
        _ => "相似度算法未记录",
    };
    format!(
        "{method}。保留相似度至少为 {} 的前 {} 对文档。",
        number(data, "minimum"),
        number(data, "limit")
    )
}

fn keyword(data: &Value) -> String {
    let fields = data["source_fields"]
        .as_array()
        .map(|fields| {
            fields
                .iter()
                .filter_map(Value::as_str)
                .map(|key| {
                    let field = match key {
                        "title" => "标题",
                        "filtered_tokens" => "过滤词项",
                        "keyword_field" => "关键词字段",
                        "raw_text" => "原文（核对边界）",
                        other => other,
                    };
                    match data["source_document_counts"][key].as_u64() {
                        Some(n) => format!("{field}（{n} 篇）"),
                        None => field.to_owned(),
                    }
                })
                .collect::<Vec<_>>()
                .join("、")
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| UNKNOWN.into());
    let mut note = format!("来源为{fields}。");
    match data["keyword_method"].as_str() {
        Some("yake") => {
            if data["field_boundaries"] == "separate" {
                note.push_str("分别取候选，不跨字段。");
                if fields.contains("标题") {
                    note.push_str("仅使用原始标题，排除系统补出的文件名。");
                    if let Some(n) = data["synthetic_titles_excluded"].as_u64() {
                        note.push_str(&format!("已排除 {n} 篇的自动标题。"));
                    }
                }
            }
            let max = data["max_ngram"]
                .as_u64()
                .or_else(|| data["yake_max_words"].as_u64())
                .map_or_else(|| UNKNOWN.to_string(), |n| n.to_string());
            note.push_str(&format!(
                "YAKE 候选最多含 {max} 个词。文档分数为 1/(1+原始分)。"
            ));
            if let Some(count) = data["fallback_documents"].as_u64() {
                note.push_str(&format!("{count} 篇因缺少候选改用过滤词频。"));
            }
        }
        Some("tfidf") => note.push_str("按词频和逆文档频率计算关键词权重。"),
        Some(_) => {
            if let Some(score) = data["score"].as_str() {
                note.push_str(&format!("单篇得分为 {score}。"));
            }
        }
        None => note.push_str("提取算法未记录。"),
    }
    if let (Some(k), Some(total)) = (
        data["top_k_per_doc"].as_u64(),
        data["top_k_project"].as_u64(),
    ) {
        note.push_str(&format!("每篇最多 {k} 项，项目最多 {total} 项。"));
    }
    note.push_str(match data["project_scoring"].as_str() {
        Some("corpus") => "项目级按完整语料重新计算，保留文档边界，不受单篇截取数量影响。",
        Some("mean") => "项目级取各篇入选得分的平均值。",
        Some("maximum") => "项目级取各篇入选得分的最大值。",
        Some("documents") => "项目级按入选文档数计分。",
        Some("document_mean_times_log_coverage" | "coverage") => {
            "项目得分 = 入选篇均分 × (1 + ln(1 + 入选篇数))。"
        }
        _ => "项目计分方式未记录。",
    });
    if let Some(n) = data["project_min_docs"].as_u64().filter(|&n| n > 1) {
        note.push_str(&format!("项目词至少覆盖 {n} 篇文档。"));
    }
    if let Some(n) = data["keyword_min_chars"].as_u64().filter(|&n| n > 1) {
        note.push_str(&format!("候选词至少含 {n} 个非空白字符。"));
    }
    if let Some(n) = data["empty_documents"].as_u64().filter(|&n| n > 0) {
        note.push_str(&format!("有 {n} 篇没有可用候选。"));
    }
    let b = &data["boundaries"];
    if let Some(checked) = b["source_checked_documents"].as_u64() {
        note.push_str(&format!(
            "核对原文间隔 {checked} 篇，断开 {} 处。另有 {} 篇仅依据词项判断。",
            number(b, "gap_count"),
            number(b, "token_only_documents")
        ));
    }
    note
}

fn comparison(data: &Value, keyness: bool) -> String {
    let field = data["field"].as_str().unwrap_or(UNKNOWN);
    let baseline = data["baseline_group"].as_str().unwrap_or(UNKNOWN);
    let target = if keyness {
        data["comparison_group"]
            .as_str()
            .unwrap_or(UNKNOWN)
            .to_string()
    } else if data["comparison_groups"].is_array() {
        let names = names(&data["comparison_groups"]);
        if names.is_empty() {
            "全部有效组".into()
        } else {
            names
        }
    } else {
        UNKNOWN.into()
    };
    let mut note = format!("按「{field}」分组。基准组「{baseline}」，比较组「{target}」。");
    if data["focused"] == true {
        note.push_str("仅计聚焦词项。");
    }
    if let Some(n) = data["missing_group_documents"].as_u64().filter(|&n| n > 0) {
        note.push_str(&format!("{n} 篇缺少分组值，已跳过。"));
    }
    if data["groups"] == 0 {
        note.push_str("没有可用分组，请核对分组字段和过滤规则。");
    }
    if data["baseline_status"] == "available" {
        note.push_str(&format!(
            "基准共 {} 篇、{} 词次。",
            number(data, "baseline_total_documents"),
            number(data, "baseline_total_terms")
        ));
    } else if let Some(reason) = data["baseline_reason"].as_str() {
        note.push_str(&format!("{reason}，无法计算组间差异。"));
    }
    if keyness && target.is_empty() {
        note.push_str("未指定比较组，请选择一个比较组。");
    } else if keyness && target == baseline && target != UNKNOWN {
        note.push_str("比较组与基准组相同，请选择不同分组。");
    } else if keyness
        && data["comparison_total_terms"]
            .as_u64()
            .is_some_and(|n| n > 0)
    {
        note.push_str(&format!(
            "比较组共 {} 篇、{} 词次。",
            number(data, "comparison_total_documents"),
            number(data, "comparison_total_terms")
        ));
    }
    for (key, msg) in [
        ("missing_groups", "找不到分组"),
        ("empty_groups", "分组没有可用词项"),
    ] {
        let values = names(&data[key]);
        if !values.is_empty() {
            note.push_str(&format!("{msg}「{values}」。"));
        }
    }
    if !data["count_unit"].is_string() {
        note.push_str("计数单位与平滑方式未记录。旧结果的极大比值请先核对基准组是否有该词。");
        return note;
    }
    note.push_str(match data["count_unit"].as_str() {
        Some("document") => "按文档有无计数，每篇最多计一次。频率 = 含词篇数 / 组内篇数。",
        Some("token") => "按词次计数。频率 = 该词次数 / 组内总词次。",
        _ => "计数单位未记录。",
    });
    note.push_str(&format!("两组合计至少 {} 词次、覆盖 {} 篇。每万差值 = (比较组频率 − 基准组频率) × 10000。原始比值 = 比较组频率 / 基准组频率。基准为零时留空。", number(data,"min_frequency"),number(data,"min_documents")));
    if let Some(alpha) = data["smoothing_alpha"].as_f64() {
        let which = match data["smoothing"].as_str() {
            Some("jeffreys") => "Jeffreys",
            Some("laplace") => "Laplace",
            _ => UNKNOWN,
        };
        note.push_str(&format!("另列 {which} 平滑比值，两组频率各用 (命中数 + α) / (总数 + 2α)，α = {alpha}。平滑不补缺失的组。"));
    } else if data["smoothing"] == "none" {
        note.push_str("未使用平滑。");
    }
    if keyness {
        let adjustment = match data["p_adjustment"].as_str() {
            Some("bh") => "Benjamini–Hochberg（BH）校正",
            Some("bonferroni") => "Bonferroni 校正",
            Some("none") => "未校正",
            _ => UNKNOWN,
        };
        note.push_str(&format!("按原始计数检验，G² 衡量差异大小，方向看每万差值。p 值采用自由度为 1 的卡方近似。检验 {} 个词，{adjustment}。",number(data,"test_count")));
        if let Some(n) = data["sparse_count"].as_u64().filter(|&n| n > 0) {
            note.push_str(&format!("{n} 个词的最小期望频数小于 5，近似 p 值需谨慎。"));
        }
        if let Some(level) = data["significance_level"].as_f64() {
            if level > 0. {
                note.push_str(&format!("保留所选校正方式下 p 值 ≤ {level} 的词。"));
            } else {
                note.push_str("不按显著性筛选。");
            }
        }
    }
    if let Some(min) = data["min_rate_difference"].as_f64().filter(|&n| n > 0.) {
        note.push_str(&format!("每万差值绝对值至少 {min}。"));
    }
    if data["retained_count"] == 0 {
        note.push_str("没有保留的词，请核对分组和筛选条件。");
    }
    note
}

fn institutions(data: &Value, mut add: impl FnMut(String)) {
    if let Some(by_year) = data["institution_keyword_by_year"].as_bool() {
        let group = if by_year { "分年" } else { "跨年" };
        add(format!(
            "机构关键词{group}统计，至少关联 {} 篇文档。",
            number(data, "institution_keyword_min_count")
        ));
    }
    for (key, label) in [
        ("institution_keyword_counting", "机构关键词"),
        ("institution_topic_counting", "机构主题"),
    ] {
        if let Some(mode) = data[key].as_str() {
            let method = match mode {
                "whole" => "按整个机构字段计一次",
                "first" => "仅计第一家机构",
                "full" => "合并别名、去重后每家各计一次",
                "fractional" => "合并别名、去重后各机构均分一次计数",
                _ => UNKNOWN,
            };
            add(format!("{label}{method}。"));
        }
    }
}

fn network(data: &Value, note: &mut String) {
    if let Some(unit) = data["cooccurrence_unit"].as_str() {
        let context = match unit {
            "sentence" => "句子".into(),
            "document" => "文档".into(),
            "window" => {
                let cross = match data["cross_sentence"].as_bool() {
                    Some(true) => "可跨句",
                    Some(false) => "不跨句",
                    None => "跨句设置未记录",
                };
                format!(
                    "滑动窗口（长度 {}，保留末尾短窗口，{cross}）",
                    number(data, "cooccurrence_window")
                )
            }
            _ => UNKNOWN.into(),
        };
        let score = match data["cooccurrence_score"].as_str() {
            Some("count") => "原始次数",
            Some("log_count") => "ln(1 + 次数)",
            Some("share") => "入选词对总次数中的占比",
            Some("pmi") => "点互信息 PMI（以 2 为底）",
            Some("npmi") => "归一化点互信息 NPMI",
            Some("llr") => "无符号对数似然比 G²（自然对数）",
            _ => UNKNOWN,
        };
        note.push_str(&format!(
            "共现单位为{context}，共 {} 个单位。至少共现 {} 次、覆盖 {} 篇。评分为{score}。",
            number(data, "total_units"),
            number(data, "min_cooccurrence"),
            number(data, "pair_min_docs")
        ));
        if let Some(n) = data["pair_limit"].as_u64().filter(|&n| n > 0) {
            note.push_str(&format!("最多保留 {n} 对。"));
        }
        if let Some(n) = data["isolated_tokens"].as_u64().filter(|&n| n > 0) {
            note.push_str(&format!("{n} 个词项因句界不明单独处理。"));
        }
    }
    if let Some(source) = data["edge_source"].as_str() {
        let metric = match source {
            "count" => "原始共现次数",
            "binary" => "有边记 1",
            "score" => "正值关联得分",
            _ => UNKNOWN,
        };
        note.push_str(&format!("网络边权取{metric}。最低边权按原始共现次数筛选。"));
        if let Some(n) = data["excluded_nonpositive"].as_u64().filter(|&n| n > 0) {
            note.push_str(&format!("已排除 {n} 条得分非正的边。"));
        }
    }
    if let Some(source) = data["path_distance"].as_str() {
        let metric = match source {
            "inverse" => "介数和接近中心性均按边权倒数计算距离",
            "raw" => "介数按原始边权计算距离，接近中心性按边数计算",
            "steps" => "介数和接近中心性均按边数计算距离",
            _ => "路径距离设置未记录",
        };
        note.push_str(&format!("{metric}。"));
        if data["zero_weight_policy"] == "skip" {
            note.push_str("路径计算跳过零权重边。");
        }
        if let Some(steps) = data["sample_path"].as_array().filter(|p| p.len() >= 2) {
            let path = steps
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" → ");
            note.push_str(&format!(
                "路径示例「{path}」，距离 {}。起终点直连边的权重为 {}，直连距离 {}。",
                number(data, "sample_distance"),
                number(data, "sample_weight"),
                number(data, "sample_direct_distance")
            ));
        }
    }
    if data["leiden_resolution"].is_number() {
        note.push_str(&format!(
            "Leiden 社群划分使用分辨率 {}，初始种子 {}，重启次数 {}，选中种子 {}，模块度 {}。",
            number(data, "leiden_resolution"),
            number(data, "leiden_seed"),
            number(data, "leiden_restarts"),
            number(data, "selected_seed"),
            number(data, "modularity")
        ));
        if let Some(ari) = data["stability_ari"].as_f64() {
            note.push_str(&format!(
                "多次划分两两比较的平均调整兰德指数（ARI）为 {ari}。"
            ));
        }
    }
}

/// Plain-language body shared by the run inspector, table view and HTML.
pub fn method_note(kind: &str, data: &Value) -> Option<String> {
    compose(kind, data, |_| true)
}

pub(super) fn compose(
    kind: &str,
    data: &Value,
    mut include_institution: impl FnMut(&str) -> bool,
) -> Option<String> {
    if data["semantic_operator"].is_string() {
        return None;
    }
    let kind = data["node_type"].as_str().unwrap_or(kind);
    // Pre-branch archives may only carry a display method. Recognize their
    // operation, but do not infer parameter values from the old title.
    let kind = match kind {
        "近三年与前五年的词频、增长和网络指标"
        | "自定时间窗口的词频、增长和网络指标"
        | "技术指标 · 窗口总量与年均次数比" => "technology_indicators",
        "二维轮廓系数与 Davies–Bouldin 指数" => "cluster_evaluation",
        "分组词频与基准比值" => "group_compare",
        "对数似然比 · G²" => "keyness_analysis",
        "自动 · YAKE" | "YAKE" => "keyword_extraction",
        _ => kind,
    };
    let mut note = if kind == "keyword_extraction" || data["keyword_method"].is_string() {
        keyword(data)
    } else if kind == "similarity_analysis" || data["similarity_method"].is_string() {
        similarity(data)
    } else if data["topic_quality"].is_object() {
        topic_quality(data)
    } else if kind == "technology_indicators" || data["current_year"].is_number() {
        technology(data)
    } else if kind == "technology_classification" || data["classification_thresholds"].is_object() {
        classification(data)
    } else if kind == "cluster_evaluation"
        || data["silhouette_samples"].is_number()
        || (data["space"].is_string() && data["metric"].is_string())
    {
        evaluation(data)
    } else if matches!(kind, "group_compare" | "keyness_analysis")
        || data["shared_group_index"].is_boolean()
    {
        comparison(data, kind == "keyness_analysis")
    } else {
        String::new()
    };
    institutions(data, |sentence| {
        if include_institution(&sentence) {
            note.push_str(&sentence);
        }
    });
    network(data, &mut note);
    (!note.is_empty()).then_some(note)
}

/// Accept JSON directly so old archives do not need a current StageRun.
pub fn operation_notes<'a>(
    operations: impl IntoIterator<Item = (&'a str, &'a Value)>,
) -> Vec<String> {
    // An institution aggregation may also be recorded on the keyword
    // producer. Keep a single explanation per route and output.
    let mut institutions = std::collections::BTreeSet::new();
    operations
        .into_iter()
        .filter_map(|(method, data)| {
            let note = compose(method, data, |sentence| {
                institutions.insert((
                    data["text_route"].as_u64().unwrap_or(1),
                    data["output_ordinal"].as_u64().unwrap_or(1),
                    sentence.to_owned(),
                ))
            })?;
            let mut title = if data["current_year"].is_number() || method.contains("近三年与前五年")
            {
                "技术指标".to_string()
            } else if method.is_empty() {
                "计算方法".to_string()
            } else {
                method.to_string()
            };
            if let Some(i) = data["output_ordinal"].as_u64().filter(|&i| i > 1) {
                title.push_str(&format!(" · 输出 {i}"));
            }
            if let Some(label) = data["output_label"]
                .as_str()
                .filter(|s| !s.trim().is_empty() && *s != method)
            {
                title.push_str(&format!(" · {label}"));
            }
            Some(format!("{title}。{note}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_records_with_missing_settings_do_not_inherit_current_defaults() {
        let missing = Value::Null;
        let notes = operation_notes([
            ("近三年与前五年的词频、增长和网络指标", &missing),
            ("二维轮廓系数与 Davies–Bouldin 指数", &missing),
            ("分组词频与基准比值", &missing),
            ("YAKE", &missing),
        ]);
        assert_eq!(notes.len(), 4);
        assert!(notes.iter().all(|note| note.contains("未记录")));
        assert!(!notes.join(" ").contains("近三年"));
    }

    #[test]
    fn explains_the_recorded_path_and_seed_and_does_not_repeat_the_institution_method() {
        let edges = json!({"edge_source":"score","excluded_nonpositive":3});
        let metrics = json!({"path_distance":"inverse","sample_path":["A","C","B"],"sample_distance":0.3,"sample_direct_distance":1,"sample_weight":1,"zero_weight_policy":"skip"});
        let communities = json!({"leiden_resolution":1.25,"leiden_seed":11,"leiden_restarts":2,"selected_seed":12,"modularity":0.6,"stability_ari":0.83});
        let keywords = json!({"keyword_method":"tfidf","institution_keyword_counting":"full"});
        let institutions = json!({"institution_keyword_counting":"full"});
        let notes = operation_notes([
            ("网络", &edges),
            ("指标", &metrics),
            ("社群", &communities),
            ("关键词", &keywords),
            ("机构", &institutions),
        ])
        .join(" ");
        for fragment in [
            "3 条",
            "A → C → B",
            "直连距离 1",
            "距离 0.3",
            "零权重",
            "1.25",
            "种子 12",
            "0.83",
        ] {
            assert!(notes.contains(fragment), "{notes}");
        }
        assert_eq!(notes.matches("每家各计一次").count(), 1);
    }

    #[test]
    fn named_projections_sources_and_network_settings_survive_archiving() {
        let evaluation = json!({"node_type":"cluster_evaluation","space":"tfidf","metric":"cosine","sample_count":45,"stability_runs":3,"output_ordinal":2,"output_label":"词向量复核"});
        let keyword = json!({"keyword_method":"yake","field_boundaries":"separate","source_fields":["title","filtered_tokens"],"source_document_counts":{"title":4,"filtered_tokens":7},"synthetic_titles_excluded":3,"project_scoring":"documents"});
        let cooc = json!({"cooccurrence_unit":"window","cooccurrence_window":5,"cross_sentence":false,"cooccurrence_score":"npmi","pair_limit":17,"isolated_tokens":2});
        let network = json!({"edge_source":"score","path_distance":"raw","institution_topic_counting":"fractional"});
        let notes = operation_notes([
            ("聚类", &evaluation),
            ("YAKE", &keyword),
            ("共现", &cooc),
            ("网络", &network),
        ])
        .join(" ");
        for expected in [
            "词向量复核",
            "输出 2",
            "TF-IDF 特征空间",
            "余弦距离",
            "45 篇",
            "3 次",
            "标题（4 篇）",
            "已排除 3 篇",
            "不跨字段",
            "入选文档数",
            "不跨句",
            "NPMI",
            "17 对",
            "2 个词项",
            "正值关联得分",
            "接近中心性按边数计算",
            "均分",
        ] {
            assert!(notes.contains(expected), "missing {expected}");
        }
    }
}
