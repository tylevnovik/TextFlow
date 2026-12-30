//! Build each request stream once. The byte order is part of published fingerprints.
use super::{Model, Task};
use crate::common::digest;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) const FRAME_LIMIT: usize = 16 << 20;

#[derive(Clone, Debug, Hash, Eq, PartialEq, Deserialize)]
pub(super) struct Span {
    pub start: usize,
    pub end: usize,
    pub label: String,
}
pub(super) type Spans = HashSet<Span>;

pub(super) fn spans<'a>(
    text: &str,
    model: &Model,
    entities: impl Iterator<Item = &'a Span>,
) -> Result<Spans> {
    let mut set = Spans::new();
    for span in entities {
        ensure!(
            model.labels.contains(&format!("B-{}", span.label))
                && span.start < span.end
                && text.is_char_boundary(span.start)
                && text.is_char_boundary(span.end),
            "invalid entity label or UTF-8 byte range"
        );
        ensure!(set.insert(span.clone()), "duplicate entity");
    }
    Ok(set)
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Item {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pair: Option<String>,
    // The right side of a labelled pair omits the query flag entirely.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<bool>,
}

pub(super) struct Frames {
    pub input: String,
    pub batch: usize,
    pub group: usize,
    pub compact: Option<usize>,
    pub count: usize,
    pub sha256: String,
}

impl Frames {
    fn build(input: String, batch: usize, group: usize, compact: Option<usize>) -> Result<Self> {
        ensure!(
            input.lines().all(|s| s.len() <= FRAME_LIMIT),
            "request exceeds frame limit"
        );
        Ok(Self {
            count: input.lines().count(),
            sha256: digest(&input),
            input,
            batch,
            group,
            compact,
        })
    }

    pub fn grouped(&self, model: &Model, group: usize) -> Result<Self> {
        ensure!(
            (1..=8).contains(&group) && group * self.batch <= 128,
            "invalid group size"
        );
        let compact = (model.task == Task::Embedding).then_some(model.dimensions);
        let mut input = String::new();
        for chunk in self.input.lines().collect::<Vec<_>>().chunks(group) {
            if compact.is_some() {
                input.push_str(r#"{"vectors":"#);
            }
            if compact.is_none() && chunk.len() == 1 {
                input.push_str(chunk[0]);
            } else {
                input.push_str(r#"{"batches":["#);
                input.push_str(&chunk.join(","));
                input.push_str("]}");
            }
            if compact.is_some() {
                input.push('}');
            }
            input.push('\n');
        }
        Self::build(input, self.batch, group, compact)
    }
}

pub(super) struct Plan {
    pub items: Vec<Item>,
    pub indices: Vec<usize>,
    pub labels: Vec<usize>,
    pub entities: Vec<Spans>,
    pub paired: bool,
    pub frames: Frames,
    pub metadata: Value,
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Value>> {
    let raw = std::str::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .trim();
    let result = if raw.starts_with('[') {
        serde_json::from_str(raw)
    } else {
        raw.lines()
            .filter(|s| !s.trim().is_empty())
            .map(serde_json::from_str)
            .collect()
    };
    result.map_err(|_| anyhow::anyhow!("expected a UTF-8 JSON array or JSONL corpus"))
}

fn text<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 * 1024)
}

pub(super) fn label(value: &Value) -> Option<usize> {
    value
        .as_f64()
        .filter(|n| *n >= 0.0 && n.fract() == 0.0)
        .map(|n| n as usize)
}

pub(super) fn prepare(bytes: &[u8], model: &Model, batch: usize, order: &str) -> Result<Plan> {
    ensure!((1..=64).contains(&batch), "invalid batch size");
    ensure!(matches!(order, "source" | "length"), "invalid order");
    let records = parse(bytes)?;
    let first = records.first().context("empty corpus")?;
    let paired = model.task == Task::Embedding && first.get("sentence1").is_some();
    let field = match model.task {
        Task::Embedding if paired => "score",
        Task::Rerank => "score",
        Task::Ner => "entities",
        _ => "label",
    };
    let labelled = first.get(field).is_some();
    let max_rows = if model.task == Task::Embedding {
        4096
    } else {
        20000
    };
    ensure!(
        records.len() * if paired { 2 } else { 1 } <= max_rows,
        "oversized corpus"
    );
    let mut items = Vec::new();
    let mut labels = Vec::new();
    let mut entities = Vec::new();
    for (i, row) in records.iter().enumerate() {
        let issue = || format!("invalid input or label at record {}", i + 1);
        let has = |k: &str| row.get(k).is_some();
        ensure!(
            row.is_object()
                && has(field) == labelled
                && ["label", "score", "entities"]
                    .iter()
                    .all(|&k| k == field || !has(k))
                && (!has("query") || (model.task == Task::Embedding && row["query"].is_boolean())),
            "{}",
            issue()
        );
        let query = Some(row["query"].as_bool().unwrap_or(false));
        if paired {
            ensure!(labelled && !has("text") && !has("pair"), "{}", issue());
            items.push(Item {
                text: text(row, "sentence1").with_context(issue)?.into(),
                pair: None,
                query,
            });
            items.push(Item {
                text: text(row, "sentence2").with_context(issue)?.into(),
                pair: None,
                query: None,
            });
        } else {
            let needs_pair = matches!(model.task, Task::Rerank | Task::ZeroShot);
            ensure!(
                !has("sentence1") && !has("sentence2") && has("pair") == needs_pair,
                "{}",
                issue()
            );
            let pair = if needs_pair {
                Some(text(row, "pair").with_context(issue)?.into())
            } else {
                None
            };
            items.push(Item {
                text: text(row, "text").with_context(issue)?.into(),
                pair,
                query: if needs_pair { None } else { query },
            });
        }
        if labelled {
            match field {
                "entities" => {
                    let gold: Vec<Span> =
                        serde_json::from_value(row[field].clone()).with_context(issue)?;
                    entities.push(spans(&items[i].text, model, gold.iter())?);
                }
                "score" => labels.push(label(&row[field]).filter(|&s| s <= 1).with_context(issue)?),
                _ => {
                    let id = match row[field].as_str() {
                        Some(name) => model.labels.iter().position(|s| s == name),
                        None => label(&row[field]),
                    };
                    labels.push(
                        id.filter(|&id| model.task != Task::Embedding && id < model.dimensions)
                            .with_context(issue)?,
                    );
                }
            }
        }
    }
    let mut indices = (0..items.len()).collect::<Vec<_>>();
    if order == "length" {
        indices.sort_by_cached_key(|&i| {
            items[i].text.chars().count() + items[i].pair.as_deref().unwrap_or("").chars().count()
        });
    }
    let mut input = String::new();
    for chunk in indices.chunks(batch) {
        input.push_str(r#"{"items":"#);
        input.push_str(&serde_json::to_string(
            &chunk.iter().map(|&i| &items[i]).collect::<Vec<_>>(),
        )?);
        input.push_str("}\n");
    }
    let frames = Frames::build(input, batch, 1, None)?;
    let metadata = json!({"corpus_sha256":digest(bytes),"frames_sha256":frames.sha256,"records":records.len(),
        "inputs":items.len(),"batch":batch,"batches":frames.count,"order":order,"labelled":labelled});
    Ok(Plan {
        items,
        indices,
        labels,
        entities,
        paired,
        frames,
        metadata,
    })
}
