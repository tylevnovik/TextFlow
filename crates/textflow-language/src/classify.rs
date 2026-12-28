//! Classification and extraction are separate from dense retrieval. Each
//! operator uses its own trained model, not thresholds on an embedding score.
use crate::{Batches, Document, Input, Plan, Progress, segments};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use textflow_models::{Model, model};
use textflow_semantic::Output;

fn softmax(scores: &[f32]) -> Vec<f32> {
    let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let values: Vec<_> = scores.iter().map(|x| (*x - max).exp()).collect();
    let total = values.iter().sum::<f32>();
    values.iter().map(|x| x / total).collect()
}
fn best(scores: &[f32]) -> usize {
    (1..scores.len()).fold(0, |i, j| if scores[j] > scores[i] { j } else { i })
}
fn label(spec: &Model, name: &str) -> Result<usize> {
    spec.labels
        .iter()
        .position(|s| s == name)
        .with_context(|| format!("模型 {} 缺少标签 {name}", spec.id))
}

#[derive(Clone, Copy)]
enum Action<'a> {
    Sentiment,
    Ner,
    Labels(&'a [String]),
    Stance(&'a str),
}

pub(super) fn run(
    plan: &Plan,
    records: &[Document<'_>],
    session: &mut Batches<'_>,
    out: &mut Output,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let mut tasks = vec![];
    if plan.sentiment {
        tasks.push((
            "semantic_sentiment",
            "chinese-sentiment-bert",
            Action::Sentiment,
            plan.sentiment_min_confidence,
        ));
    }
    if plan.ner {
        tasks.push((
            "semantic_ner",
            "chinese-ner",
            Action::Ner,
            plan.ner_min_confidence,
        ));
    }
    if !plan.labels.is_empty() {
        tasks.push((
            "semantic_zero_shot",
            "minilm-xnli",
            Action::Labels(&plan.labels),
            plan.zero_shot_min_confidence,
        ));
    }
    if !plan.stance.is_empty() {
        tasks.push((
            "semantic_stance",
            "minilm-xnli",
            Action::Stance(&plan.stance),
            plan.stance_min_confidence,
        ));
    }
    let n = tasks.len().max(1) as f32;
    let budget = textflow_semantic::Budget::new()?;
    let skipped = records.iter().filter(|r| r.text.trim().is_empty()).count();
    ensure!(
        skipped < records.len(),
        "情感、实体与分类分析需要原始正文，请检查 raw_text 字段"
    );
    for (i, (key, id, action, min_confidence)) in tasks.into_iter().enumerate() {
        let spec = model(id)?;
        let mut table = Vec::new();
        let mut low_confidence = 0usize;
        let mut excluded_types = 0usize;
        let hypotheses = match action {
            Action::Stance(claim) => vec![claim.trim().to_owned()],
            Action::Labels(labels) => labels
                .iter()
                .map(|s| format!("这段文字的主题是{}。", s.trim()))
                .collect(),
            _ => vec![],
        };
        let length = spec
            .max_tokens
            .saturating_sub(
                16 + hypotheses
                    .iter()
                    .map(|s| s.chars().count())
                    .max()
                    .unwrap_or(0),
            )
            .clamp(32, 320);
        let width = hypotheses.len().max(1);
        let mut segments = 0;
        for (offset, block) in records.chunks(64).enumerate() {
            (session.check)()?;
            let mut ranges = vec![];
            let mut spans = vec![Vec::<Value>::new(); block.len()];
            let mut sums = vec![
                vec![
                    0.;
                    match action {
                        Action::Labels(l) => l.len(),
                        _ => spec.dimensions,
                    }
                ];
                block.len()
            ];
            let mut weights = vec![0.; block.len()];
            let mut windows = vec![0_usize; block.len()];
            // Keep all hypotheses for a window together. If the tokenizer
            // expands one pair beyond its limit, retry the entire label group
            // on the same smaller ranges before averaging evidence.
            let mut batches = segments::WindowBatches::new(length, 1024 / width, &budget)?;
            while batches.next(block.len(), |i| block[i].text, session.check, &mut ranges)? {
                let mut inputs = Vec::with_capacity(ranges.len() * width);
                for (doc, range) in &ranges {
                    let text = &block[*doc].text[range.clone()];
                    for k in 0..width {
                        inputs.push(Input {
                            text: text.to_owned(),
                            pair: hypotheses.get(k).cloned(),
                            query: false,
                        });
                    }
                }
                let preds = session.run(spec, &inputs, &mut |f, msg| {
                    if let Some(done) = batches.progress(f) {
                        let p = (offset as f32 * 64. + block.len() as f32 * done)
                            / records.len() as f32;
                        progress((i as f32 + p) / n, msg)
                    }
                })?;
                for ((doc, range), group) in ranges.iter().zip(preds.chunks_exact(width)) {
                    let doc = *doc;
                    let record = block[doc];
                    let text = &record.text[range.clone()];
                    let chars = text.chars().count();
                    if group.iter().any(|v| v.truncated) {
                        ensure!(
                            chars > 1,
                            "文档「{}」中的分类标签或目标观点超出 {} 模型限制，请缩短输入。",
                            record.id,
                            spec.name
                        );
                        batches.retry(doc, range.start, text, chars / 2)?;
                        continue;
                    }
                    windows[doc] += 1;
                    segments += 1;
                    if matches!(action, Action::Ner) {
                        for entity in &group[0].entities {
                            if !plan.entity_types.is_empty()
                                && !plan.entity_types.contains(&entity.label)
                            {
                                excluded_types += 1;
                                continue;
                            }
                            if entity.score < min_confidence {
                                low_confidence += 1;
                                continue;
                            }
                            budget.push("命名实体",&mut spans[doc],json!({"doc_id":record.id,"title":record.title,
                                    "entity":&text[entity.start..entity.end],"entity_type":entity.label,
                                    "score":entity.score,"start_byte":range.start+entity.start,"end_byte":range.start+entity.end}))?;
                        }
                        continue;
                    }
                    let weight = chars as f32;
                    weights[doc] += weight;
                    if matches!(action, Action::Labels(_)) {
                        let score = label(spec, "entailment")?;
                        for (dst, p) in sums[doc].iter_mut().zip(group) {
                            *dst += p.values[score] * weight;
                        }
                    } else {
                        for (dst, v) in sums[doc].iter_mut().zip(softmax(&group[0].values)) {
                            *dst += v * weight;
                        }
                    }
                }
            }
            drop(batches);
            for (doc, record) in block.iter().enumerate() {
                if matches!(action, Action::Ner) {
                    spans[doc].sort_by_key(|v| v["start_byte"].as_u64());
                    table.append(&mut spans[doc]);
                    continue;
                }
                if weights[doc] == 0. {
                    continue;
                }
                let scores = sums[doc]
                    .iter()
                    .map(|s| s / weights[doc])
                    .collect::<Vec<_>>();
                let mut row =
                    json!({"doc_id":record.id,"title":record.title,"windows":windows[doc]});
                // Compare the final document score, never an individual
                // window. Keep all original scores for later review.
                let mut decision = |label: &str, score: f32| {
                    if score < min_confidence {
                        low_confidence += 1;
                        json!("待确认")
                    } else {
                        json!(label)
                    }
                };
                match action {
                    Action::Ner => continue,
                    Action::Sentiment => {
                        let pos = scores[label(spec, "positive")?];
                        let neg = scores[label(spec, "negative")?];
                        row["sentiment"] = if pos >= 0.5 {
                            decision("正向", pos)
                        } else {
                            decision("负向", neg)
                        };
                        row["positive_score"] = json!(pos);
                        row["negative_score"] = json!(neg);
                    }
                    Action::Stance(claim) => {
                        let values = [
                            scores[label(spec, "entailment")?],
                            scores[label(spec, "neutral")?],
                            scores[label(spec, "contradiction")?],
                        ];
                        row["claim"] = json!(claim);
                        let top = best(&values);
                        row["stance"] = decision(["支持", "未表明", "反对"][top], values[top]);
                        row["entailment"] = json!(values[0]);
                        row["neutral"] = json!(values[1]);
                        row["contradiction"] = json!(values[2]);
                    }
                    Action::Labels(labels) => {
                        let values = softmax(&scores);
                        let top = best(&values);
                        row["label"] = decision(&labels[top], values[top]);
                        row["score"] = json!(values[top]);
                        let reasons = labels
                            .iter()
                            .zip(&values)
                            .map(|(name, s)| json!([name, s]))
                            .collect::<Vec<_>>();
                        row["label_scores"] = Value::String(serde_json::to_string(&reasons)?);
                    }
                }
                budget.push("分类结果", &mut table, row)?;
            }
        }
        out.details[key] = json!({"model":id,"empty_documents":skipped,"windows":segments,"hypotheses":hypotheses,
            "aggregation":match action{Action::Ner=>"byte_spans",Action::Labels(_)=>"softmax_mean_entailment_logits",_=>"character_weighted_softmax"}});
        if min_confidence > 0. {
            out.details[key]["min_confidence"] = json!(min_confidence);
            out.details[key]["low_confidence"] = json!(low_confidence);
        }
        if matches!(action, Action::Ner) && !plan.entity_types.is_empty() {
            out.details[key]["entity_types"] = json!(plan.entity_types);
            out.details[key]["excluded_types"] = json!(excluded_types);
        }
        out.tables.insert(key.to_owned(), table);
    }
    out.details["classification_budget"] = budget.audit();
    Ok(())
}
