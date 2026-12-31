//! Keep the inspector bound to a single archived document and route. One
//! choice changes what is shown, a separate deliberate action saves evidence.
use super::*;
use anyhow::Context as _;
use textflow_core::table::changes::{By, Jump, Marked, Pair};

fn heading(name: &str, n: usize, unit: &str, part: &Marked) -> String {
    if part.clipped {
        if let Some(first) = part.first {
            return format!("{name} · {first}–{} / {n} {unit}", part.last);
        }
        return format!("{name} · 共 {n} {unit} · 此处为空");
    }
    format!("{name} · {n} {unit}")
}
fn stage(key: &str) -> (&'static str, &'static str, &'static str) {
    match key {
        "clean" => ("清洗正文", "原始正文", "清洗后"),
        "normalize" => ("规范化与文本规则", "清洗后", "规范化后"),
        "tokenize" => ("分词与组合", "初分词", "交给词典"),
        "dictionary" => ("应用词典", "词典处理前", "词典处理后"),
        "filter" => ("过滤词项", "过滤前", "最终保留"),
        _ => ("当次输入", "原始正文", "当次输出"),
    }
}
fn reason(key: &str) -> &str {
    match key {
        "min_length" => "词太短",
        "max_length" => "词太长",
        "numeric" => "纯数字",
        "min_df" => "覆盖篇数不足",
        "min_tf" => "出现次数不足",
        "pos" => "词性过滤",
        x => x,
    }
}
fn filter_note(review: &Value) -> String {
    let s = &review["scope"];
    let f = &s["filter"];
    let mut policy = vec![
        format!("最短 {} 字符", f["min_length"]),
        format!("至少出现 {} 次", f["min_tf"]),
        format!("至少覆盖 {} 篇", f["min_df"]),
    ];
    if f["max_length"] != 0 {
        policy.push(format!("最长 {} 字符", f["max_length"]));
    }
    if f["numeric"] == true {
        policy.push("去掉纯数字".into());
    }
    if f["pos"] == true {
        policy.push("按词性过滤".into());
    }
    let mut lines = vec![policy.join(" · ")];
    if s["global_filter"] == true {
        lines.push(format!(
            "频次或词性需要全局统计。已按原分支全部 {} 篇核对。",
            s["total"]
        ));
    }
    let counts = s["removed"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{} {v}", reason(k)))
        .collect::<Vec<_>>();
    if counts.is_empty() {
        lines.push("这一步没有移除词项。".into());
    } else {
        lines.push(counts.join(" · "));
        lines.push(if rows(&review["removed"]).is_empty() {
            "当前片段没有移除项".into()
        } else {
            "按过滤前的位置列出当前片段的前 12 个移除项".into()
        });
        for row in rows(&review["removed"]) {
            lines.push(format!(
                "第 {} 项　{}　{}",
                row[0],
                string(&row[2]),
                reason(row[1].as_str().unwrap_or_default())
            ));
        }
    }
    lines.join("\n")
}

fn rules(v: &Value) -> String {
    let mut text = vec![format!(
        "这次复算产生 {} 条规则记录，最多展示前 12 条。",
        v["scope"]["rules"]
    )];
    for row in rows(&v["rules"]) {
        let kind = match field(row, "type") {
            "stopwords" => "停用词",
            "synonym_map" => "同义词",
            "near_synonym_map" => "近义词",
            "exclusion_terms" => "排除词",
            "standard_terms" => "标准词",
            "regex_rules" => "正则替换",
            "phrase_lexicon" => "短语保护",
            "custom_lexicon" => "自定义词典",
            "pos_filter" => "词性过滤",
            "english_lemma" => "英文词形",
            "traditional_to_simplified" => "繁简转换",
            "review_negation" => "否定词保护",
            other => other,
        };
        let from = field(row, "from");
        let to = field(row, "to");
        let action = match field(row, "action") {
            "drop" => format!("移除 {from}"),
            "protect" => format!("保留 {from}"),
            _ => format!("{from} → {to}"),
        };
        text.push(format!("{kind} · {action}（{} 次）", row["hits"]));
    }
    text.join("\n")
}

impl Studio {
    pub(super) fn document_versions(
        &mut self,
        mut v: Value,
        mut query: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut payload = v["review"].take();
        let review = &mut payload;
        let pairs: Vec<Pair> = serde_json::from_value(review["pairs"].take())?;
        let located: Option<Jump> = serde_json::from_value(review["jump"].take())?;
        let bounds = pairs
            .iter()
            .map(|p| (p.key.clone(), p.old_count, p.new_count, p.changes))
            .collect::<Vec<_>>();
        let s = &review["scope"];
        let doc = field(s, "doc_id");
        let choices = pairs
            .iter()
            .map(|d| {
                let state = if d.changes == 0 {
                    "无变化"
                } else if d.grouped {
                    "长段合并"
                } else {
                    "有变化"
                };
                let summary = if d.changes > 0 {
                    format!("{state} · {} 处", d.changes)
                } else {
                    state.into()
                };
                (d.key.clone(), format!("{} · {summary}", stage(&d.key).0))
            })
            .collect::<Vec<_>>();
        let first = pairs
            .iter()
            .find(|v| located.as_ref().is_some_and(|x| x.phase == v.key))
            .or_else(|| pairs.iter().find(|v| v.changes > 0))
            .or_else(|| pairs.first())
            .context("没有可对照的阶段")?;
        let mut fields =
            vec![Item::pick("phase", "对照步骤", first.key.clone(), choices).expandable()];
        for d in pairs {
            let key = d.key.clone();
            let (_, a, b) = stage(&key);
            let unit = if matches!(key.as_str(), "input" | "clean" | "normalize") {
                "字符"
            } else {
                "项"
            };
            let clip = d.before.clipped || d.after.clipped;
            let names = [
                heading(a, d.old_count, unit, &d.before),
                heading(b, d.new_count, unit, &d.after),
            ];
            let state = if d.changes == 0 {
                "本步内容一致"
            } else if d.grouped {
                "合并显示改动范围，范围内可能含保留内容"
            } else {
                "底色标出有变化的片段"
            };
            let caption = if clip {
                format!("{state} · 显示节选")
            } else {
                state.into()
            };
            let caption = if let Some(jump) = located.as_ref().filter(|j| j.phase == key) {
                let at = jump.at;
                let loc = match jump.by {
                    By::Change => format!("第 {at} 处变化"),
                    By::Before => format!("处理前第 {at} 个{unit}"),
                    By::After => format!("处理后第 {at} 个{unit}"),
                };
                format!("{loc}起 · {caption}")
            } else {
                caption
            };
            fields.push(Item::text_changes(&caption, names, d).keyed(&format!("pair-{key}")));
        }
        if s["has_tokens"] == true {
            let order = if s["ordered"] == true {
                "保留词序"
            } else {
                "已重新排序，不代表原文出现顺序"
            };
            let ngrams = if s["ngrams"] == true {
                "已生成相邻词组合"
            } else {
                "未生成相邻词组合"
            };
            fields.push(Item::note("分词后",format!("初分词已经过分词器和短语处理。此后按至少 {} 个字符筛选，{ngrams}。{order}。",s["min_before"])).keyed("info-tokenize"));
            fields.push(Item::note("哪些词被过滤", filter_note(review)).keyed("info-filter"));
        }
        if s["rules"] != 0 {
            fields.push(Item::note("本篇各阶段的规则记录", rules(review)));
        }
        let audit = if s["original_audit"] == true {
            "本次重新核对了规则。"
        } else {
            "当时没有开启详细规则审计。上方规则来自本次复算。"
        };
        let origin = format!(
            "运行 {} · 分支 {} · {}\n{} · 第 {} 行",
            field(&query, "run_id"),
            s["route"],
            doc,
            field(&query, "result_key"),
            query["indices"][0].as_u64().unwrap_or(0) + 1
        );
        fields.push(Item::note("复算依据",format!("{origin}\n已验证运行请求的摘要和最终输出。{audit}文本按可见字符对齐，词项按处理阶段对齐，重复片段可能有多种对齐方式。删除位置按规则实际命中的词序记录。")));
        let kb = v["snapshot_bytes"].as_u64().unwrap_or(0) as f64 / 1024.;
        fields.push(Item::pick("next","下一步","close",vec![
            ("close".into(),"查看完毕".into()),("jump".into(),"定位变化或指定位置…".into()),("forward".into(),"查看这篇文档的去向".into()),("pin".into(),format!("固定完整对照 · {kb:.1} KiB"))
        ]).hint("固定会把原文、各阶段完整内容、变化位置和规则记录保存到项目。可在「数据表输入」复用。分享时请核对正文。"));
        fields.push(Item::pick(
            "by",
            "在本步定位",
            "change",
            vec![
                ("change".into(), "第几处变化".into()),
                ("before".into(), "处理前的字符或词项".into()),
                ("after".into(), "处理后的字符或词项".into()),
            ],
        ));
        fields.push(Item::line("at", "序号", "1").hint(
            "序号从 1 起算。按当时的设置重新核对。若选在一段替换中，另一侧从该变化起点显示。",
        ));
        let forward = json!({"mode":"downstream","doc_id":doc,"run_id":query["run_id"]});
        query["sha256"] = v["sha256"].take();
        let last = if s["has_tokens"] == true {
            "最终词序"
        } else {
            "最终正文"
        };
        let form = Form::new("对照处理前后", fields)
            .detail(format!("{doc} · {last}与归档一致"))
            .show_fields_when(|items, key| {
                if matches!(key, "by" | "at") {
                    return items.iter().any(|i| i.key == "next" && i.value == "jump");
                }
                key.strip_prefix("pair-")
                    .or_else(|| key.strip_prefix("info-"))
                    .is_none_or(|k| k == items[0].value)
            })
            .commit("确定", move |s, v, w, cx| {
                if v["next"] == "jump" {
                    let phase = field(&v, "phase").to_owned();
                    let (_, old, new, changes) = bounds
                        .iter()
                        .find(|p| p.0 == phase)
                        .context("请重新选择步骤")?;
                    let j = Jump {
                        phase,
                        by: serde_json::from_value(v["by"].clone())?,
                        at: field(&v, "at")
                            .trim()
                            .parse()
                            .context("请输入从 1 开始的整数")?,
                    };
                    j.validate(*old, *new, *changes)?;
                    let mut req = query.clone();
                    req["jump"] = serde_json::to_value(j)?;
                    s.send(Op::TraceEvidence, req, w, cx);
                } else if v["next"] == "pin" {
                    s.send(Op::PinEvidence, query.clone(), w, cx);
                } else if v["next"] == "forward" {
                    s.send(Op::TraceEvidence, forward.clone(), w, cx);
                }
                Ok(())
            });
        self.show(form, w, cx);
        Ok(())
    }
}
