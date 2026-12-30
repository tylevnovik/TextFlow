use super::{Runner, Sample, cutoff, number, rows};
use crate::semantic::check_entity_offsets;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

struct Decision {
    table: &'static str,
    field: &'static str,
    scores: &'static [&'static str],
}

impl Decision {
    fn confidence(&self, row: &Value) -> Result<f64> {
        let mut best = f64::NEG_INFINITY;
        for field in self.scores {
            best = best.max(number(&row[field])?);
        }
        Ok(best)
    }

    fn option(&self) -> String {
        format!(
            "{}_min_confidence",
            self.table.trim_start_matches("semantic_")
        )
    }
}

const DECISIONS: [Decision; 3] = [
    Decision {
        table: "semantic_sentiment",
        field: "sentiment",
        scores: &["positive_score", "negative_score"],
    },
    Decision {
        table: "semantic_zero_shot",
        field: "label",
        scores: &["score"],
    },
    Decision {
        table: "semantic_stance",
        field: "stance",
        scores: &["entailment", "neutral", "contradiction"],
    },
];

pub(super) fn filters(tables: &Value) -> Result<Value> {
    let entities = rows(tables, "semantic_ner")?;
    let mut kinds = Vec::new();
    for row in entities {
        let kind = row["entity_type"].as_str().context("missing entity type")?;
        ensure!(
            matches!(kind, "PER" | "ORG" | "LOC" | "MISC"),
            "unknown entity type"
        );
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    // Keep the first type in document order that exercises the threshold.
    let mut selected = None;
    for &kind in &kinds {
        let scores = entities
            .iter()
            .filter(|r| r["entity_type"] == kind)
            .map(|r| number(&r["score"]))
            .collect::<Result<Vec<_>>>()?;
        if let Ok(min) = cutoff(scores, "entities") {
            selected = Some((kind, min));
            break;
        }
    }
    let (kind, min) = selected
        .filter(|_| kinds.len() > 1)
        .context("need two entity types, one with distinct scores, in the Chinese sample")?;
    let mut options = json!({"entity_types":[kind],"ner_min_confidence":min});
    for decision in DECISIONS {
        let scores = rows(tables, decision.table)?
            .iter()
            .map(|row| decision.confidence(row))
            .collect::<Result<Vec<_>>>()?;
        options[decision.option()] = json!(cutoff(scores, decision.table)?);
    }
    Ok(options)
}

pub(super) fn verify(
    before: &Value,
    tables: &Value,
    details: &Value,
    filters: &Value,
) -> Result<Value> {
    let mut pending = json!({});
    for decision in DECISIONS {
        let key = decision.table;
        let min = number(&filters[decision.option()])? as f32;
        let mut count = 0usize;
        let mut expected = rows(before, key)?.to_vec();
        for row in &mut expected {
            let withheld = (decision.confidence(row)? as f32) < min;
            // Current releases also record the threshold and the reason in
            // each row. Older releases only changed the final decision.
            if row.get("min_confidence").is_some() {
                row["min_confidence"] = json!(min);
                row["withheld_reason"] = json!(if withheld {
                    "最高分低于阈值"
                } else {
                    ""
                });
            }
            if withheld {
                row[decision.field] = json!("待确认");
                count += 1;
            }
        }
        ensure!(
            rows(tables, key)? == expected,
            "{key} labels and original scores differ"
        );
        ensure!(details[key]["low_confidence"] == count, "{key} audit");
        pending[key] = json!(count);
    }
    let min = number(&filters["ner_min_confidence"])? as f32;
    let mut kept = Vec::new();
    let mut excluded = 0usize;
    let mut low = 0usize;
    for row in rows(before, "semantic_ner")? {
        if !rows(filters, "entity_types")?.contains(&row["entity_type"]) {
            excluded += 1;
        } else if (number(&row["score"])? as f32) < min {
            low += 1;
        } else {
            kept.push(row.clone());
        }
    }
    ensure!(
        rows(tables, "semantic_ner")? == kept,
        "NER type, score and offsets"
    );
    let ner = &details["semantic_ner"];
    ensure!(ner["entity_types"] == filters["entity_types"], "NER types");
    ensure!(ner["excluded_types"] == excluded, "NER type exclusions");
    ensure!(ner["low_confidence"] == low, "NER low confidence count");
    Ok(json!({"filters":filters, "pending":pending,
        "entities":{"excluded":excluded,"low":low,"retained":kept.len()}}))
}

pub(super) fn check(runner: &mut Runner<'_>, sample: &Sample) -> Result<Value> {
    let chinese = &sample.docs[..sample.chinese];
    let mut plan =
        json!({"sentiment":true,"ner":true,"labels":["科技","经济","体育"],"stance":sample.query});
    let before = runner.execute("classify", chinese, plan.clone())?.tables;
    for decision in DECISIONS {
        ensure!(
            rows(&before, decision.table)?
                .iter()
                .map(|r| &r["doc_id"])
                .eq(chinese.iter().map(|d| &d["doc_id"])),
            "{} coverage",
            decision.table
        );
    }
    check_entity_offsets(rows(&before, "semantic_ner")?, chinese)?;
    let options = filters(&before)?;
    plan.as_object_mut()
        .context("invalid plan")?
        .extend(options.as_object().context("invalid filters")?.clone());
    let result = runner.execute("filtered", chinese, plan)?;
    verify(&before, &result.tables, &result.details, &options)
}
