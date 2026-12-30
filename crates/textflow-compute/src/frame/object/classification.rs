//! A row is an object. Scoring, abstention, human adjudication and testing
//! are distinct operations. Changing decision policy never calls a model.
use super::{Frame, Operation, RunControl};
use crate::frame::{Origin, check_step, list, missing, names, number, scalar, text};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use textflow_language::{ClassScores, withheld_reason};
mod evaluate;

pub(super) const SCORES: &[&str] = &[
    "doc_id",
    "title",
    "task",
    "model_id",
    "claim",
    "input_digest",
    "score_id",
    "model_label",
    "model_score",
    "score_margin",
    "probabilities",
    "original_decision",
    "original_pending",
];
pub(super) const DECISIONS: &[&str] = &[
    "doc_id",
    "title",
    "task",
    "model_id",
    "claim",
    "input_digest",
    "score_id",
    "model_label",
    "model_score",
    "score_margin",
    "probabilities",
    "original_decision",
    "original_pending",
    "min_confidence",
    "min_margin",
    "machine_decision",
    "withheld_reason",
    "decision",
    "pending",
    "decision_source",
    "human_label",
    "review_id",
    "review_run",
    "review_time",
    "review_reason",
];
pub(super) const CELLS: &[&str] = &[
    "actual",
    "predicted",
    "count",
    "support",
    "predicted_count",
    "row_share",
    "precision",
    "recall",
    "f1",
    "coverage",
    "accuracy",
    "accuracy_decided",
    "evaluated",
];
pub(super) const CURVE: &[&str] = &[
    "positive_label",
    "threshold",
    "tp",
    "fp",
    "tn",
    "fn",
    "fpr",
    "tpr",
    "precision",
    "recall",
    "added",
    "roc_auc",
    "average_precision",
    "positives",
    "negatives",
];

fn setting(c: &Value, key: &str) -> Result<f32> {
    Ok(number(&c[key])
        .filter(|v| (0.0..=1.0).contains(v))
        .context("最低分数和分差都应在 0 至 1 之间")? as f32)
}
fn native_column(t: &Frame, c: &Value) -> Result<&'static str> {
    let options = ["stance", "sentiment", "label"];
    let mut matched = options
        .into_iter()
        .filter(|k| t.columns.iter().any(|v| v == k));
    let k = match text(c, "score_source") {
        "native" => {
            let name = matched
                .next()
                .context("原表没有立场、情感或零样本分类列。外表可改为按类别指定概率列。")?;
            ensure!(
                matched.next().is_none(),
                "同一张表有多种分类结果，请明确选择任务"
            );
            name
        }
        name => options
            .into_iter()
            .find(|k| *k == name)
            .context("请选择分类分数来源")?,
    };
    t.require("doc_id")?;
    t.require(k)?;
    let fields: &[&str] = match k {
        "stance" => &["claim", "entailment", "neutral", "contradiction"],
        "sentiment" => &["positive_score", "negative_score"],
        _ => &["label_scores"],
    };
    for name in fields {
        t.require(name)?
    }
    Ok(k)
}

pub(super) fn check(op: &Operation, c: &Value, t: &Frame, right: Option<&Frame>) -> Result<()> {
    match op.kind {
        "class_scores" if text(c, "score_source") == "columns" => {
            let id = text(c, "id_field");
            t.require(id)?;
            let cols = list(c, "score_columns");
            names(t, &cols)?;
            ensure!(
                (2..=32).contains(&cols.len()) && !cols.iter().any(|name| name == id),
                "请指定 2 至 32 个类别概率列，对象编号单独选择"
            );
            ensure!(
                !text(c, "task_name").is_empty(),
                "请说明这些类别回答什么问题"
            );
        }
        "class_scores" => {
            native_column(t, c)?;
        }
        "class_decision" => {
            setting(c, "min_confidence")?;
            setting(c, "min_margin")?;
        }
        "apply_review" => {
            ensure!(
                !text(c, "review_set").is_empty(),
                "请选择本项目已核定的任务快照"
            );
            ensure!(
                matches!(text(c, "review_policy"), "require" | "keep" | "only"),
                "请选择未核定对象的处理方式"
            );
        }
        "class_evaluation" | "class_curve" => {
            let right = right.context("请将独立真值表接到右侧输入")?;
            let id = text(c, "truth_id");
            let label = text(c, "truth_field");
            right.require(id)?;
            right.require(label)?;
            ensure!(label != id, "对象编号和真实标签不能使用同一列");
            ensure!(
                c["independent_truth"] == true,
                "请确认真值来自独立标注，不能把本次预测或核定本身当作答案"
            );
            ensure!(
                matches!(text(c, "alignment"), "exact" | "intersection"),
                "请选择对象匹配范围"
            );
            if op.kind == "class_curve" {
                ensure!(
                    !text(c, "positive_label").is_empty(),
                    "绘制 ROC 和 PR 前请指定正类的完整名称"
                );
            }
        }
        _ => bail!("未知分类步骤"),
    }
    Ok(())
}
fn required(v: &Value) -> Result<String> {
    ensure!(!missing(v), "对象编号或标签不可为空");
    let raw = scalar(v)?;
    ensure!(
        raw.len() <= 1024 && raw == raw.trim(),
        "编号和标签须已去除首尾空白且不超过 1024 字节"
    );
    Ok(raw)
}
fn probabilities(row: &Value) -> Result<ClassScores> {
    ClassScores::probabilities(serde_json::from_str(
        row["probabilities"].as_str().context("缺少概率向量")?,
    )?)
}

fn scores(op: &Operation, c: &Value, left: &Frame, control: &RunControl) -> Result<Frame> {
    let external = text(c, "score_source") == "columns";
    let col = if external {
        "columns"
    } else {
        native_column(left, c)?
    };
    let id = if external {
        text(c, "id_field")
    } else {
        "doc_id"
    };
    let cols = list(c, "score_columns");
    let task = if external { text(c, "task_name") } else { col };
    let mut ids = BTreeSet::new();
    let mut space = None;
    let mut out = Frame::new(op.labels(), vec![])?;
    for (i, r) in left.rows.iter().enumerate() {
        check_step(control, i)?;
        let doc = required(&r[id]).with_context(|| format!("第 {} 行编号有误", i + 1))?;
        ensure!(
            ids.insert(doc.clone()),
            "对象「{doc}」不唯一，请先选定一份任务和输入单元"
        );
        let pred = if external {
            let pairs = cols
                .iter()
                .map(|key| {
                    let v = number(&r[key])
                        .with_context(|| format!("「{doc}」的「{key}」不是有效概率"))?;
                    ensure!(
                        (0.0..=1.0).contains(&v),
                        "「{doc}」的「{key}」不在 0 至 1 内"
                    );
                    Ok((key.clone(), v as f32))
                })
                .collect::<Result<_>>()?;
            ClassScores::probabilities(pairs)
        } else {
            ClassScores::original(col, r)
        }
        .with_context(|| format!("无法读取「{doc}」的分类结果"))?;
        let labels = pred.scores.iter().map(|v| v.0.as_str()).collect::<Vec<_>>();
        let claim = if col == "stance" {
            r["claim"].clone()
        } else {
            Value::Null
        };
        let model = if external {
            Value::Null
        } else {
            r["model_id"].clone()
        };
        let definition = json!([task, model, claim, labels]);
        ensure!(
            space.get_or_insert_with(|| definition.clone()) == &definition,
            "不同任务、模型或类别顺序不能混用，请先分开处理"
        );
        let score_id = if external {
            pred.identity(task, &json!({"doc_id":doc,"input_source":"external"}))
        } else {
            pred.identity(col, r)
        };
        let row = json!({"doc_id":doc,"title":r["title"],"task":task,"model_id":model,"claim":claim,
            "input_digest":if external{Value::Null}else{r["input_digest"].clone()},"score_id":score_id,
            "model_label":pred.best(),"model_score":pred.score(),"score_margin":pred.margin,"probabilities":serde_json::to_string(&pred.scores)?,
            "original_decision":if external{Value::Null}else{r[col].clone()},"original_pending":!external && pred.pending
        });
        out.push(row, vec![Origin(0, i)])?;
    }
    ensure!(!ids.is_empty(), "分类表没有可用对象");
    out.audit = json!({"task":task,"source":col,"definition":space,"inference_calls":0,"tie_policy":"first_in_label_order"});
    Ok(out)
}
fn decide(op: &Operation, c: &Value, left: &Frame, control: &RunControl) -> Result<Frame> {
    let min = setting(c, "min_confidence")?;
    let margin = setting(c, "min_margin")?;
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut held = 0usize;
    let mut changes = 0usize;
    for (i, r) in left.rows.iter().enumerate() {
        check_step(control, i)?;
        let p = probabilities(r)?;
        let reason = withheld_reason(p.score(), p.margin, min, margin);
        let pending = !reason.is_empty();
        held += usize::from(pending);
        let label = if pending { "待确认" } else { p.best() };
        changes += usize::from(
            !r["original_decision"].is_null()
                && (r["original_pending"] != pending || r["original_decision"] != label),
        );
        let mut decision = r.clone();
        let m = decision.as_object_mut().context("分数行结构异常")?;
        m.extend(serde_json::from_value::<serde_json::Map<_,_>>(json!({"decision":label,"pending":pending,
            "machine_decision":label,"min_confidence":min,"min_margin":margin,"withheld_reason":reason,
            "decision_source":"threshold","review_id":null,"review_run":null,"review_time":null,"human_label":null,"review_reason":null
        }))?);
        out.push(decision, vec![Origin(0, i)])?;
    }
    out.audit = json!({"min_confidence":min,"min_margin":margin,"withheld":held,"changed":changes,"inference_calls":0});
    Ok(out)
}
fn apply_review(
    op: &Operation,
    c: &Value,
    left: &Frame,
    reviews: &Frame,
    control: &RunControl,
) -> Result<Frame> {
    let policy = text(c, "review_policy");
    let mut lookup = BTreeMap::new();
    for r in &reviews.rows {
        let doc = required(&r["doc_id"])?;
        ensure!(
            lookup.insert(doc.clone(), r).is_none(),
            "同一对象「{doc}」有多个复核结论，请选择同一次运行"
        );
    }
    ensure!(!lookup.is_empty(), "没有已核定的任务");
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut matched = 0usize;
    let mut unreviewed = 0usize;
    for (i, r) in left.rows.iter().enumerate() {
        check_step(control, i)?;
        ensure!(
            r["decision_source"] == "threshold",
            "请直接连接阈值判定，避免叠加两批核定"
        );
        let mut row = r.clone();
        let doc = required(&r["doc_id"])?;
        if let Some(v) = lookup.remove(&doc) {
            ensure!(
                r["input_digest"].as_str().is_some_and(|s| !s.is_empty())
                    && r["score_id"].is_string()
                    && r["score_id"] == v["score_id"]
                    && r["input_digest"] == v["input_digest"],
                "「{doc}」的任务、输入、模型或分数已经不同，请重新核定"
            );
            ensure!(
                v["review_id"].is_string()
                    && v["review_time"].is_string()
                    && v["human_label"].is_string(),
                "复核快照不完整"
            );
            for key in [
                "review_id",
                "review_run",
                "review_time",
                "human_label",
                "review_reason",
            ] {
                row[key] = v[key].clone()
            }
            row["decision_source"] = "human".into();
            row["decision"] = v["human_label"].clone();
            row["pending"] = json!(v["human_label"] == "存疑");
            matched += 1;
        } else {
            unreviewed += 1;
            match policy {
                "require" => bail!("「{doc}」尚未核定，未放行此分支"),
                "only" => continue,
                _ => {}
            }
        }
        out.push(row, vec![Origin(0, i)])?;
    }
    ensure!(matched > 0, "这批核定与输入没有共同对象，请核对来源");
    out.audit = json!({"snapshot":reviews.audit,"matched":matched,"unreviewed":unreviewed,"not_in_input":lookup.len(),
      "policy":policy,"excluded_count":if policy=="only"{unreviewed}else{0},"inference_calls":0});
    Ok(out)
}

pub(super) fn run(
    op: &Operation,
    c: &Value,
    left: &Frame,
    right: Option<&Frame>,
    control: &RunControl,
) -> Result<Frame> {
    match op.kind {
        "class_scores" => scores(op, c, left, control),
        "class_decision" => decide(op, c, left, control),
        "apply_review" => apply_review(
            op,
            c,
            left,
            right.context("请先选择复核队列中已核定的任务快照")?,
            control,
        ),
        _ => evaluate::compare(op, c, left, right.context("缺少独立真值表")?, control),
    }
}

#[cfg(test)]
mod tests;
