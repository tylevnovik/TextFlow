use super::*;
mod profile;
mod semantic;

fn name(nodes: &[Value], id: &str) -> String {
    nodes
        .iter()
        .find(|n| n["node_id"] == id)
        .map(|n| field(n, "label"))
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
        .to_owned()
}

fn summary(trace: &Value, nodes: &[Value]) -> String {
    let fused: usize = rows(&trace["groups"])
        .iter()
        .map(|g| rows(&g["node_ids"]).len())
        .sum();
    if trace["mode"] == "rust" {
        if trace["result_reuse_source"].is_string() {
            "Rust 原生 · 复用全库结果".into()
        } else if fused > 0 {
            format!("Rust 原生 · 合并计算 {fused} 个节点")
        } else {
            "Rust 原生 · 按流程计算".into()
        }
    } else if trace["mode"] == "reference" {
        "独立复算 · 未使用节点和图表缓存".into()
    } else if fused > 0 {
        format!("自动优化 · Rust 合并计算 {fused} 个节点")
    } else if !rows(&trace["fallback_reasons"]).is_empty() {
        "自动优化 · 已回退到独立节点".into()
    } else if nodes.iter().any(|n| n["cache_hit"] == true) {
        "自动优化 · 已复用上次计算".into()
    } else {
        "自动优化 · 按节点执行".into()
    }
}
fn reuse(trace: &Value) -> String {
    [
        ("tfidf", "TF-IDF 矩阵"),
        ("keywords", "关键词"),
        ("token_frame", "词项表"),
        ("group_index", "分组词频"),
    ]
    .into_iter()
    .filter_map(|(key, label)| {
        let n = trace["shared_inputs"][key].as_u64()?;
        (n > 0).then(|| format!("{label} {n} 次"))
    })
    .collect::<Vec<_>>()
    .join("，")
}

pub(super) fn stage(n: &Value) -> Option<&'static str> {
    match field(n, "timing_scope") {
        "input" => Some("输入"),
        "statistics" => Some("统计"),
        "result_reuse" => Some("全库复用"),
        "preparation" => Some("预处理"),
        "vectors" => Some("向量分析"),
        _ => None,
    }
}

pub(super) fn algorithm(data: &Value) -> String {
    let backend = match field(data, "backend") {
        "rust" => "Rust",
        "python" => "Python",
        other => other,
    };
    let mut label = format!("{backend} · {}", field(data, "method"));
    let reason = field(data, "reason");
    if !reason.is_empty() {
        label.push_str(&format!("（{reason}）"));
    }
    label
}

pub(super) fn timings(trace: &Value) -> Option<String> {
    let io = trace.get("io")?.as_object()?;
    let mut lines = Vec::new();
    for (key, label) in [
        ("compile_ms", "流程编译"),
        ("input_ms", "读取输入"),
        ("snapshot_ms", "写入快照"),
        ("total_compute_ms", "分析计算"),
        ("package_ms", "打包和导出"),
        ("persist_ms", "保存运行记录"),
    ] {
        if let Some(v) = io
            .get(key)
            .or_else(|| trace.get(key))
            .and_then(Value::as_f64)
        {
            lines.push(format!("{label}    {v:.2} ms"));
        }
    }
    if let Some(source) = trace["result_reuse_source"].as_str() {
        lines.push(format!("计算来源    {source}。保留本次快照、历史和导出。"));
    }
    if let streams = rows(&trace["text_routes"])
        && !streams.is_empty()
    {
        for (i, r) in streams.iter().enumerate() {
            let title = string(&trace["route_names"][i]);
            let reuse = r["shared_from"].as_u64().map_or_else(
                || format!("复用 {} 篇", r["reused"]),
                |from| format!("共用路径 {from} 的过滤前词项"),
            );
            lines.push(format!(
                "路径 {} · {title}    {} 篇，{} 个词项，{reuse}，耗时 {:.1} ms",
                i + 1,
                r["documents"],
                r["tokens"],
                r["duration_ms"].as_f64().unwrap_or(0.)
            ));
        }
    } else if let Some(passes) = trace["analysis_passes"].as_u64().filter(|n| *n > 1) {
        lines.push(format!(
            "{passes} 组分析共用预处理后的词项。各组耗时和产物见相应节点。"
        ));
    }
    if io.get("request_reused").and_then(Value::as_bool) == Some(true) {
        lines.push("输入与处理选项一致，已为本次运行另存相同的复算请求。".to_string())
    }
    if io.get("program_reused").and_then(Value::as_bool) == Some(true) {
        lines.push("预处理参数和词表未变，复用了已编译的词表索引与分词规则。".to_string())
    } else if io.get("rules_reused").and_then(Value::as_bool) == Some(true) {
        lines.push("词表选择未变，已复用本项目的规则。".to_string())
    }
    if let Some(n) = io
        .get("reused_tables")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
    {
        lines.push(format!(
            "复用 {n} 张内容完全相同的表的压缩数据，已单独保存本次结果。"
        ));
    }
    if let Some(n) = io
        .get("unchanged_tables")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
    {
        lines.push(format!(
            "当前结果中有 {n} 张表内容未变，跳过重复写入，各次运行仍有独立历史。"
        ));
    }
    if let Some(n) = io
        .get("reused_files")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
    {
        lines.push(format!("复用 {n} 个内容相同的文件，已写入本次运行目录。"));
    }
    if let Some(outputs) = io.get("export_ms").and_then(Value::as_object) {
        let details = outputs
            .iter()
            .filter_map(|(k, v)| Some(format!("{} {:.2} ms", k.to_uppercase(), v.as_f64()?)))
            .collect::<Vec<_>>();
        if !details.is_empty() {
            lines.push(format!(
                "其中 {}。各格式可并行写入，耗时不可直接相加。",
                details.join("，")
            ));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(super) fn details(trace: &Value, n: &Value) -> Option<String> {
    let ops = &trace["operations"];
    let id = field(n, "node_id");
    let kind = field(n, "node_type");
    let op = ops.get(format!("@{id}")).or_else(|| {
        // Never substitute an unrelated primary stage for a missing older
        // record of a duplicated node or a second text route.
        let secondary = trace["analysis_outputs"]
            .as_object()
            .is_some_and(|outputs| {
                outputs.values().any(|v| {
                    v["node_id"] == id
                        && ["ordinal", "pass", "route"]
                            .iter()
                            .any(|key| v[key].as_u64().is_some_and(|value| value > 1))
                })
            });
        if secondary { None } else { ops.get(kind) }
    });
    let Some(op) = op else {
        return textflow_core::method_note(kind, &Value::Null)
            .map(|_| "本次运行未记录此分支的计算参数。".to_owned());
    };
    let mut lines = vec![format!(
        "输入 {} 条，输出 {} 条。",
        display(&op["input_count"]),
        display(&op["output_count"])
    )];
    let data = &op["details"];
    if let Some(info) = semantic::detail(ops, data) {
        if let Some(source) = trace["result_reuse_source"].as_str() {
            lines.push(format!(
                "本次直接复用运行 {source} 的结果，以下推理统计与耗时来自原运行记录。"
            ));
        }
        lines.push(info);
    }
    if let Some(note) = textflow_core::method_note(field(n, "node_type"), data) {
        lines.push(note);
    }
    if let Some(algo) = data["algorithm"].as_str() {
        let state = if data["converged"] == true {
            "已收敛"
        } else {
            "达到迭代上限"
        };
        lines.push(format!(
            "{} · {} 个特征，{} 个主题，迭代 {} 轮，{}。",
            algo.to_uppercase(),
            display(&data["features"]),
            display(&data["groups"]),
            display(&data["iterations"]),
            state
        ));
    }
    if data["reused"] == true {
        lines.push("复用了同一输入和参数下拟合的模型。".into());
    }
    if data["shared_group_index"] == true {
        lines.push("分组比较与关键性分析共用分组词频。".into());
    }
    if let Some(pass) = data["passed"].as_bool() {
        lines.push(format!(
            "观测值 {}，阈值 {}，{}。",
            display(&data["observed_value"]),
            display(&data["threshold"]),
            if pass { "已放行" } else { "已拦截" }
        ));
    }
    if let Some(wait) = data["waiting"].as_bool() {
        lines.push(format!(
            "复核状态为{}，{}。",
            results::status(field(data, "status")),
            if wait { "尚未放行" } else { "已放行" }
        ));
    }
    if let Some(hit) = data["matched_count"].as_u64() {
        lines.push(format!(
            "匹配 {hit} 条，未匹配 {} 条。",
            display(&data["unmatched_count"])
        ));
    }
    Some(lines.join("\n"))
}

impl Studio {
    pub(super) fn execution_plan(&self, run: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let nodes = rows(&run["node_runs"]);
        let trace = &run["execution_plan"];
        let batches = rows(&trace["batches"]);
        if batches.is_empty() {
            return blank(
                Icon::Workflow,
                "本次运行未记录执行计划",
                "旧版运行仍可检查节点与日志。下次运行将自动记录计算批次、缓存和融合情况。",
                p,
            );
        }
        let native = trace["mode"] == "rust";
        let profile = profile::Profile::read(trace).filter(|_| native);
        let cache = trace["cache_hits"].as_u64().unwrap_or_default();
        let charts = rows(&trace["chart_cache_hits"]).len();
        let wide = self.panel_width >= 780.;
        let mut headline = col()
            .rounded(px(14.))
            .p(px(16.))
            .gap(px(11.))
            .bg(rgb(wash(p)))
            .child(
                row()
                    .gap(px(12.))
                    .child(tag_icon(Icon::Workflow, brand(p), 36.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(heading(summary(trace, nodes), p))
                            .child(tiny(
                                format!(
                                    "{} 个批次   ·   {} 个节点   ·   编译 {} ms   ·   并发上限 {}",
                                    batches.len(),
                                    nodes.len(),
                                    display(&trace["compile_ms"]),
                                    display(&trace["workers"])
                                ),
                                p,
                            )),
                    )
                    .child(
                        col()
                            .items_end()
                            .child(bold(
                                if let Some(profile) = profile {
                                    profile.total()
                                } else if native {
                                    format!("计算 {} ms", display(&trace["total_compute_ms"]))
                                } else {
                                    format!("复用 {cache} 个节点")
                                },
                                14.,
                                teal(p),
                            ))
                            .child(tiny(
                                if profile.is_some() {
                                    format!("{} 篇文档", display(&trace["document_count"]))
                                } else if native {
                                    format!("复用 {cache} 个节点")
                                } else {
                                    format!("复用 {charts} 张图表")
                                },
                                p,
                            )),
                    ),
            );
        if let Some(entry) = trace.get("resources")
            && let Ok(gate) =
                serde_json::from_value::<textflow_core::resources::Decision>(entry.clone())
        {
            headline = headline.child(
                text(format!("运行前内存检查 · {}", gate.summary()), 13., ink(p))
                    .line_height(px(20.)),
            );
        }
        if let Some(profile) = profile {
            headline = headline.child(profile.chart(p, cx));
        }
        if let Some(report) = semantic::summary(trace) {
            headline = headline.child(hairline(p)).child(
                col()
                    .gap(px(5.))
                    .child(bold("本地模型与向量复用", 13., brand(p)))
                    .child(text(report, 13., ink(p)).line_height(px(21.))),
            );
        }
        for (i, g) in rows(&trace["groups"]).iter().enumerate() {
            let src = g["source"]
                .get(0)
                .and_then(Value::as_str)
                .unwrap_or_default();
            let labels = rows(&g["node_ids"])
                .iter()
                .filter_map(Value::as_str)
                .map(|id| name(nodes, id))
                .collect::<Vec<_>>()
                .join("、");
            let title = format!(
                "融合组 {}   ·   读取「{}」的 {} 篇文档   ·   共享计算 {} ms",
                i + 1,
                name(nodes, src),
                display(&g["document_count"]),
                display(&g["duration_ms"])
            );
            headline = headline.child(hairline(p)).child(
                col()
                    .gap(px(5.))
                    .child(bold(title, 13., brand(p)).line_height(px(20.)))
                    .child(
                        text(format!("{labels}共享一次扫描，各自保留结果。"), 13., ink(p))
                            .line_height(px(21.)),
                    ),
            );
        }
        if let Some(source) = trace["result_reuse_source"].as_str() {
            headline = headline.child(
                text(
                    "输入、词表和工作流一致，沿用原有统计与模型。本次快照、文件和日志已独立保存。",
                    13.,
                    teal(p),
                )
                .line_height(px(21.)),
            );
            if let Some(index) = self
                .project()
                .and_then(|pr| pr.run_history.iter().position(|r| r["run_id"] == source))
            {
                headline = headline.child(
                    row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.))
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("computation-source", &_bounds, _cx)
                        })
                        .child(
                            button(
                                "computation-source",
                                Icon::FileClock,
                                "查看计算来源",
                                false,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |s, _, w, cx| {
                                    s.history.index = index;
                                    s.run_tab(5, w, cx)
                                },
                            )),
                        )
                        .child(tiny(format!("第 {} 次运行 · {source}", index + 1), p)),
                );
            } else {
                headline = headline.child(tiny(format!("计算来源 · {source}"), p));
            }
        } else if let Some(n) = trace["reused_documents"].as_u64().filter(|&n| n > 0) {
            headline = headline.child(
                text(
                    format!(
                        "复用 {n} / {} 篇文档的逐篇处理结果，已重新汇总全库。",
                        display(&trace["document_count"])
                    ),
                    13.,
                    teal(p),
                )
                .line_height(px(21.)),
            );
        }
        let shared = reuse(trace);
        if !shared.is_empty() {
            headline = headline.child(
                text(format!("本次运行内复用  ·  {shared}"), 13., teal(p)).line_height(px(21.)),
            );
        }
        if native && !trace["result_reuse_source"].is_string() {
            let parallel = if trace["parallel_branches"] == true {
                "分支并行"
            } else {
                "按序处理"
            };
            headline = headline.child(
                text(
                    format!(
                        "{parallel}    ·    预处理 {} ms    ·    统计 {} ms    ·    向量分析 {} ms",
                        display(&trace["preparation_ms"]),
                        display(&trace["statistics_ms"]),
                        display(&trace["vectors_ms"])
                    ),
                    13.,
                    muted(p),
                )
                .line_height(px(20.)),
            );
        }
        for n in nodes.iter().filter(|_| !native) {
            let id = field(n, "node_id");
            let method = &trace["algorithms"][id];
            if method.is_object() {
                headline = headline.child(
                    text(
                        format!("{}  ·  {}", name(nodes, id), algorithm(method)),
                        13.,
                        ink(p),
                    )
                    .line_height(px(21.)),
                );
            }
        }
        for why in rows(&trace["fallback_reasons"]) {
            headline = headline.child(
                text(
                    format!("{}，已通过独立计算完成。", string(why)),
                    13.,
                    p.amber,
                )
                .line_height(px(22.)),
            );
        }
        let mut body = col().gap(px(18.)).pr(px(8.)).child(headline).child(
            row()
                .justify_between()
                .child(heading("计算顺序", p))
                .child(tiny("选择节点查看端口、样例和耗时", p)),
        );
        for (i, batch) in batches.iter().enumerate() {
            let mut chips = row().flex_1().min_w_0().flex_wrap().gap(px(7.));
            for id in rows(batch) {
                let Some((j, n)) = nodes.iter().enumerate().find(|(_, n)| n["node_id"] == *id)
                else {
                    continue;
                };
                let label = field(n, "label").to_owned();
                let (provenance, colr) = if n["cache_hit"] == true {
                    ("缓存".to_owned(), teal(p))
                } else if let Some(g) = n["fusion_group"].as_u64() {
                    (format!("融合 {g}"), brand(p))
                } else if let Some(timing) = stage(n) {
                    (timing.to_string(), muted(p))
                } else if n["status"] == "failed" {
                    ("失败".into(), p.minus)
                } else {
                    (format!("{} ms", display(&n["duration_ms"])), muted(p))
                };
                let chip = tap(("batch-node", j))
                    .h(px(34.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(9.))
                    .aria_label(format!("{label} · {provenance}"))
                    .border_1()
                    .border_color(rgb(line(p)))
                    .bg(tint(colr, 9))
                    .hover(move |s| s.bg(tint(colr, 24)).border_color(rgb(colr)))
                    .child(dot(colr))
                    .child(text(clip(&label, if wide { 16 } else { 10 }), 13., ink(p)))
                    .child(text(provenance, 12., colr))
                    .on_click(cx.listener(move |this, _, w, cx| this.node_detail(j, w, cx)));
                chips = chips.child(chip);
            }
            body = body.child(
                row()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        row()
                            .w(px(69.))
                            .h(px(34.))
                            .flex_shrink_0()
                            .gap(px(8.))
                            .child(bold(format!("{:02}", i + 1), 14., muted(p)))
                            .child(div().bg(rgb(line(p))).h(px(1.)).flex_1()),
                    )
                    .child(chips),
            );
        }
        body=body.child(hairline(p)).child(text("批次按依赖关系排列。阶段内的多个节点共享耗时，并行分支的计算时间有重叠，请勿累加。",12.,muted(p)).line_height(px(20.))).pb(px(18.));
        scroll("plan-batches", &self.aux, body)
    }
}

#[cfg(test)]
mod tests {
    use super::{algorithm, name, reuse, summary};
    use serde_json::json;

    #[test]
    fn keyword_and_metric_details_use_the_bound_node_instead_of_another_branch() {
        let trace = json!({"operations":{
            "keyword_extraction":{"details":{"keyword_method":"yake","fallback_documents":3}},
            "@other":{"details":{"keyword_method":"c_value","top_k_per_doc":4,"top_k_project":17,
                "project_scoring":"corpus","boundaries":{"source_checked_documents":8,"gap_count":15,"token_only_documents":2}}},
            "similarity_analysis":{"details":{"similarity_method":"dice","minimum":0.35,"limit":9}}
        }});
        let note = super::details(
            &trace,
            &json!({"node_id":"other","node_type":"keyword_extraction"}),
        )
        .unwrap();
        assert!(
            note.contains("完整语料")
                && note.contains("断开 15 处")
                && note.contains("17 项")
                && !note.contains("YAKE")
        );
        let mut archived = trace.clone();
        archived["analysis_outputs"] = json!({"keyword_result__2":{"node_id":"other","ordinal":2}});
        archived["operations"]
            .as_object_mut()
            .unwrap()
            .remove("@other");
        let missing = super::details(
            &archived,
            &json!({"node_id":"other","node_type":"keyword_extraction"}),
        )
        .unwrap();
        assert!(missing.contains("未记录") && !missing.contains("YAKE"));
        let note = super::details(
            &trace,
            &json!({"node_id":"s","node_type":"similarity_analysis"}),
        )
        .unwrap();
        assert!(note.contains("Dice") && note.contains("0.35") && note.contains("9 对"));
    }

    #[test]
    fn changed_audit_parameters_are_shown_in_the_run_inspector() {
        let trace = json!({"operations":{
            "technology_indicators":{"details":{"current_year":2026,"recent_years":1,"baseline_years":2}},
            "cluster_evaluation":{"details":{"metric":"manhattan","dimensions":["x","y"],"silhouette_samples":4}},
            "keyword_extraction":{"details":{"keyword_method":"yake","source_fields":["filtered_tokens"],"project_scoring":"maximum","fallback_documents":0}},
            "group_compare":{"details":{"field":"source","groups":1,"baseline_reason":"无基准数据（找不到基准组）","count_unit":"token"}}
        }});
        let note =
            |kind: &str| super::details(&trace, &json!({"node_id":"id","node_type":kind})).unwrap();
        assert!(note("technology_indicators").contains("2024–2025"));
        assert!(!note("technology_indicators").contains("近三年"));
        assert!(note("cluster_evaluation").contains("曼哈顿距离"));
        let kw = note("keyword_extraction");
        assert!(
            kw.contains("最大值")
                && kw.contains("过滤词项")
                && !kw.contains("标题")
                && !kw.contains("关键词字段")
        );
        assert!(note("group_compare").contains("无基准数据"));
    }

    #[test]
    fn reused_keyword_details_attribute_shared_inference_to_the_source_run() {
        let node = json!({"node_id":"kw","node_type":"semantic_keywords"});
        let mut trace = json!({"operations":{
            "@kw":{"input_count":2,"output_count":8,"details":{
                "semantic_operator":"semantic_keywords","shared_with":"@emb"}},
            "@emb":{"details":{"backend":"rten","batch_size":8,"duration_ms":48.5,
                "batches":[{"model":"bge","inferred":10}],
                "analysis":{"keywords":{"method":"embedrank","mmr":true,"mmr_lambda":0.7}}}}
        }});
        let direct = super::details(&trace, &node).unwrap();
        assert!(!direct.contains("原运行记录"));
        trace["result_reuse_source"] = json!("run-7");
        let reused = super::details(&trace, &node).unwrap();
        assert!(reused.contains("复用运行 run-7 的结果"));
        assert!(reused.contains("EmbedRank") && reused.contains("λ = 0.7"));
        let (_, original) = reused.split_once("来自原运行记录。").unwrap();
        assert!(original.contains("48.5 ms") && original.contains("推理 10 条"));
    }

    #[test]
    fn reports_actual_execution_not_candidates() {
        assert_eq!(
            reuse(&json!({"shared_inputs":{"keywords":1,"tfidf":3,"token_frame":0}})),
            "TF-IDF 矩阵 3 次，关键词 1 次"
        );
        assert_eq!(
            algorithm(&json!({"backend":"rust","method":"相似度"})),
            "Rust · 相似度"
        );
        assert!(
            algorithm(&json!({"backend":"python","method":"相似度","reason":"手动复算"}))
                .contains("手动复算")
        );
        let cached = json!({"mode":"rust","result_reuse_source":"run-7","io":{}});
        assert!(summary(&cached, &[]).contains("复用全库结果"));
        assert!(super::timings(&cached).unwrap().contains("run-7"));
        let indexed = json!({"mode":"rust","io":{"program_reused":true}});
        assert!(super::timings(&indexed).unwrap().contains("词表索引"));
        let plan = json!({"candidates":["a","b","c"],"groups":[{"node_ids":["b","c"]}]});
        assert!(summary(&plan, &[]).contains("2 个节点"));
        assert!(summary(&json!({"mode":"reference"}), &[]).contains("独立复算"));
        assert!(summary(&json!({"fallback_reasons":["不可用"]}), &[]).contains("回退"));
        assert_eq!(name(&[], "旧节点"), "旧节点");
    }
}
