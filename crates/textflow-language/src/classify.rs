//! Classification and extraction are separate from dense retrieval. Each
//! operator uses its own trained model, not thresholds on an embedding score.
use crate::{Batches, Classification, Document, Input, Plan, Progress, segments};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use textflow_models::{Model, model};
use textflow_semantic::Output;

fn softmax(scores: &[f32]) -> Vec<f32> {
    let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let values: Vec<_> = scores.iter().map(|x| (*x - max).exp()).collect();
    let total = values.iter().sum::<f32>();
    values.iter().map(|x| x / total).collect()
}
pub(crate) fn best(scores: &[f32]) -> usize {
    (1..scores.len()).fold(0, |i, j| if scores[j] > scores[i] { j } else { i })
}

/// UTF-8 offsets refer to the exact chosen classifier input. Scores use
/// document column order. Zero-shot averages logits *before* softmax.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowEvidence {
    pub start_byte: usize,
    pub end_byte: usize,
    pub chars: usize,
    pub scores: Vec<f32>,
}

impl WindowEvidence {
    pub fn probabilities(&self, zero_shot: bool) -> Vec<f32> {
        if zero_shot {
            softmax(&self.scores)
        } else {
            self.scores.clone()
        }
    }
}

/// Use exactly the same comparison when previewing archived scores. Ties
/// count as zero margin, including a tie between two copies of the maximum.
pub fn score_margin(values: &[f32]) -> f32 {
    if values.len() < 2 {
        return 0.;
    }
    let i = best(values);
    values[i]
        - values
            .iter()
            .enumerate()
            .filter_map(|(j, &v)| (j != i).then_some(v))
            .fold(0_f32, f32::max)
}

pub fn input_digest(text: &str) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        write!(hex, "{byte:02x}").expect("infallible string formatting");
    }
    hex
}

pub fn withheld_reason(
    score: f32,
    margin: f32,
    min_confidence: f32,
    min_margin: f32,
) -> &'static str {
    match (score < min_confidence, margin < min_margin) {
        (true, true) => "最高分及分差均低于阈值",
        (true, false) => "最高分低于阈值",
        (false, true) => "前两名分差低于阈值",
        _ => "",
    }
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
            plan.sentiment_options,
        ));
    }
    if plan.ner {
        tasks.push((
            "semantic_ner",
            "chinese-ner",
            Action::Ner,
            plan.ner_min_confidence,
            Classification::default(),
        ));
    }
    if !plan.labels.is_empty() {
        tasks.push((
            "semantic_zero_shot",
            "minilm-xnli",
            Action::Labels(&plan.labels),
            plan.zero_shot_min_confidence,
            plan.zero_shot_options,
        ));
    }
    if !plan.stance.is_empty() {
        tasks.push((
            "semantic_stance",
            "minilm-xnli",
            Action::Stance(&plan.stance),
            plan.stance_min_confidence,
            plan.stance_options,
        ));
    }
    let n = tasks.len().max(1) as f32;
    let budget = textflow_semantic::Budget::new()?;
    for (i, (key, id, action, min_confidence, settings)) in tasks.into_iter().enumerate() {
        let skipped = records
            .iter()
            .filter(|r| settings.source.input(r.title, r.text).trim().is_empty())
            .count();
        if skipped >= records.len() {
            return Err(crate::ConsumerFailure::at(key)(anyhow::anyhow!(
                "「{}」所选输入全部为空，请检查标题或导入正文。",
                crate::title(key).unwrap_or(key)
            )));
        }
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
        let order = match action {
            Action::Sentiment => vec![label(spec, "positive")?, label(spec, "negative")?],
            Action::Stance(_) => vec![
                label(spec, "entailment")?,
                label(spec, "neutral")?,
                label(spec, "contradiction")?,
            ],
            _ => vec![],
        };
        let entailment_idx = if matches!(action, Action::Labels(_)) {
            Some(label(spec, "entailment")?)
        } else {
            None
        };
        let mut segments = 0;
        for (offset, block) in records.chunks(128).enumerate() {
            (session.check)()?;
            let mut ranges = vec![];
            let mut spans = vec![Vec::<Value>::new(); block.len()];
            let texts: Vec<_> = block
                .iter()
                .map(|r| settings.source.input(r.title, r.text))
                .collect();
            let mut evidence = vec![Vec::<WindowEvidence>::new(); block.len()];
            let mut retained = budget.reserve("分类分窗证据", 0)?;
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
            let mut batches =
                segments::WindowBatches::new(length, 1024 / width, &budget)?.by_unit(settings.unit);
            while batches.next(block.len(), |i| texts[i], session.check, &mut ranges)? {
                let mut inputs = Vec::with_capacity(ranges.len() * width);
                for (doc, range) in &ranges {
                    let text = &texts[*doc][range.clone()];
                    for k in 0..width {
                        inputs.push(Input {
                            text: text.to_owned(),
                            pair: hypotheses.get(k).cloned(),
                            query: false,
                        });
                    }
                }
                let preds = session
                    .run(spec, &inputs, &mut |f, msg| {
                        if let Some(done) = batches.progress(f) {
                            let p = (offset as f32 * 128. + block.len() as f32 * done)
                                / records.len() as f32;
                            progress((i as f32 + p) / n, msg)
                        }
                    })
                    .map_err(crate::ConsumerFailure::at(key))?;
                for ((doc, range), group) in ranges.iter().zip(preds.chunks_exact(width)) {
                    let doc = *doc;
                    let record = block[doc];
                    let text = &texts[doc][range.clone()];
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
                    let values: Vec<f32> = if let Some(score) = entailment_idx {
                        group.iter().map(|p| p.values[score]).collect()
                    } else {
                        let probabilities = softmax(&group[0].values);
                        order.iter().map(|&index| probabilities[index]).collect()
                    };
                    for (dst, &v) in sums[doc].iter_mut().zip(&values) {
                        *dst += v * weight;
                    }
                    retained.grow(
                        "分类分窗证据",
                        size_of::<WindowEvidence>() * 2 + values.len() * size_of::<f32>(),
                    )?;
                    evidence[doc].push(WindowEvidence {
                        start_byte: range.start,
                        end_byte: range.end,
                        chars,
                        scores: values,
                    });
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
                let mut scores = sums[doc]
                    .iter()
                    .map(|s| s / weights[doc])
                    .collect::<Vec<_>>();
                if matches!(action, Action::Labels(_)) {
                    scores = softmax(&scores);
                }
                let top = best(&scores);
                let margin = score_margin(&scores);
                let reason =
                    withheld_reason(scores[top], margin, min_confidence, settings.min_margin);
                let model_label = match action {
                    Action::Ner => continue,
                    Action::Sentiment => ["正向", "负向"][top],
                    Action::Stance(_) => ["支持", "未表明", "反对"][top],
                    Action::Labels(labels) => &labels[top],
                };
                let decision = if reason.is_empty() {
                    model_label
                } else {
                    low_confidence += 1;
                    "待确认"
                };
                evidence[doc].sort_unstable_by_key(|e| e.start_byte);
                let mut row = json!({"doc_id":record.id,"title":record.title,"windows":windows[doc],
                        "model_id":id,"model_label":model_label,"model_score":scores[top],"score_margin":margin,
                        "min_confidence":min_confidence,"min_margin":settings.min_margin,"withheld_reason":reason,
                        "input_source":settings.source, "input_note":settings.source.description(record.title,record.text),
                        "classification_unit":settings.unit,"input_chars":texts[doc].chars().count(),
                        "input_digest":input_digest(texts[doc])});
                row["window_evidence"] = Value::String(serde_json::to_string(&evidence[doc])?);
                match action {
                    Action::Ner => continue,
                    Action::Sentiment => {
                        row["sentiment"] = json!(decision);
                        row["positive_score"] = json!(scores[0]);
                        row["negative_score"] = json!(scores[1]);
                    }
                    Action::Stance(claim) => {
                        row["claim"] = json!(claim);
                        row["stance"] = json!(decision);
                        row["entailment"] = json!(scores[0]);
                        row["neutral"] = json!(scores[1]);
                        row["contradiction"] = json!(scores[2]);
                    }
                    Action::Labels(labels) => {
                        row["label"] = json!(decision);
                        row["score"] = json!(scores[top]);
                        let reasons = labels
                            .iter()
                            .zip(&scores)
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
        if !matches!(action, Action::Ner) {
            out.details[key]["input_source"] = json!(settings.source);
            out.details[key]["classification_unit"] = json!(settings.unit);
            out.details[key]["min_margin"] = json!(settings.min_margin);
        }
        if min_confidence > 0. || settings.min_margin > 0. {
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
