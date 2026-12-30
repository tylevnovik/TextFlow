//! Compare backend quality against RTen and row stability within a backend.
use super::{
    Model, Task,
    corpus::{Plan, Span, Spans, spans},
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Entity {
    #[serde(flatten)]
    pub span: Span,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Row {
    pub values: Vec<f64>,
    #[serde(default)]
    pub entities: Vec<Entity>,
    pub tokens: usize,
    pub truncated: bool,
}

fn ratio(n: f64, d: usize) -> Option<f64> {
    if d == 0 { None } else { Some(n / d as f64) }
}

// A positive and negative tied at the same score count as half a win.
pub(super) fn auc(scores: &[f64], gold: &[usize]) -> Result<Option<f64>> {
    ensure!(
        scores.len() == gold.len()
            && scores.iter().all(|s| s.is_finite())
            && gold.iter().all(|&y| y <= 1),
        "invalid scores or labels"
    );
    let mut indices = (0..scores.len()).collect::<Vec<_>>();
    indices.sort_by(|&i, &j| scores[i].total_cmp(&scores[j]));
    let (mut negative, mut wins) = (0, 0.);
    for tied in indices.chunk_by(|&a, &b| scores[a] == scores[b]) {
        let pos = tied.iter().map(|&i| gold[i]).sum::<usize>();
        let neg = tied.len() - pos;
        wins += pos as f64 * (negative as f64 + neg as f64 / 2.);
        negative += neg;
    }
    Ok(ratio(wins, negative * (gold.len() - negative)))
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn summary(ranks: &[usize]) -> Value {
    json!({"hits_at_1":ranks.iter().filter(|&&r|r==1).count(),
        "hits_at_5":ranks.iter().filter(|&&r|r<=5).count(),
        "mrr":ranks.iter().map(|&r|1./r as f64).sum::<f64>() / ranks.len() as f64})
}

// Accumulate ranks without storing a dense score matrix. When all pairs are
// positive the same matrix gives the reverse-direction ranks, column by column.
fn retrieval(report: &mut Value, vectors: &[Vec<f64>], gold: &[usize]) -> Result<()> {
    let scores = vectors
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[a, b]| dot(a, b))
        .collect::<Vec<_>>();
    let positive = gold.iter().sum::<usize>();
    let mut left = gold.to_vec();
    let mut right = gold.to_vec();
    for i in 0..gold.len() {
        if gold[i] == 0 {
            continue;
        }
        for j in 0..gold.len() {
            if i == j {
                continue;
            }
            let s = dot(&vectors[2 * i], &vectors[2 * j + 1]);
            if s > scores[i] || (s == scores[i] && j < i) {
                left[i] += 1;
            }
            if positive == gold.len() && (s > scores[j] || (s == scores[j] && i < j)) {
                right[j] += 1;
            }
        }
    }
    report["auc"] = json!(auc(&scores, gold)?);
    report["positives"] = positive.into();
    report["hits_at_1"] = left.iter().filter(|&&n| n == 1).count().into();
    if positive == gold.len() {
        let forward = summary(&left);
        report["hits_at_5"] = forward["hits_at_5"].clone();
        report["mrr"] = forward["mrr"].clone();
        report["reverse"] = summary(&right);
    }
    Ok(())
}

fn winner(row: &Row) -> usize {
    (1..row.values.len()).fold(0, |best, i| {
        if row.values[i] > row.values[best] {
            i
        } else {
            best
        }
    })
}

fn classification(
    report: &mut Value,
    model: &Model,
    plan: &Plan,
    rows: &[Row],
    base: &[Row],
    stability: bool,
) {
    let changed = rows
        .iter()
        .zip(base)
        .filter(|(r, b)| winner(r) != winner(b))
        .count();
    if stability {
        report["labels_changed"] = changed.into();
        return;
    }
    report["changed"] = changed.into();
    report["labels"] = json!(model.labels);
    if plan.labels.is_empty() {
        let mut counts = vec![0usize; model.dimensions];
        for row in rows {
            counts[winner(row)] += 1;
        }
        report["predictions"] = counts.into();
    } else {
        let mut confusion = vec![vec![0usize; model.dimensions]; model.dimensions];
        let mut correct = 0;
        for (row, &label) in rows.iter().zip(&plan.labels) {
            let predicted = winner(row);
            confusion[label][predicted] += 1;
            correct += usize::from(predicted == label);
        }
        report["confusion"] = confusion.into();
        report["accuracy"] = (correct as f64 / rows.len() as f64).into();
    }
}

fn rerank(
    report: &mut Value,
    plan: &Plan,
    rows: &[Row],
    base: &[Row],
    stability: bool,
) -> Result<()> {
    let mut ids = HashMap::new();
    let mut groups = Vec::new();
    for (i, item) in plan.items.iter().enumerate() {
        let group = *ids.entry(&item.text).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(i);
    }
    groups.retain(|g| g.len() > 1);
    ensure!(
        !groups.is_empty(),
        "reranking requires a query with multiple candidates"
    );
    let (mut changed, mut positives, mut sum) = (0usize, 0usize, 0.);
    for group in &mut groups {
        let first = group.iter().copied().fold(group[0], |best, i| {
            if base[i].values[0] > base[best].values[0] {
                i
            } else {
                best
            }
        });
        group.sort_by(|&a, &b| rows[b].values[0].partial_cmp(&rows[a].values[0]).unwrap());
        changed += usize::from(group[0] != first);
        if let Some(rank) = group.iter().position(|&i| plan.labels.get(i) == Some(&1)) {
            positives += 1;
            sum += 1. / (rank + 1) as f64;
        }
    }
    report["top1_changed"] = changed.into();
    if !stability {
        report["groups"] = groups.len().into();
        if !plan.labels.is_empty() {
            report["positive_groups"] = positives.into();
            report["mrr"] = json!(ratio(sum, positives));
        }
    }
    Ok(())
}

fn overlap(rows: &[Spans], gold: &[Spans]) -> Value {
    let predicted = rows.iter().map(Spans::len).sum::<usize>();
    let expected = gold.iter().map(Spans::len).sum::<usize>();
    let matched = rows
        .iter()
        .zip(gold)
        .map(|(a, b)| a.intersection(b).count())
        .sum::<usize>();
    let changed = rows.iter().zip(gold).filter(|(a, b)| a != b).count();
    json!({"predicted":predicted,"expected":expected,"matched":matched,"changed":changed,
        "f1":ratio(2.*matched as f64,predicted+expected)})
}

fn named_entities(
    model: &Model,
    plan: &Plan,
    rows: &[Row],
    base: &[Row],
    stability: bool,
    report: &mut Value,
) -> Result<()> {
    let collect = |records: &[Row]| -> Result<Vec<Spans>> {
        records
            .iter()
            .zip(&plan.items)
            .map(|(r, item)| {
                ensure!(
                    r.entities.iter().all(|e| (0.0..=1.0).contains(&e.score)),
                    "invalid entity score"
                );
                spans(&item.text, model, r.entities.iter().map(|e| &e.span))
            })
            .collect()
    };
    let values = collect(rows)?;
    let reference = collect(base)?;
    if stability {
        report["spans"] = overlap(&values, &reference);
    } else {
        report["vs_rten"] = overlap(&values, &reference);
        let mut worst: Option<f64> = None;
        for (row, prior) in rows.iter().zip(base) {
            let scores = prior
                .entities
                .iter()
                .map(|e| (&e.span, e.score))
                .collect::<HashMap<_, _>>();
            for e in &row.entities {
                if let Some(prev) = scores.get(&e.span) {
                    worst = Some(worst.unwrap_or_default().max((prev - e.score).abs()));
                }
            }
        }
        report["max_matched_score_delta"] = json!(worst);
        if !plan.entities.is_empty() {
            report["vs_labels"] = overlap(&values, &plan.entities);
        }
    }
    Ok(())
}

fn normalize(row: &Row) -> Result<(Vec<f64>, f64)> {
    let norm = dot(&row.values, &row.values).sqrt();
    let error = (1. - norm).abs();
    ensure!(error <= 1e-5, "invalid L2 norm");
    Ok((row.values.iter().map(|v| v / norm).collect(), error))
}

fn embeddings(
    plan: &Plan,
    rows: &[Row],
    base: &[Row],
    stability: bool,
    report: &mut Value,
) -> Result<()> {
    let mut vectors = Vec::new();
    let (mut max_error, mut minimum, mut sum) = (0f64, 1f64, 0.);
    for (row, reference) in rows.iter().zip(base) {
        let (vector, error) = normalize(row)?;
        let cosine = if std::ptr::eq(row, reference) {
            1.
        } else {
            dot(&vector, &normalize(reference)?.0).clamp(-1., 1.)
        };
        max_error = max_error.max(error);
        sum += cosine;
        minimum = minimum.min(cosine);
        if plan.paired && !stability {
            vectors.push(vector);
        }
    }
    if !stability {
        report["max_norm_error"] = max_error.into();
        if plan.paired {
            retrieval(report, &vectors, &plan.labels)?;
        }
    }
    report["mean_cosine"] = (sum / rows.len() as f64).into();
    report["min_cosine"] = minimum.into();
    Ok(())
}

pub(super) fn compare(
    model: &Model,
    plan: &Plan,
    rows: &[Row],
    base: &[Row],
    stability: bool,
) -> Result<Value> {
    ensure!(
        rows.len() == plan.items.len() && rows.len() == base.len(),
        "incomplete prediction set"
    );
    let mut max_abs = 0f64;
    let mut tokens = 0usize;
    let mut changed = 0usize;
    for (row, reference) in rows.iter().zip(base) {
        for r in [row, reference] {
            ensure!(
                !r.truncated && (1..=model.max_tokens).contains(&r.tokens),
                "truncated input or invalid token count"
            );
            ensure!(r.values.iter().all(|x| x.is_finite()), "invalid values");
            if model.task == Task::Ner {
                ensure!(r.values.is_empty(), "unexpected NER logits");
            } else {
                ensure!(
                    r.entities.is_empty() && r.values.len() == model.dimensions,
                    "invalid output dimensions"
                );
            }
        }
        ensure!(
            row.tokens == reference.tokens,
            "per-row token counts differ"
        );
        tokens += row.tokens;
        changed += usize::from(row != reference);
        for (a, b) in row.values.iter().zip(&reference.values) {
            max_abs = max_abs.max((a - b).abs());
        }
    }
    let mut report = if stability {
        json!({"changed_rows":changed})
    } else {
        json!({"tokens":tokens})
    };
    if model.task != Task::Ner {
        report[if stability {
            "max_abs"
        } else {
            "max_abs_vs_rten"
        }] = max_abs.into();
    }
    match model.task {
        Task::Ner => named_entities(model, plan, rows, base, stability, &mut report)?,
        Task::Embedding => embeddings(plan, rows, base, stability, &mut report)?,
        Task::Rerank => rerank(&mut report, plan, rows, base, stability)?,
        Task::Sentiment | Task::ZeroShot => {
            classification(&mut report, model, plan, rows, base, stability)
        }
    }
    Ok(report)
}
