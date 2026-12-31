use crate::{
    Batches, Document, Embedding, Input, Lexicon, Plan, Progress, TextSource, Tokenize, Unit,
    segments, semantic,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    ops::Range,
};
use textflow_models::model;
use textflow_semantic::{KeywordContent, KeywordMethod, KeywordVectors, Output, research};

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
    check: &crate::Check<'_>,
    budget: &semantic::Budget,
    temporary: &mut semantic::Reservation<'_>,
    vector_bytes: usize,
) -> Result<(Vec<Entry<'a>>, usize)> {
    let mut entries = Vec::new();
    let mut skipped = 0;
    for (parent, doc) in rows.iter().enumerate() {
        check()?;
        let source = raw(doc, e.source);
        let mut index = 0usize;
        segments::units(&source, e.unit, check, |range| {
            if index != 0 && index.is_multiple_of(128) {
                check()?;
            }
            // The actual number of units can far exceed the corpus forecast.
            // Admit each vector exactly once, before allocating unit storage.
            budget.charge("文档向量", vector_bytes)?;
            index += 1;
            let suffix = if e.unit == Unit::Document {
                0
            } else {
                2 + index.ilog10() as usize
            };
            temporary.grow(
                "向量化文本单元",
                size_of::<Entry>() + range.len() + doc.id.len() + suffix,
            )?;
            let text = source[range.clone()].to_owned();
            let (id, tokens) = if e.unit == Unit::Document {
                (doc.id.to_owned(), Cow::Borrowed(doc.tokens))
            } else {
                let tokens = tokenize(&text);
                let bytes = tokens.iter().fold(
                    tokens.capacity().saturating_mul(size_of::<String>()),
                    |n, s| n.saturating_add(s.capacity()),
                );
                temporary.grow("分段词项", bytes)?;
                (format!("{}#{index}", doc.id), Cow::Owned(tokens))
            };
            entries.push(Entry {
                parent,
                id,
                index,
                range,
                text,
                tokens,
                vector: vec![],
                pieces: 0,
                weight: 0.,
            });
            Ok(())
        })?;
        skipped += usize::from(index == 0);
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
    budget: &semantic::Budget,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let spec = model(&e.model)?;
    let length = e
        .window_chars
        .min(spec.max_tokens.saturating_sub(12))
        .max(1);
    let mut windows = segments::WindowBatches::new(length, 2048, budget)?;
    let mut part = Vec::new();
    while windows.next(
        entries.len(),
        |i| &entries[i].text,
        session.check,
        &mut part,
    )? {
        let xs = part
            .iter()
            .map(|(i, r)| Input {
                text: entries[*i].text[r.clone()].to_owned(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let preds = session.run(spec, &xs, &mut |p, s| {
            if let Some(f) = windows.progress(p) {
                progress(f, s)
            }
        })?;
        for (((i, r), x), p) in part.iter().zip(&xs).zip(preds) {
            let entry = &mut entries[*i];
            if p.truncated {
                let size = x.text.chars().count() / 2;
                ensure!(
                    size > 0 && windows.depth < 16,
                    "文本分段超过模型长度，请检查分词器配置"
                );
                windows.retry(*i, r.start, &x.text, size)?;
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
    for (i, entry) in entries.iter_mut().enumerate() {
        if i.is_multiple_of(128) {
            (session.check)()?;
        }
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

/// Denoise each unit separately for EmbedRank and run the same windowing,
/// model and pooling as normal documents. Search, topic and cluster results
/// always use the original vectors, even within a shared semantic pass.
fn encode_content(
    entries: &[Entry<'_>],
    records: &[Document<'_>],
    e: &Embedding,
    lexicon: &Lexicon<'_>,
    session: &mut Batches<'_>,
    budget: &semantic::Budget,
    progress: &mut Progress<'_>,
) -> Result<(Vec<KeywordContent>, Value)> {
    let mut content = Vec::with_capacity(entries.len());
    let mut pending = Vec::new();
    let mut reused = 0;
    let tagger = &lexicon.tagger;
    let mut aligned = 0;
    let mut partial = 0;
    let mut unmatched = 0;
    let mut gaps = 0;
    let mut excluded_grams = 0;
    let use_source = e.source != TextSource::Terms && (e.unit != Unit::Document || lexicon.ordered);
    let mut temporary = budget.reserve("内容词文本", 0)?;
    for (index, entry) in entries.iter().enumerate() {
        (session.check)()?;
        budget.charge(
            "内容词标记",
            entry
                .tokens
                .len()
                .saturating_mul(size_of::<semantic::KeywordRole>() + usize::from(use_source))
                .saturating_add(size_of::<KeywordContent>()),
        )?;
        // The same unit feeds embedding export, search, clustering and keyword
        // extraction. Only the latter must ignore generated trailing features.
        let tokens = if e.unit == Unit::Document {
            let end = (lexicon.keyword_len)(entry.parent);
            entry
                .tokens
                .get(..end)
                .context("关键词原始词项数量超出文档长度")?
        } else {
            &entry.tokens[..]
        };
        excluded_grams += entry.tokens.len() - tokens.len();
        let gap_before = if use_source && !tokens.is_empty() {
            // Document tokens originate in the body, even if the embedding
            // includes a prepended title. Smaller units were re-tokenized.
            let source = if e.unit == Unit::Document {
                records[entry.parent].text
            } else {
                &entry.text
            };
            let mapping = semantic::token_boundaries(source, tokens, session.check)?;
            aligned += usize::from(mapping.aligned);
            partial += usize::from(!mapping.aligned && mapping.matched_tokens > 0);
            unmatched += tokens.len() - mapping.matched_tokens;
            gaps += mapping.gap_before.iter().filter(|&&gap| gap).count();
            mapping.gap_before
        } else {
            Vec::new()
        };
        let (mut doc, text) =
            KeywordContent::prepare_with_gaps(tokens, gap_before, tagger.role, session.check)?;
        // The role mask is indexed by the unchanged, shared token stream.
        doc.roles
            .resize(entry.tokens.len(), semantic::KeywordRole::Boundary);
        if !doc.gap_before.is_empty() {
            doc.gap_before.resize(entry.tokens.len(), true);
        }
        if !text.is_empty() {
            budget.charge("内容词向量", size_of_val(entry.vector.as_slice()))?;
            if text == entry.text {
                doc.vector.clone_from(&entry.vector);
                reused += 1;
            } else {
                temporary.grow(
                    "内容词文本",
                    text.capacity() + size_of::<Entry>() + entry.id.len(),
                )?;
                pending.push(Entry {
                    parent: index,
                    id: entry.id.clone(),
                    index: entry.index,
                    range: 0..text.len(),
                    text,
                    tokens: Cow::Borrowed(&[]),
                    vector: vec![],
                    pieces: 0,
                    weight: 0.,
                });
            }
        }
        content.push(doc);
    }
    encode(&mut pending, e, session, budget, &mut |v, _| {
        progress(v, "计算 EmbedRank 内容词向量")
    })?;
    let audit = json!({
        "tagger":tagger.name,"encoded_units":pending.len(),"reused_units":reused,
        "reporting_context":"zh_self_reference_v1",
        "windows":pending.iter().map(|e| e.pieces).sum::<usize>(),
        "window_pooling":"token_weighted_mean_l2",
        "boundaries":{
            "method": if use_source { "nfkc_lowercase_source_gaps" } else { "token_sequence" },
            "aligned_units":aligned, "partial_units":partial,
            "token_only_units":entries.len()-aligned-partial,
            "unmatched_tokens":unmatched, "gap_count":gaps,
            "excluded_appended_ngrams": excluded_grams
        }
    });
    for item in pending {
        content[item.parent].vector = item.vector;
    }
    Ok((content, audit))
}

fn budget_has_warm_headroom(budget: &semantic::Budget, spec: &textflow_models::Model) -> bool {
    let audit = budget.audit();
    let effective = [
        audit["host_budget_bytes"].as_u64(),
        audit["configured_limit_bytes"].as_u64(),
    ]
    .into_iter()
    .flatten()
    .min();
    let Some(limit) = effective else {
        return true;
    };
    let used = audit["estimate_bytes"].as_u64().unwrap_or(0);
    limit.saturating_sub(used) >= crate::runtime::warm_memory_floor(spec.bytes())
}

pub(super) fn run(
    plan: &Plan,
    e: &Embedding,
    records: &[Document<'_>],
    lexicon: Lexicon<'_>,
    session: &mut Batches<'_>,
    output: &mut Output,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let tokenize = lexicon.tokenize;
    let spec = model(&e.model)?;
    let budget = semantic::Budget::new()?;
    let vector_bytes = spec.dimensions * size_of::<f32>();
    let mut temporary = budget.reserve("向量化文本单元", 0)?;
    let (mut entries, skipped) = entries(
        e,
        records,
        tokenize,
        session.check,
        &budget,
        &mut temporary,
        vector_bytes,
    )?;
    let document_bytes = entries.len().saturating_mul(vector_bytes);
    let mut candidate_bytes = 0;
    encode(&mut entries, e, session, &budget, &mut |f, t| {
        progress(f * 0.42, t)
    })?;
    let mut rows = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        if i % 64 == 0 {
            (session.check)()?;
        }
        let doc = &records[entry.parent];
        let mut row = json!({"doc_id":doc.id,"title":doc.title,"year":doc.year,"unit_id":entry.id,
            "document_order":entry.parent+1,"vector_order":i+1,"input_source":e.source,
            "input_digest":crate::input_digest(&entry.text),"unit":e.unit,"unit_index":entry.index,"start_byte":entry.range.start,"end_byte":entry.range.end,
            "snippet":entry.text.chars().take(180).collect::<String>(),
            "model":e.model,"dimensions":spec.dimensions,"windows":entry.pieces,"token_estimate":entry.weight as u64});
        if e.export_vectors {
            row["vector"] = Value::String(serde_json::to_string(&entry.vector)?);
        }
        budget.push("文本向量结果", &mut rows, row)?;
    }
    output.tables.insert("semantic_embedding".to_owned(), rows);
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
        let mut content = vec![];
        let mut content_audit = Value::Null;
        if plan.analysis.keywords {
            let start = if plan.analysis.keyword_method == KeywordMethod::EmbedRank {
                (content, content_audit) = encode_content(
                    &entries,
                    records,
                    e,
                    &lexicon,
                    session,
                    &budget,
                    &mut |v, t| progress(0.43 + 0.08 * v, t),
                )?;
                0.51
            } else {
                0.43
            };
            let terms = semantic::candidates_for(&docs, &plan.analysis, &content, session.check)?;
            candidate_bytes = terms.len().saturating_mul(vector_bytes);
            budget.charge("候选短语向量", candidate_bytes)?;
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
                        start
                            + (0.56 - start) * ((i * 2048) as f32 + v * part.len() as f32) / total,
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
        if plan.rerank || !budget_has_warm_headroom(&budget, spec) {
            session.discard();
        } else {
            session.park();
        }
        let mut analysis = semantic::analyze_with_keywords(
            &docs,
            &plan.analysis,
            query,
            KeywordVectors {
                phrases: &phrases,
                content: &content,
            },
            session.check,
            &mut |v, s| progress(0.56 + 0.23 * v, s),
        )?;
        if !content_audit.is_null() {
            analysis.details["keywords"]["content_embedding"] = content_audit;
        }
        if plan.rerank {
            let mut ranked = rerank(
                &entries,
                &positions,
                plan,
                &analysis.tables["semantic_search"],
                session,
                &budget,
                &mut |v, s| progress(0.79 + 0.08 * v, s),
            )
            .map_err(crate::ConsumerFailure::at("semantic_rerank"))?;
            if plan.rerank_limit > 0 {
                let candidates = ranked.len();
                ranked.truncate(plan.rerank_limit);
                analysis.details["rerank"] = json!({
                    "limit":plan.rerank_limit,"candidates":candidates,"retained":ranked.len()
                });
            }
            analysis.tables.insert("semantic_rerank".into(), ranked);
            let rerank_spec = plan
                .model_for_operator("semantic_rerank")
                .and_then(|id| model(id).ok());
            if plan.research.is_some()
                && rerank_spec.is_some_and(|m| !budget_has_warm_headroom(&budget, m))
            {
                session.discard();
            } else {
                session.park();
            }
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
        if !budget_has_warm_headroom(&budget, spec) {
            session.discard();
        } else {
            session.park();
        }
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
                    group: research.group_id(record.research_group),
                }
            })
            .collect::<Vec<_>>();
        let mut report = research::analyze(&rows, &research.options, session.check, &mut |v, s| {
            progress(0.87 + 0.13 * v, s)
        })
        .map_err(crate::ConsumerFailure::at("semantic_research"))?;
        output.tables.append(&mut report.tables);
        report.details["fields"] = json!({"kind":research.kind_field,"discipline":research.discipline_field,"group":research.group_field});
        output.details["research"] = report.details;
    }
    // Both keyword methods retain one vector per distinct candidate, even
    // on a cache hit. Take the snapshot after all embedding charges.
    drop(temporary);
    let mut audit = budget.audit();
    audit["document_vector_bytes"] = json!(document_bytes);
    audit["candidate_vector_bytes"] = json!(candidate_bytes);
    output.details["embedding_budget"] = audit;
    Ok(())
}

fn rerank(
    entries: &[Entry<'_>],
    positions: &HashMap<&str, usize>,
    plan: &Plan,
    rows: &[Value],
    session: &mut Batches<'_>,
    budget: &semantic::Budget,
    progress: &mut Progress<'_>,
) -> Result<Vec<Value>> {
    let id = plan
        .model_for_operator("semantic_rerank")
        .context("未配置相关性重排模型")?;
    let model = model(id)?;
    let query = plan.query.trim();
    let length = model
        .max_tokens
        .saturating_sub(query.chars().count() + 12)
        .clamp(32, 320);
    let mut selected = Vec::new();
    for row in rows {
        let id = row["doc_id"].as_str().context("检索结果缺少文档编号")?;
        selected.push(*positions.get(id).context("找不到重排候选的正文")?);
    }
    let mut out = rows.to_vec();
    let mut best = vec![f32::NEG_INFINITY; out.len()];
    let mut winning = vec![0..0; out.len()];
    let mut windows = segments::WindowBatches::new(length, 1024, budget)?;
    let mut chunk = Vec::new();
    while windows.next(
        rows.len(),
        |i| &entries[selected[i]].text,
        session.check,
        &mut chunk,
    )? {
        let pairs = chunk
            .iter()
            .map(|(index, range)| Input {
                text: query.to_owned(),
                pair: Some(entries[selected[*index]].text[range.clone()].to_owned()),
                query: false,
            })
            .collect::<Vec<_>>();
        let scores = session.run(model, &pairs, &mut |f, msg| {
            if let Some(p) = windows.progress(f) {
                progress(p, msg)
            }
        })?;
        for ((index, range), p) in chunk.iter().zip(scores) {
            if p.truncated {
                let part = &entries[selected[*index]].text[range.clone()];
                let half = part.chars().count() / 2;
                ensure!(half > 0, "重排输入超过模型限制，请缩短查询");
                windows.retry(*index, range.start, part, half)?;
            } else if p.values[0] > best[*index] {
                best[*index] = p.values[0];
                winning[*index] = range.clone();
            }
        }
    }
    for (((row, score), range), pos) in out.iter_mut().zip(best).zip(winning).zip(selected) {
        let entry = &entries[pos];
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
