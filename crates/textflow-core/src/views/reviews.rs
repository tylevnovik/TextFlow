//! A review selector contains only the immutable source identity and the
//! digest of the chosen decisions. Answers live in this project's review
//! history. A revision creates a new selectable version without moving old ones.
use crate::model::{Project, field, rows};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use textflow_compute::frame::Frame;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    project: String,
    run: String,
    key: String,
    as_of: String,
    decisions: usize,
    digest: String,
}
fn stamp(v: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(field(v, "resolved_at"), &Rfc3339).ok()
}
fn eligible(t: &Value, pid: &str) -> bool {
    let target = &t["target_ref"];
    let kind = crate::result_base(field(target, "result_key"));
    t["status"] == "resolved"
        && t["project_id"] == pid
        && t["review_type"] == kind
        && crate::semantic::classification_column(kind).is_some()
        && !field(t, "review_id").is_empty()
        && !field(&t["payload"], "score_id").is_empty()
        && !field(&t["payload"], "input_digest").is_empty()
        && !field(target, "doc_id").is_empty()
        && target["doc_id"] == t["payload"]["doc_id"]
}
fn agreed(t: &Value, answer: &Value) -> Result<Value> {
    let label = field(answer, "human_label");
    let target = &t["target_ref"];
    ensure!(
        answer["decision"] == "resolve"
            && !field(answer, "reason").trim().is_empty()
            && !label.is_empty()
            && (matches!(label, "存疑" | "无关")
                || rows(&t["payload"]["choices"]).iter().any(|v| v == label)),
        "缺少人工核定标签或理由，请在复核队列检查"
    );
    Ok(
        json!({"doc_id":target["doc_id"],"score_id":t["payload"]["score_id"],"input_digest":t["payload"]["input_digest"],
        "review_id":t["review_id"],"review_run":target["run_id"],"review_key":target["result_key"],
        "review_time":answer["resolved_at"],"review_reason":answer["reason"],"human_label":label}),
    )
}
fn digest(values: &[Value]) -> Result<String> {
    Ok(crate::semantic::input_digest(&serde_json::to_string(
        values,
    )?))
}
fn name(v: &Version) -> String {
    let time = v
        .as_of
        .chars()
        .take(19)
        .collect::<String>()
        .replace('T', " ");
    let title = crate::semantic::title(crate::result_base(&v.key)).unwrap_or("分类");
    let ordinal = v
        .key
        .rsplit_once("__")
        .map_or(String::new(), |(_, n)| format!(" · {n}"));
    format!(
        "{title}{ordinal} · {} 条 · {time} UTC · {}",
        v.decisions, v.run
    )
}
pub(crate) fn description(token: &str) -> String {
    serde_json::from_str::<Version>(token)
        .ok()
        .filter(|v| {
            v.key.len() <= 100
                && v.run.len() <= 96
                && crate::semantic::classification_column(crate::result_base(&v.key)).is_some()
        })
        .map(|v| name(&v))
        .unwrap_or_else(|| "核定版本不可用".into())
}
pub fn review_choices(pr: &Project, saved: &str) -> Vec<(String, String)> {
    let mut grouped = BTreeMap::new();
    for t in pr.review_tasks.iter().filter(|v| eligible(v, &pr.id)) {
        let r = &t["target_ref"];
        let key = (field(r, "run_id"), field(r, "result_key"));
        if let Ok(v) = agreed(t, &t["resolution"])
            && let Some(at) = stamp(&t["resolution"])
        {
            grouped.entry(key).or_insert_with(Vec::new).push((at, v));
        }
    }
    let mut options = vec![(String::new(), "请选择已核定的分类结果".into())];
    for ((run, key), mut values) in grouped {
        values.sort_by(|a, b| field(&a.1, "review_id").cmp(field(&b.1, "review_id")));
        let Some((_, last)) = values.iter().max_by_key(|(at, _)| *at) else {
            continue;
        };
        let as_of = field(last, "review_time").to_owned();
        let answers = values.into_iter().map(|(_, v)| v).collect::<Vec<_>>();
        let Ok(digest) = digest(&answers) else {
            continue;
        };
        let version = Version {
            project: pr.id.clone(),
            run: run.into(),
            key: key.into(),
            decisions: answers.len(),
            as_of,
            digest,
        };
        if let Ok(token) = serde_json::to_string(&version) {
            options.push((token, name(&version)));
        }
    }
    if !options.iter().any(|(id, _)| id == saved) {
        let label = serde_json::from_str::<Version>(saved)
            .map(|v| format!("已选历史版 · {}", name(&v)))
            .unwrap_or_else(|_| "旧版本标识无效，请重新选择".into());
        options.push((saved.into(), label))
    }
    options
}

pub(crate) fn bind(m: &Value, token: &str) -> Result<Frame> {
    let v: Version =
        serde_json::from_str(token).context("请先在复核队列核定分类任务，再选择核定版本")?;
    ensure!(m["id"] == v.project, "核定版本不属于当前项目，请重新核对");
    ensure!(
        rows(&m["run_history"]).iter().any(|r| r["run_id"] == v.run
            && matches!(field(r, "status"), "completed" | "partial")
            && rows(&r["artifacts"])
                .iter()
                .any(|a| a["kind"] == "table" && a["result_key"] == v.key)),
        "原分类结果不可用，无法验证核定范围"
    );
    let end = OffsetDateTime::parse(&v.as_of, &Rfc3339)?;
    let mut records = BTreeMap::new();
    for t in rows(&m["review_tasks"]) {
        let target = &t["target_ref"];
        if target["run_id"] != v.run || target["result_key"] != v.key || !eligible(t, &v.project) {
            continue;
        }
        let at = rows(&t["prior_resolutions"])
            .iter()
            .chain([&t["resolution"]])
            .rfind(|answer| stamp(answer).is_some_and(|s| s <= end));
        if let Some(answer) = at {
            ensure!(
                records
                    .insert(field(t, "review_id"), agreed(t, answer)?)
                    .is_none(),
                "核定任务编号重复"
            );
        }
    }
    let values = records.into_values().collect::<Vec<_>>();
    ensure!(
        !values.is_empty() && values.len() == v.decisions && digest(&values)? == v.digest,
        "核定版本缺少任务或内容已改变，请回到复核队列检查"
    );
    let mut f = Frame::from_rows(values)?;
    f.audit = serde_json::to_value(v)?;
    Ok(f)
}
