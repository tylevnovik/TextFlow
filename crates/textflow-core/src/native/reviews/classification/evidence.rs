//! Resolve the input from the original run, never the current corpus. Windows
//! carry byte ranges; show one-based Unicode character positions to readers.
use super::*;
use semantic::{ClassificationSource, WindowEvidence};

fn windows(
    text: &str,
    row: &Value,
    prediction: &Prediction,
    zero_shot: bool,
) -> Result<Vec<Value>> {
    let Some(saved) = row["window_evidence"].as_str() else {
        return Ok(vec![]);
    };
    let details: Vec<WindowEvidence> =
        serde_json::from_str(saved).context("无法读取本次分窗分数")?;
    ensure!(
        !details.is_empty() && row["windows"].as_u64() == Some(details.len() as u64),
        "原记录与分窗数量不符"
    );
    let mut out = Vec::with_capacity(details.len());
    let mut byte = 0;
    let mut chars = 0;
    let mut total = 0;
    for e in details {
        let gap = text.get(byte..e.start_byte).context("原窗口位置顺序异常")?;
        let part = text
            .get(e.start_byte..e.end_byte)
            .context("原文窗口位置异常")?;
        ensure!(
            gap.trim().is_empty() && e.chars > 0 && e.chars == part.chars().count(),
            "原窗口范围与输入不一致"
        );
        ensure!(
            e.scores.len() == prediction.scores.len() && e.scores.iter().all(|n| n.is_finite()),
            "原窗口分数缺失"
        );
        chars += gap.chars().count();
        let scores = e.probabilities(zero_shot);
        let top = (1..scores.len()).fold(0, |i, j| if scores[j] > scores[i] { j } else { i });
        let mut entry = json!({"first":chars+1,"last":chars+e.chars,"chars":e.chars,"text":part,
            "scores":scores,"label":prediction.scores[top].0,"top_score":scores[top]});
        if zero_shot {
            entry["logits"] = json!(e.scores);
        }
        out.push(entry);
        byte = e.end_byte;
        chars += e.chars;
        total += e.chars;
    }
    ensure!(
        text[byte..].trim().is_empty(),
        "分窗没有覆盖输入末尾，请检查归档"
    );
    for window in &mut out {
        let n = window["chars"].as_u64().unwrap_or_default();
        window["weight"] = json!(n as f64 / total as f64);
    }
    Ok(out)
}

pub(super) fn read(src: &ProjectSource, m: &Value, t: Target<'_>) -> Result<Value> {
    ensure!(!t.doc.is_empty(), "请选中一篇文档");
    let mut row = Value::Null;
    t.scan(&src.db()?, m, |r| {
        if r["doc_id"] == t.doc {
            row = r;
        }
        Ok(())
    })?;
    ensure!(!row.is_null(), "本次归档表中没有该文档");
    let prediction = Prediction::read(t, &row)?;
    let dir = store::child(&store::child(src.root(), "runs")?, t.run)?;
    let file = File::open(store::child(&dir, "corpus_snapshot.json")?)
        .context("找不到该次运行的原文快照。为避免错配，未使用当前语料。")?;
    let mut raw = Value::Null;
    scan(file, |mut doc| {
        if doc["doc_id"] == t.doc {
            ensure!(raw.is_null(), "原文快照中有重复编号");
            raw = doc["raw_text"].take();
        }
        Ok(())
    })?;
    let original = raw.as_str().context("原文快照中没有这篇文档的正文")?;
    let title = field(&row, "title");
    let source: ClassificationSource = row
        .get("input_source")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    let input = source.input(title, original);
    if let Some(fingerprint) = row["input_digest"].as_str() {
        ensure!(
            semantic::input_digest(input) == fingerprint,
            "原文快照和当时送入模型的文本不一致。请先检查项目备份。"
        );
    }
    let details = windows(input, &row, &prediction, t.kind == "semantic_zero_shot")?;
    let task = rows(&m["review_tasks"])
        .iter()
        .find(|q| t.matches(q) && q["target_ref"]["doc_id"] == t.doc);
    let mut output = json!({"classification_view":"detail","target_ref":t.reference(t.doc),"review_type":t.kind,
        "summary":prediction.summary(t,&row),"task":task,"scores":prediction.scores,
        "classification_unit":row["classification_unit"], "min_confidence":row["min_confidence"],"min_margin":row["min_margin"],
        "input_note":source.description(title,original),"title":title,"input_differs":input!=original,"input_chars":input.chars().count()});
    if t.kind == "semantic_stance" && details.len() > 1 {
        let mut peaks = Vec::new();
        let mut notes = Vec::new();
        for (index, label) in [(0, "支持"), (2, "反对")] {
            let score = |e: &Value| e["scores"][index].as_f64().unwrap_or_default();
            if let Some((i, e)) = details
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| score(a).total_cmp(&score(b)))
            {
                peaks.push(i);
                notes.push(format!(
                    "「{label}」最高分在第 {} 窗，得分 {:.4}",
                    i + 1,
                    score(e)
                ));
            }
        }
        output["peaks"] = json!(peaks);
        output["peak_note"] = json!(format!(
            "{}。这些是相对高分的线索，仍需核对原句。",
            notes.join("。")
        ));
    }
    output["windows"] = Value::Array(details);
    output["raw_text"] = raw;
    Ok(output)
}

#[test]
fn evidence_uses_utf8_boundaries_and_checks_complete_input() -> Result<()> {
    let text = "甲🤔。\n  最后！";
    let part = "甲🤔。";
    let mut row = json!({"windows":2});
    let data = vec![
        WindowEvidence {
            start_byte: 0,
            end_byte: part.len(),
            chars: 3,
            scores: vec![0.4, 0.6],
        },
        WindowEvidence {
            start_byte: part.len() + 3,
            end_byte: text.len(),
            chars: 3,
            scores: vec![0.9, 0.1],
        },
    ];
    row["window_evidence"] = serde_json::to_string(&data)?.into();
    let prediction = Prediction {
        scores: vec![("好".into(), 0.65), ("差".into(), 0.35)],
        top: 0,
        margin: 0.3,
        pending: false,
    };
    let found = windows(text, &row, &prediction, false)?;
    assert_eq!(found[1]["text"], "最后！");
    assert_eq!(found[1]["first"], 7);
    assert_eq!(found[1]["last"], 9);
    assert_eq!(found[1]["weight"], 0.5);
    assert!(windows(&format!("{text}X"), &row, &prediction, false).is_err());
    assert!(windows(&text[3..], &row, &prediction, false).is_err());
    assert!(windows(text, &json!({}), &prediction, false)?.is_empty());
    Ok(())
}
