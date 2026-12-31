//! Read-only column statistics. The worker returns counts and a bounded
//! summary. Changing columns never loads the table into the window thread.
use super::*;
use textflow_core::table::profile::{Column, Profile};

fn number(x: f64) -> String {
    if x != 0. && !(0.0001..1e10).contains(&x.abs()) {
        return format!("{x:.6e}");
    }
    format!("{x:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn breakdown(c: &Column, n: usize) -> String {
    let mut parts = vec![];
    if let Some(meaning) = &c.meaning {
        parts.push(meaning.clone());
    }
    parts.push(if n == 0 {
        "该输出保留了列名，没有数据行。".into()
    } else {
        format!(
            "有值 {} 行，缺失 {} 行（{:.2}%）",
            n - c.missing,
            c.missing,
            c.missing as f64 * 100. / n as f64
        )
    });
    if c.missing > 0 {
        parts.push(format!(
            "空值 {} · 空白文本 {} · 没有这个字段 {}",
            c.nulls, c.blanks, c.absent
        ));
    }
    let types = [
        ("整数", c.integers),
        ("浮点数", c.numbers - c.integers),
        ("文本", c.text),
        ("真假值", c.booleans),
        ("列表或对象", c.structured),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(name, n)| format!("{name} {n}"))
    .collect::<Vec<_>>();
    if !types.is_empty() {
        parts.push(types.join(" · "));
    }
    if let (Some(min), Some(mean), Some(max)) = (c.min, c.mean, c.max) {
        parts.push(format!(
            "仅计 {} 个数值 · 最小 {} · 平均 {} · 最大 {}",
            c.numbers,
            number(min),
            number(mean),
            number(max)
        ));
        if c.imprecise > 0 {
            parts.push(format!(
                "含 {} 个大整数，以上统计为浮点近似。请回到表格查看原值。",
                c.imprecise
            ));
        }
    }
    if let Some((min, max)) = c.text_range {
        parts.push(format!("非空文本长度 {min}–{max} 个字符"));
        if c.numeric_text > 0 {
            parts.push(format!("其中 {} 个可读作数字，仍按文本保留。需要数值运算时先确认它们是否为编号，再用「转换列类型」。",c.numeric_text));
        }
    }
    if c.exact {
        parts.push(format!("非空不同值 {} 种", c.distinct));
        if !c.frequent.is_empty() {
            let counts = c
                .frequent
                .iter()
                .map(|(v, f)| format!("{v}  × {f}"))
                .collect::<Vec<_>>()
                .join("　");
            parts.push(format!("重复较多的值（最多 3 种）\n{counts}"));
        }
    } else {
        parts.push(format!(
            "非空不同值至少 {} 种。包含嵌套结构、长文本或超过计数预算，未列高频值。",
            c.distinct
        ));
    }
    parts.join("\n")
}

fn describe(p: &Profile, key: &str) -> (String, String) {
    let n = p.columns.iter().filter(|c| c.missing > 0).count();
    let summary = format!("全表 {} 行 · {} 列 · {n} 列有缺失", p.rows, p.columns.len());
    let c = p.columns.iter().find(|c| c.name == key);
    let mut text = c.map_or_else(|| "本次没有这个字段。".into(), |c| breakdown(c, p.rows));
    if let Some(prior) = p.baseline.as_deref() {
        let prev = prior.columns.iter().find(|v| v.name == key);
        let change = match (c, prev) {
            (Some(x), Some(y)) if x.meaning != y.meaning => {
                "该列的指标定义有变化，请先核对统计口径。".into()
            }
            (Some(x), Some(y)) if p.rows == prior.rows && x.missing == y.missing => {
                "与上次相比，总行数和该列缺失行数相同。".into()
            }
            (Some(x), Some(y)) => format!(
                "本次相对上次，总行数 {:+}，该列缺失行数 {:+}。",
                p.rows as i64 - prior.rows as i64,
                x.missing as i64 - y.missing as i64
            ),
            (Some(_), None) => "上次没有这个列名。".into(),
            _ => "只有上次保存了这个列名。".into(),
        };
        text = format!(
            "{change}\n\n本次输出 · {} 行\n{text}\n\n上次输出 · {} 行",
            p.rows, prior.rows
        );
        if let Some(old) = prev {
            text.push_str(&format!("\n{}", breakdown(old, prior.rows)));
        }
    }
    (summary, text)
}

fn form(p: Profile, selected: &str) -> Form {
    let mut choices = p
        .columns
        .iter()
        .map(|c| {
            let label = if c.missing > 0 {
                format!("{} · 缺失 {} 行", c.name, c.missing)
            } else {
                c.name.clone()
            };
            (c.name.clone(), label)
        })
        .collect::<Vec<_>>();
    let origin = |p: &Profile| format!("{} · {}\n{}", p.result_key, p.run_id, p.artifact_id);
    let mut source = origin(&p);
    if let Some(last) = p.baseline.as_deref() {
        choices.extend(
            last.columns
                .iter()
                .filter(|c| !p.columns.iter().any(|v| v.name == c.name))
                .map(|c| (c.name.clone(), format!("{} · 仅上次", c.name))),
        );
        source.push_str(&format!(
            "\n\n上次输出\n{}\n仅按列名并列对照。未匹配具体行，请核对两次输入和计算设置。",
            origin(last)
        ));
    }
    let mode = if p.baseline.is_some() {
        "与上次对照"
    } else {
        "整表概况"
    };
    let title = format!("{mode} · {}", results::result_name(&p.result_key));
    if choices.is_empty() {
        return Form::new(title, vec![Item::note("没有可检查的列", source)])
            .detail(format!("本次输出共 {} 行", p.rows));
    }
    let selected = choices
        .iter()
        .find(|(k, _)| k == selected)
        .unwrap_or(&choices[0])
        .0
        .clone();
    let previous=p.previous.as_ref().filter(|_|p.baseline.is_none()).map(|id|
        json!({"run_id":p.run_id,"artifact_id":p.artifact_id,"result_key":p.result_key,"compare_with":id}));
    let mut form = Form::new(
        title,
        vec![Item::pick("profile_column", "检查字段", selected, choices).expandable()],
    )
    .choice_preview("按归档全表统计", move |fields| {
        describe(&p, &fields[0].value)
    });
    form.fields.push(Item::note("统计范围","按该次运行保存的整张表计算。搜索、排序、标记和预览行数不影响这里的统计。缺失包括空值、空白文本和未出现的字段。非空不同值按原始类型和内容区分。"));
    form.fields.push(Item::note("来源", source));
    if let Some(prev) = previous {
        form = form
            .dismiss_label("关闭")
            .commit("与上次对照", move |s, v, w, cx| {
                let mut query = prev.clone();
                query["selected"] = v["profile_column"].clone();
                s.send(Op::ProfileArtifact, query, w, cx);
                Ok(())
            })
    }
    form
}

impl Studio {
    pub(crate) fn can_profile(&self) -> bool {
        self.trace_origin().is_some()
    }
    pub(crate) fn profile_button(
        &self,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        overview::tutorial::probe(
            "profile-artifact",
            mini(
                "profile-artifact",
                Icon::TableProperties,
                "整表概况 · 检查缺失和数值范围  Ctrl+Shift+U",
                p,
            )
            .guided(self, p)
            .on_click(cx.listener(|s, _, w, cx| s.request_profile(w, cx))),
        )
    }
    pub(crate) fn request_profile(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((run, a)) = self.trace_origin() else {
            return;
        };
        let query = json!({"run_id":run["run_id"],"result_key":a["result_key"],"artifact_id":a["artifact_id"]});
        self.orb_yield_to_figure(w, cx);
        self.send(Op::ProfileArtifact, query, w, cx);
    }
    pub(crate) fn profile_detail(&mut self, v: Value, w: &mut Window, cx: &mut Context<Self>) {
        if !self.trace_origin().is_some_and(|(r, a)| {
            v["run_id"] == r["run_id"] && v["artifact_id"] == a["artifact_id"]
        }) {
            return;
        }
        let selected = field(&v, "selected").to_owned();
        match serde_json::from_value::<Profile>(v) {
            Ok(p) => self.show(form(p, &selected), w, cx),
            Err(e) => self.notice.attention(format!("无法读取整表概况 · {e}")),
        }
    }
}
