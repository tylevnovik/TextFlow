use crate::{
    Batches, Document, Embedding, Input, Plan, Progress, TextSource, Tokenize, Unit, segments,
    semantic,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    ops::Range,
};
use textflow_models::model;
use textflow_semantic::{Output, research};

struct Entry<'a> {
    parent: usize,
    id: String,
    index: usize,
    range: Range<usize>,
    text: String,
    tokens: Cow<'a, [String]>,
    vector: Vec<f32>,
    pieces: usize,
    weight: f32,
}

fn raw<'a>(doc: &Document<'a>, source: TextSource) -> Cow<'a, str> {
    match source {
        TextSource::Terms => Cow::Owned(doc.tokens.join(" ")),
        TextSource::TitleBody
            if !doc.title.is_empty() && doc.text.lines().next() != Some(doc.title) =>
        {
            Cow::Owned(format!("{}\n{}", doc.title, doc.text))
        }
        _ => Cow::Borrowed(doc.text),
    }
}

fn entries<'a>(
    e: &Embedding,
    rows: &[Document<'a>],
    tokenize: &Tokenize<'_>,
    session: &Batches<'_>,
) -> Result<(Vec<Entry<'a>>, usize)> {
    let mut entries = Vec::new();
    let mut skipped = 0;
    for (parent, doc) in rows.iter().enumerate() {
        (session.check)()?;
        let source = raw(doc, e.source);
        let parts = segments::units(&source, e.unit);
        if parts.is_empty() {
            skipped += 1;
        }
        for (index, range) in parts.into_iter().enumerate() {
            let text = source[range.clone()].to_owned();
            let (id, tokens) = if e.unit == Unit::Document {
                (doc.id.to_owned(), Cow::Borrowed(doc.tokens))
            } else {
                (
                    format!("{}#{}", doc.id, index + 1),
                    Cow::Owned(tokenize(&text)),
                )
            };
            entries.push(Entry {
                parent,
                id,
                index: index + 1,
                range,
                text,
                tokens,
                vector: vec![],
                pieces: 0,
                weight: 0.,
            });
        }
    }
    ensure!(
        !entries.is_empty(),
        "没有可向量化的文本。请检查正文或将文本来源设为过滤词项"
    );
    Ok((entries, skipped))
}

fn encode(
    entries: &mut [Entry<'_>],
    e: &Embedding,
    session: &mut Batches<'_>,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let spec = model(&e.model)?;
    let length = e
        .window_chars
        .min(spec.max_tokens.saturating_sub(12))
        .max(1);
    let mut pieces = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        pieces.extend(
            segments::windows(&entry.text, length)
                .into_iter()
                .map(|r| (index, r)),
        );
    }
    // Split overflow windows again using the actual tokenizer signal. A script
    // or unknown character may produce more pieces than its character count.
    let mut depth = 0;
    while !pieces.is_empty() {
        let mut overflow = Vec::new();
        // Bound unaggregated prediction memory independently of corpus size.
        for (chunk, part) in pieces.chunks(2048).enumerate() {
            let xs = part
                .iter()
                .map(|(i, r)| Input {
                    text: entries[*i].text[r.clone()].to_owned(),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let start = chunk * 2048;
            let preds = session.run(spec, &xs, &mut |p, s| {
                if depth == 0 {
                    progress(
                        (start as f32 + p * part.len() as f32) / pieces.len() as f32,
                        s,
                    )
                }
            })?;
            for (((i, r), x), p) in part.iter().zip(&xs).zip(preds) {
                let entry = &mut entries[*i];
                if p.truncated {
                    let size = x.text.chars().count() / 2;
                    ensure!(
                        size > 0 && depth < 16,
                        "文本分段超过模型长度，请检查分词器配置"
                    );
                    overflow.extend(
                        segments::windows(&x.text, size)
                            .into_iter()
                            .map(|q| (*i, r.start + q.start..r.start + q.end)),
                    );
                    continue;
                }
                let weight = p.tokens.saturating_sub(2).max(1) as f32;
                if entry.vector.is_empty() {
                    entry.vector.resize(spec.dimensions, 0.);
                }
                for (dst, value) in entry.vector.iter_mut().zip(&p.values) {
                    *dst += *value * weight;
                }
                entry.weight += weight;
                entry.pieces += 1;
            }
        }
        pieces = overflow;
        depth += 1;
    }
    for entry in entries {
        let norm = entry.vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        ensure!(
            norm > 0. && norm.is_finite(),
            "文档「{}」向量无效",
            entry.id
        );
        for v in &mut entry.vector {
            *v /= norm
        }
    }
    Ok(())
}

pub(super) fn run(
    plan: &Plan,
    e: &Embedding,
    records: &[Document<'_>],
    tokenize: &Tokenize<'_>,
    session: &mut Batches<'_>,
    output: &mut Output,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let spec = model(&e.model)?;
    let budget = semantic::Budget::new()?;
    let (mut entries, skipped) = entries(e, records, tokenize, session)?;
    budget.charge(
        "文档向量",
        entries
            .len()
            .saturating_mul(spec.dimensions * size_of::<f32>()),
    )?;
    encode(&mut entries, e, session, &mut |f, t| progress(f * 0.42, t))?;
    let mut rows = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        if i % 64 == 0 {
            (session.check)()?;
        }
        let doc = &records[entry.parent];
        let mut row = json!({"doc_id":doc.id,"title":doc.title,"year":doc.year,"unit_id":entry.id,
            "unit":e.unit,"unit_index":entry.index,"start_byte":entry.range.start,"end_byte":entry.range.end,
            "snippet":entry.text.chars().take(180).collect::<String>(),
            "model":e.model,"dimensions":spec.dimensions,"windows":entry.pieces,"token_estimate":entry.weight as u64});
        if e.export_vectors {
            row["vector"] = Value::String(serde_json::to_string(&entry.vector)?);
        }
        budget.push("文本向量结果", &mut rows, row)?;
    }
    output.tables.insert("semantic_embedding".to_owned(), rows);
    output.details["embedding_budget"] = budget.audit();
    output.details["embedding"] = json!({"model":e.model,"unit":e.unit,"source":e.source,"units":entries.len(),
        "windows":entries.iter().map(|v|v.pieces).sum::<usize>(),"skipped_empty":skipped,"pooling":spec.pooling,
        "window_pooling":"token_weighted_mean_l2","dimensions":spec.dimensions,"export_vectors":e.export_vectors});
    let docs = entries
        .iter()
        .map(|entry| semantic::Document {
            id: &entry.id,
            title: records[entry.parent].title,
            vector: &entry.vector,
            tokens: &entry.tokens,
        })
        .collect::<Vec<_>>();
    let positions: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(n, e)| (e.id.as_str(), n))
        .collect();
    if plan.analysis.enabled() {
        let mut phrases = BTreeMap::new();
        if plan.analysis.keywords {
            let terms = semantic::candidates(&docs, plan.analysis.candidate_limit, session.check)?;
            budget.charge(
                "候选短语向量",
                terms
                    .len()
                    .saturating_mul(spec.dimensions * size_of::<f32>()),
            )?;
            let total = terms.len().max(1) as f32;
            for (i, part) in terms.chunks(2048).enumerate() {
                let inputs = part
                    .iter()
                    .map(|text| Input {
                        text: text.clone(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>();
                let preds = session.run(spec, &inputs, &mut |v, _| {
                    progress(
                        0.43 + 0.13 * ((i * 2048) as f32 + v * part.len() as f32) / total,
                        "计算候选短语向量",
                    )
                })?;
                for (t, v) in part.iter().zip(preds) {
                    ensure!(!v.truncated, "候选词太长，请缩短词典短语");
                    phrases.insert(t.clone(), v.values.clone());
                }
            }
        }
        let (qvalues, qtokens);
        let query = if plan.analysis.search {
            let text = plan.query.trim();
            qvalues = session
                .run(
                    spec,
                    &[Input {
                        text: text.to_owned(),
                        query: true,
                        pair: None,
                    }],
                    &mut |_, _| {},
                )?
                .pop()
                .context("检索向量缺失")?;
            ensure!(!qvalues.truncated, "检索文本超出模型长度，请精简查询");
            qtokens = tokenize(text);
            Some(semantic::Query {
                text,
                vector: &qvalues.values,
                tokens: &qtokens,
            })
        } else {
            None
        };
        session.stop();
        let mut analysis = semantic::analyze(
            &docs,
            &plan.analysis,
            query,
            &phrases,
            session.check,
            &mut |v, s| progress(0.56 + 0.23 * v, s),
        )?;
        if plan.rerank {
            let ranked = rerank(
                &entries,
                &positions,
                &plan.query,
                &analysis.tables["semantic_search"],
                session,
                &mut |v, s| progress(0.79 + 0.08 * v, s),
            )?;
            analysis.tables.insert("semantic_rerank".into(), ranked);
            session.stop();
        }
        for key in ["semantic_search", "semantic_rerank"] {
            if let Some(rows) = analysis.tables.get_mut(key) {
                for row in rows {
                    let entry =
                        &entries[positions[row["doc_id"].as_str().context("结果缺少文档编号")?]];
                    if row["snippet"].is_null() {
                        row["snippet"] = json!(entry.text.chars().take(180).collect::<String>());
                    }
                }
            }
        }
        if e.unit != Unit::Document {
            for rows in analysis.tables.values_mut() {
                for row in rows {
                    for (id, unit) in [
                        ("doc_id", "unit_id"),
                        ("source_doc_id", "source_unit_id"),
                        ("target_doc_id", "target_unit_id"),
                    ] {
                        if let Some(index) = row[id].as_str().and_then(|s| positions.get(s)) {
                            let entry = &entries[*index];
                            row[unit] = json!(entry.id);
                            row[id] = json!(records[entry.parent].id);
                        }
                    }
                }
            }
        }
        output.tables.append(&mut analysis.tables);
        output.details["analysis"] = analysis.details;
    }
    if let Some(research) = &plan.research {
        session.stop();
        let rows = docs
            .iter()
            .zip(&entries)
            .map(|(doc, entry)| {
                let record = &records[entry.parent];
                research::Record {
                    doc: *doc,
                    year: record.year,
                    institution: record.institution,
                    discipline: record.discipline,
                    kind: record.kind,
                    group: None,
                }
            })
            .collect::<Vec<_>>();
        let mut report =
            research::analyze(&rows, &research.options, session.check, &mut |v, s| {
                progress(0.87 + 0.13 * v, s)
            })?;
        output.tables.append(&mut report.tables);
        output.details["research"] = report.details;
    }
    Ok(())
}

fn rerank(
    entries: &[Entry<'_>],
    positions: &HashMap<&str, usize>,
    query: &str,
    rows: &[Value],
    session: &mut Batches<'_>,
    progress: &mut Progress<'_>,
) -> Result<Vec<Value>> {
    let model = model("mmarco-reranker")?;
    let query = query.trim();
    let length = model
        .max_tokens
        .saturating_sub(query.chars().count() + 12)
        .clamp(32, 320);
    let mut ranges = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let id = row["doc_id"].as_str().context("检索结果缺少文档编号")?;
        let pos = *positions.get(id).context("找不到重排候选的正文")?;
        ranges.extend(
            segments::windows(&entries[pos].text, length)
                .into_iter()
                .map(|r| (index, pos, r)),
        );
    }
    let mut out = rows.to_vec();
    let mut best = vec![f32::NEG_INFINITY; out.len()];
    let mut winning = vec![0..0; out.len()];
    let mut retry = false;
    while !ranges.is_empty() {
        let mut overflow = Vec::new();
        for (j, chunk) in ranges.chunks(1024).enumerate() {
            let pairs = chunk
                .iter()
                .map(|(_, pos, range)| Input {
                    text: query.to_owned(),
                    pair: Some(entries[*pos].text[range.clone()].to_owned()),
                    query: false,
                })
                .collect::<Vec<_>>();
            let scores = session.run(model, &pairs, &mut |f, msg| {
                if !retry {
                    progress(
                        ((j * 1024) as f32 + f * chunk.len() as f32) / ranges.len() as f32,
                        msg,
                    )
                }
            })?;
            for ((index, pos, range), p) in chunk.iter().zip(scores) {
                if p.truncated {
                    let part = &entries[*pos].text[range.clone()];
                    let half = part.chars().count() / 2;
                    ensure!(half > 0, "重排输入超过模型限制，请缩短查询");
                    overflow.extend(
                        segments::windows(part, half)
                            .into_iter()
                            .map(|r| (*index, *pos, range.start + r.start..range.start + r.end)),
                    );
                } else if p.values[0] > best[*index] {
                    best[*index] = p.values[0];
                    winning[*index] = range.clone();
                }
            }
        }
        ranges = overflow;
        retry = true;
    }
    for ((row, score), range) in out.iter_mut().zip(best).zip(winning) {
        let entry = &entries[positions[row["doc_id"].as_str().context("缺少重排文档编号")?]];
        ensure!(score.is_finite(), "文档「{}」没有可评分的文本", entry.id);
        row["match_start_byte"] = json!(entry.range.start + range.start);
        row["match_end_byte"] = json!(entry.range.start + range.end);
        row["snippet"] = json!(entry.text[range].chars().take(180).collect::<String>());
        row["first_rank"] = row["rank"].clone();
        row["rerank_logit"] = json!(score);
    }
    out.sort_by(|a, b| {
        b["rerank_logit"]
            .as_f64()
            .partial_cmp(&a["rerank_logit"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, row) in out.iter_mut().enumerate() {
        row["rank"] = json!(i + 1);
    }
    Ok(out)
}
