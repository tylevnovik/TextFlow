//! Review facts are derived from the exact archived table, never client-provided
//! predictions, current documents, row ordinals, or the first preview page.
use super::{store, tasks};
use crate::{
    model::{field, rows},
    native::Task,
    repository::ProjectSource,
    semantic,
};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use rusqlite::Connection;
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{BufReader, Read, Write},
};
use textflow_compute::result_base;
mod evidence;
#[cfg(test)]
mod tests;

// Keep the decompressed data plane out of project.json and use bounded
// workspace for the archive, even if a run has many more than 50 documents.
fn scan(reader: impl Read, mut visit: impl FnMut(Value) -> Result<()>) -> Result<usize> {
    struct Scan<'a>(&'a mut dyn FnMut(Value) -> Result<()>);
    impl<'de> Visitor<'de> for Scan<'_> {
        type Value = usize;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("JSON 数组")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<usize, A::Error> {
            let mut n = 0;
            while let Some(row) = seq.next_element::<Value>()? {
                (self.0)(row).map_err(A::Error::custom)?;
                n += 1;
            }
            Ok(n)
        }
    }
    let mut decoder = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let n = (&mut decoder).deserialize_seq(Scan(&mut visit))?;
    decoder.end()?;
    Ok(n)
}

#[derive(Clone, Copy)]
struct Target<'a> {
    run: &'a str,
    key: &'a str,
    kind: &'a str,
    column: &'static str,
    doc: &'a str,
}
impl<'a> Target<'a> {
    fn parse(v: &'a Value) -> Result<Self> {
        let run = field(v, "run_id");
        let key = field(v, "result_key");
        let kind = result_base(key);
        let column = semantic::classification_column(kind)
            .context("请在立场、情感或零样本分类结果中复核")?;
        ensure!(!run.is_empty(), "请指定运行记录");
        Ok(Self {
            run,
            key,
            kind,
            column,
            doc: field(v, "doc_id"),
        })
    }
    fn matches(self, task: &Value) -> bool {
        let t = &task["target_ref"];
        task["review_type"] == self.kind && t["result_key"] == self.key && t["run_id"] == self.run
    }
    fn reference(self, doc: &str) -> Value {
        json!({"run_id":self.run,"result_key":self.key,"doc_id":doc})
    }
    fn scan(
        self,
        db: &Connection,
        m: &Value,
        mut f: impl FnMut(Value) -> Result<()>,
    ) -> Result<usize> {
        let run = rows(&m["run_history"])
            .iter()
            .find(|r| r["run_id"] == self.run && r["status"] == "completed")
            .context("找不到已完成的原运行，请重新载入项目")?;
        let artifact = rows(&run["artifacts"])
            .iter()
            .find(|a| a["kind"] == "table" && a["result_key"] == self.key)
            .context("本次运行未保存该分类表")?;
        let (count,bytes):(i64,Vec<u8>)=db.query_row(
            "SELECT row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1 AND run_id=?2 AND kind='table'",
            [field(artifact,"artifact_id"),self.run],|r| Ok((r.get(0)?,r.get(1)?))
        ).context("未找到原分类结果归档")?;
        let mut ids = HashSet::new();
        let n = scan(GzDecoder::new(bytes.as_slice()), |row| {
            let id = field(&row, "doc_id");
            ensure!(
                !id.is_empty() && ids.insert(id.to_owned()),
                "原分类表包含空编号或重复文档，请检查归档"
            );
            f(row)
        })?;
        ensure!(usize::try_from(count)? == n, "归档结果数量不符，请检查项目");
        Ok(n)
    }
}

struct Prediction {
    scores: Vec<(String, f32)>,
    top: usize,
    margin: f32,
    pending: bool,
}
impl Prediction {
    // 0.4.4 saved three separate probabilities or a JSON string of label
    // pairs, but did not save the pre-threshold label, margin or evidence.
    fn read(t: Target<'_>, row: &Value) -> Result<Self> {
        let score = |name: &str, key: &str| -> Result<_> {
            Ok((
                name.to_owned(),
                row[key].as_f64().context("原分类分数缺失")? as f32,
            ))
        };
        let scores: Vec<(String, f32)> = match t.column {
            "stance" => vec![
                score("支持", "entailment")?,
                score("未表明", "neutral")?,
                score("反对", "contradiction")?,
            ],
            "sentiment" => vec![
                score("正向", "positive_score")?,
                score("负向", "negative_score")?,
            ],
            _ => {
                serde_json::from_str(field(row, "label_scores")).context("无法读取分类候选分数")?
            }
        };
        ensure!(
            (2..=32).contains(&scores.len())
                && scores.iter().all(|(name, value)| !name.is_empty()
                    && value.is_finite()
                    && (0.0..=1.0001).contains(value)),
            "分类结果分数异常"
        );
        let values = scores.iter().map(|(_, score)| *score).collect::<Vec<_>>();
        let top = (1..scores.len()).fold(0, |i, j| if values[j] > values[i] { j } else { i });
        let margin = semantic::score_margin(&values);
        let label = field(row, t.column);
        let pending = row.get("withheld_reason").map_or(
            label == "待确认" && !scores.iter().any(|(name, _)| name == label),
            |_| !field(row, "withheld_reason").is_empty(),
        );
        ensure!(
            (pending && label == "待确认")
                || (!pending && scores.iter().any(|(name, _)| name == label)),
            "归档预测标签无效"
        );
        Ok(Self {
            scores,
            top,
            margin,
            pending,
        })
    }
    fn score(&self) -> f32 {
        self.scores[self.top].1
    }
    fn best(&self) -> &str {
        &self.scores[self.top].0
    }
    fn summary(&self, t: Target<'_>, row: &Value) -> Value {
        json!({"doc_id":row["doc_id"],"claim":row["claim"],"model_label":self.best(),
            "decision":row[t.column],"model_score":self.score(),"score_margin":self.margin,
            "input_note":row["input_note"],"withheld_reason":row["withheld_reason"],
            "choices":self.scores.iter().map(|(label,_)|label).collect::<Vec<_>>()})
    }
}

fn threshold(p: &Value, name: &str, default: f32) -> Result<f32> {
    let val = if let Some(v) = p.get(name) {
        v.as_f64().context("请输入数字阈值")?
    } else {
        f64::from(default)
    };
    ensure!((0.0..=1.0).contains(&val), "得分和分差阈值应在 0 至 1 之间");
    Ok(val as f32)
}

/// A repeatable high-score sample. Sorting the stable document identifiers
/// by their digest avoids always auditing the first import batch.
fn select<R>(
    db: &Connection,
    m: &Value,
    t: Target<'_>,
    p: &Value,
    item: impl Fn(&Prediction, &Value) -> R,
) -> Result<(Vec<R>, Value)> {
    let method = field(p, "selection");
    ensure!(
        matches!(method, "single" | "pending" | "preview" | "sample"),
        "请选择单条、待确认、试阈值或高分抽查"
    );
    let min = threshold(
        p,
        "min_confidence",
        if method == "sample" { 0.8 } else { 0. },
    )?;
    let margin = threshold(p, "min_margin", 0.)?;
    let mut selected = vec![];
    let mut sample = BTreeMap::new();
    let limit = p
        .get("sample_size")
        .map_or(Some(5), Value::as_u64)
        .context("请填写抽查篇数")?;
    ensure!((1..=1000).contains(&limit), "请抽查 1 至 1000 篇");
    let mut distribution = BTreeMap::<String, usize>::new();
    let mut pending = 0;
    let mut eligible = 0;
    let mut changed = 0;
    let count = t.scan(db, m, |row| {
        if method == "single" && row["doc_id"] != t.doc {
            return Ok(());
        }
        let prediction = Prediction::read(t, &row)?;
        if method == "preview" && (min > 0. || margin > 0.) {
            ensure!(
                prediction
                    .scores
                    .iter()
                    .all(|(name, _)| name.trim() != "待确认"),
                "本次候选类别已占用「待确认」。请更换该类别名称后重新运行，再试阈值。"
            );
        }
        pending += usize::from(prediction.pending);
        let hypothetical =
            !semantic::withheld_reason(prediction.score(), prediction.margin, min, margin)
                .is_empty();
        changed += usize::from(prediction.pending != hypothetical);
        let label = if hypothetical {
            "待确认"
        } else {
            prediction.best()
        };
        *distribution.entry(label.to_owned()).or_default() += 1;
        let choose = match method {
            "pending" => prediction.pending,
            "preview" => hypothetical,
            "sample" => !prediction.pending && prediction.score() >= min,
            _ => true,
        };
        if choose {
            eligible += 1;
            let summary = item(&prediction, &row);
            if method == "sample" {
                sample.insert(semantic::input_digest(field(&row, "doc_id")), summary);
                if sample.len() as u64 > limit {
                    sample.pop_last();
                }
            } else {
                selected.push(summary);
            }
        }
        Ok(())
    })?;
    selected.extend(sample.into_values());
    ensure!(
        method != "single" || selected.len() == 1,
        "该文档不在原分类表中"
    );
    let receipt = json!({"count":count,"pending":pending,"selected":selected.len(),"eligible":eligible,
        "changed":changed,"distribution":distribution,"min_confidence":min,"min_margin":margin});
    Ok((selected, receipt))
}

pub(in crate::native) fn inspect(src: &ProjectSource, p: &Value) -> Result<Value> {
    let m = crate::repository::file(&store::child(src.root(), "project.json")?)?;
    ensure!(
        src.matches(field(&m, "id")),
        "当前项目已发生变化，请重新载入"
    );
    let t = Target::parse(&p["target_ref"])?;
    if p["classification_view"] == "detail" {
        let mut result = evidence::read(src, &m, t)?;
        result["review_requested"] = json!(p["review_requested"] == true);
        return Ok(result);
    }
    ensure!(
        p["classification_view"] == "preview"
            && matches!(field(p, "selection"), "sample" | "preview" | "pending"),
        "请选择阈值预览或批量送审"
    );
    // Preview only needs identifiers. Do not retain every label set and
    // prediction twice while reading a large archived result.
    let (chosen, mut summary) = select(&src.db()?, &m, t, p, |_, row| {
        field(row, "doc_id").to_owned()
    })?;
    let queued = rows(&m["review_tasks"])
        .iter()
        .filter(|task| t.matches(task))
        .map(|task| field(&task["target_ref"], "doc_id"))
        .collect::<HashSet<_>>();
    summary["queued"] = json!(
        chosen
            .iter()
            .filter(|id| queued.contains(id.as_str()))
            .count()
    );
    summary["examples"] = json!(&chosen[..chosen.len().min(5)]);
    Ok(json!({"classification_view":"preview","summary":summary,"request":p}))
}

pub(in crate::native) fn enqueue(db: &Connection, m: &mut Value, p: &Value) -> Result<Value> {
    let t = Target::parse(&p["target_ref"])?;
    ensure!(p["review_type"] == t.kind, "复核类型与原表不符");
    let method = field(p, "selection");
    let direct = p.get("resolution").is_some();
    ensure!(!direct || method == "single", "请逐条给出人工核定和理由");
    let (chosen, summary) = select(db, m, t, p, |pred, row| pred.summary(t, row))?;
    let existing = rows(&m["review_tasks"])
        .iter()
        .filter(|task| t.matches(task))
        .map(|task| {
            (
                field(&task["target_ref"], "doc_id").to_owned(),
                field(task, "review_id").to_owned(),
            )
        })
        .collect::<HashMap<_, _>>();
    let now = store::now()?;
    let mut id = String::new();
    let mut added = 0;
    let total = chosen.len();
    for mut payload in chosen {
        let doc = field(&payload, "doc_id").to_owned();
        if let Some(previous) = existing.get(&doc) {
            id.clone_from(previous);
            continue;
        }
        id = store::id("review");
        let target = t.reference(&doc);
        payload["selection"] = json!(method);
        if matches!(method, "sample" | "preview") {
            payload["preview_min_confidence"] = summary["min_confidence"].clone();
            payload["preview_min_margin"] = summary["min_margin"].clone();
        }
        let title = format!(
            "{} · {} · {}",
            semantic::title(t.kind).unwrap_or_default(),
            doc,
            field(&payload, "decision")
        );
        let task = json!({"review_id":id,"project_id":m["id"],"review_type":t.kind,"status":"open",
            "target_ref":target,"title":title,"payload":payload,"description":field(&payload,"withheld_reason"),
            "created_at":now,"updated_at":now});
        tasks(m)?.push(task);
        added += 1;
    }
    if direct {
        let mut result =
            super::resolve(db, m, &json!({"review_id":id,"resolution":p["resolution"]}))?;
        result["direct_review"] = json!(true);
        return Ok(result);
    }
    Ok(
        json!({"classification_queue":true,"review_id":id,"added":added,"selected":total,"duplicates":total-added}),
    )
}

pub(super) fn validate_resolution(task: &Value, resolution: &Value) -> Result<Vec<String>> {
    let label = field(resolution, "human_label").trim();
    let reason = field(resolution, "reason").trim();
    ensure!(
        !label.is_empty()
            && (matches!(label, "无关" | "存疑")
                || rows(&task["payload"]["choices"]).iter().any(|s| s == label)),
        "请选择原表候选结论、无关或存疑"
    );
    ensure!(
        !reason.is_empty() && reason.chars().count() <= 2000,
        "请填写 1 至 2000 字的核定理由"
    );
    let t = Target::parse(&task["target_ref"])?;
    ensure!(
        t.kind == field(task, "review_type") && !t.doc.is_empty(),
        "原复核任务缺少定位信息"
    );
    Ok(vec![format!(
        "review:{}:{}:{}={label}",
        t.run, t.key, t.doc
    )])
}

pub(in crate::native) fn export(
    src: &ProjectSource,
    m: &Value,
    p: &Value,
    task: &mut Task<'_>,
) -> Result<Value> {
    let t = Target::parse(&p["target_ref"])?;
    let selected = rows(&m["review_tasks"])
        .iter()
        .filter(|r| t.matches(r))
        .map(|r| (field(&r["target_ref"], "doc_id"), r))
        .collect::<HashMap<_, _>>();
    let dest = store::directory(src.root(), "exports")?.join(store::id("人工复核"));
    let name = "人工复核.csv";
    let mut n = 0usize;
    textflow_files::publish(&dest, |stage| {
        let mut file = File::create_new(stage.join(name))?;
        file.write_all(&[0xef, 0xbb, 0xbf])?;
        let mut csv = csv::Writer::from_writer(file);
        csv.write_record([
            "run_id",
            "result_key",
            "doc_id",
            "title",
            "claim",
            "input_note",
            "model_label",
            "model_score",
            "score_margin",
            "model_decision",
            "withheld_reason",
            "label_scores",
            "review_id",
            "review_status",
            "human_label",
            "review_reason",
            "reviewed_at",
            "prior_resolutions",
        ])?;
        t.scan(&src.db()?, m, |row| {
            if n.is_multiple_of(512) {
                task.control.check()?;
            }
            let prediction = Prediction::read(t, &row)?;
            let doc = field(&row, "doc_id");
            let q = selected.get(doc).copied().unwrap_or(&Value::Null);
            let answer = &q["resolution"];
            let status = if q.is_null() {
                "未送审"
            } else if answer["decision"] == "reject" {
                "未采纳"
            } else if q["status"] == "resolved" {
                "已核定"
            } else {
                "待复核"
            };
            let prior = if q["prior_resolutions"].is_array() {
                q["prior_resolutions"].to_string()
            } else {
                String::new()
            };
            let score = prediction.score().to_string();
            let margin = prediction.margin.to_string();
            let scores = serde_json::to_string(&prediction.scores)?;
            for value in [
                t.run,
                t.key,
                doc,
                field(&row, "title"),
                field(&row, "claim"),
                field(&row, "input_note"),
                prediction.best(),
                &score,
                &margin,
                field(&row, t.column),
                field(&row, "withheld_reason"),
                &scores,
                field(q, "review_id"),
                status,
                field(answer, "human_label"),
                field(answer, "reason"),
                field(answer, "resolved_at"),
                &prior,
            ] {
                csv.write_field(textflow_files::spreadsheet_text(value).as_bytes())?;
            }
            csv.write_record(None::<&[u8]>)?;
            n += 1;
            Ok(())
        })?;
        csv.flush()?;
        task.commit("核对人工复核记录", "保存人工复核 CSV")
    })?;
    Ok(
        json!({"review_export":true,"export_dir":dest,"rows":n,"files":[{"path":dest.join(name),"format":"csv"}]}),
    )
}
