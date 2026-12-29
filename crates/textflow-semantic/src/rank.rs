use super::{
    Check, Document, Options, Query,
    index::{Graph, Hit},
    matrix::Unit,
};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// A union of directed top-K lists. No global set of document pairs is needed:
/// if a reverse edge exists, only the lower document index emits the pair.
pub(super) fn edges(
    docs: &[Document<'_>],
    graph: &Graph,
    o: &Options,
    tables: &mut BTreeMap<String, Vec<Value>>,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<()> {
    let mut near = Vec::new();
    let mut duplicates = Vec::new();
    let near_k = o.neighbor_k();
    let duplicate_k = o.duplicate_k();
    let width = near_k.max(duplicate_k);
    for (id, edges) in graph.iter().enumerate() {
        if id % 128 == 0 {
            check()?;
        }
        for (i, hit) in edges.iter().take(width).enumerate() {
            let network = i < near_k && hit.score >= o.min_similarity;
            let duplicate = i < duplicate_k && hit.score >= o.duplicate_threshold;
            if !network && !duplicate {
                break;
            }
            let reverse_rank = graph[hit.id]
                .iter()
                .take(width)
                .position(|v| v.id == id)
                .map(|r| r + 1);
            // A reverse hit can exist only in the wider list. Never let it
            // suppress a one-way edge in the narrower output.
            for (include, limit, label, rows) in [
                (network, near_k, "语义近邻关系", &mut near),
                (duplicate, duplicate_k, "疑似重复关系", &mut duplicates),
            ] {
                let back = reverse_rank.filter(|&r| r <= limit);
                if !include || (hit.id < id && back.is_some()) {
                    continue;
                }
                let (a, b, ra, rb) = if id < hit.id {
                    (id, hit.id, Some(i + 1), back)
                } else {
                    (hit.id, id, back, Some(i + 1))
                };
                budget.push(
                    label,
                    rows,
                    json!({
                        "source_doc_id":docs[a].id, "target_doc_id":docs[b].id,
                        "source_title":docs[a].title, "target_title":docs[b].title,
                        "similarity":hit.score, "source_rank":ra,"target_rank":rb,
                    }),
                )?;
            }
        }
    }
    if o.neighbors {
        tables.insert("semantic_neighbors".to_owned(), near);
    }
    if o.duplicates {
        tables.insert("semantic_duplicates".to_owned(), duplicates);
    }
    Ok(())
}

pub(super) const K1: f64 = 1.2;
pub(super) const B: f64 = 0.75;
pub(super) const RRF: usize = 60;

pub(super) fn default_k1(v: &f64) -> bool {
    *v == K1
}
pub(super) fn default_b(v: &f64) -> bool {
    *v == B
}
pub(super) fn default_rrf(v: &usize) -> bool {
    *v == RRF
}
pub(super) fn default_weight(v: &f64) -> bool {
    *v == 1.
}

impl Options {
    pub(crate) fn validate_fusion(&self) -> Result<()> {
        ensure!(
            (0.0..=100.).contains(&self.bm25_k1) && (0.0..=1.).contains(&self.bm25_b),
            "BM25 词频系数 k1 须在 0 至 100 之间，长度系数 b 须在 0 至 1 之间"
        );
        ensure!(self.rrf_constant <= 1000, "排名融合常数须在 0 至 1000 之间");
        ensure!(
            (0.0..=100.).contains(&self.semantic_weight)
                && (0.0..=100.).contains(&self.lexical_weight)
                && (!self.hybrid || self.semantic_weight + self.lexical_weight > 0.),
            "检索权重须在 0 至 100 之间，开启融合时请至少保留一个正权重"
        );
        Ok(())
    }
}

fn bm25(
    docs: &[Document<'_>],
    terms: &[String],
    options: &Options,
    check: &Check<'_>,
) -> Result<Vec<f64>> {
    let (k1, b) = (options.bm25_k1, options.bm25_b);
    // Exact tokens, including case and any user-selected punctuation. Preserve
    // first-appearance order for deterministic accumulation of floating scores.
    let mut index = HashMap::new();
    for term in terms.iter().filter(|t| !t.trim().is_empty()) {
        let id = index.len();
        index.entry(term.as_str()).or_insert(id);
    }
    let mut touched = Vec::new();
    let mut counts = vec![0usize; index.len()];
    let mut df = vec![0usize; index.len()];
    let mut n_tokens = 0.;
    for (i, doc) in docs.iter().enumerate() {
        if i % 256 == 0 {
            check()?;
        }
        n_tokens += doc.tokens.len() as f64;
        for (position, token) in doc.tokens.iter().enumerate() {
            if position > 0 && position.is_multiple_of(4096) {
                check()?;
            }
            if let Some(&j) = index.get(token.as_str())
                && counts[j] != i + 1
            {
                counts[j] = i + 1;
                df[j] += 1;
            }
        }
    }
    let n = docs.len() as f64;
    let mean = (n_tokens / n.max(1.)).max(f64::MIN_POSITIVE);
    let idf: Vec<_> = df
        .into_iter()
        .map(|v| ((n + 1.) / (v as f64 + 0.5)).ln())
        .collect();
    counts.fill(0);
    let mut scores = Vec::with_capacity(docs.len());
    for (i, doc) in docs.iter().enumerate() {
        if i % 256 == 0 {
            check()?;
        }
        for (position, token) in doc.tokens.iter().enumerate() {
            if position > 0 && position.is_multiple_of(4096) {
                check()?;
            }
            if let Some(&j) = index.get(token.as_str()) {
                if counts[j] == 0 {
                    touched.push(j);
                }
                counts[j] += 1;
            }
        }
        let length = k1 * (1. - b + b * doc.tokens.len() as f64 / mean);
        let mut score = 0.;
        for j in touched.drain(..) {
            let tf = std::mem::take(&mut counts[j]) as f64;
            score += idf[j] * tf * (k1 + 1.) / (tf + length);
        }
        scores.push(score);
    }
    Ok(scores)
}

pub(super) fn search(
    docs: &[Document<'_>],
    matrix: &[Unit<'_>],
    options: &Options,
    query: Query<'_>,
    check: &Check<'_>,
) -> Result<(Vec<Value>, Value)> {
    ensure!(!query.text.trim().is_empty(), "请输入语义检索内容");
    ensure!(
        docs.is_empty() || query.vector.len() == matrix[0].row.len(),
        "检索向量和文档向量的维数不同"
    );
    let q = Unit::new(query.vector, "检索文本")?;
    let mut dense = Vec::with_capacity(docs.len());
    for block in matrix.chunks(2048) {
        check()?;
        let scores: Vec<_> = block.par_iter().map(|u| u.similarity(q)).collect();
        dense.extend(scores);
    }
    let lexical = if options.hybrid {
        bm25(docs, query.tokens, options, check)?
    } else {
        vec![0.; docs.len()]
    };
    let mut lexical_rank = vec![None; docs.len()];
    let mut dense_rank = vec![0usize; docs.len()];
    let mut order: Vec<usize> = (0..docs.len()).filter(|&i| lexical[i] > 0.).collect();
    let matches = order.len();
    order.sort_unstable_by(|&a, &b| lexical[b].total_cmp(&lexical[a]).then(a.cmp(&b)));
    for (r, &i) in order.iter().enumerate() {
        lexical_rank[i] = Some(r + 1);
    }
    order.clear();
    order.extend(0..docs.len());
    order.sort_unstable_by(|&a, &b| {
        Hit {
            id: b,
            score: dense[b],
        }
        .cmp(&Hit {
            id: a,
            score: dense[a],
        })
    });
    for (r, &i) in order.iter().enumerate() {
        dense_rank[i] = r + 1;
    }
    let hybrid = options.hybrid && matches > 0;
    let method = if hybrid { "bm25_rrf" } else { "cosine" };
    let fallback = options.hybrid && matches == 0;
    let contribution = |weight: f64, rank: usize| weight / (options.rrf_constant + rank) as f64;
    let semantic_part = |i: usize| contribution(options.semantic_weight, dense_rank[i]);
    let lexical_part =
        |i: usize| lexical_rank[i].map_or(0., |r| contribution(options.lexical_weight, r));
    let fused = |i: usize| {
        if hybrid {
            semantic_part(i) + lexical_part(i)
        } else {
            dense[i] as f64
        }
    };
    if hybrid {
        check()?;
        order.sort_unstable_by(|&a, &b| {
            fused(b)
                .total_cmp(&fused(a))
                .then(dense_rank[a].cmp(&dense_rank[b]))
        });
    }
    let rows = order
        .into_iter()
        // Keep lexical and semantic ranks relative to the full corpus.
        // The threshold applies to cosine even when the final score is RRF.
        .filter(|&i| dense[i] >= options.search_min_similarity)
        .take(options.search_k())
        .enumerate()
        .map(|(r, i)| {
            json!({
                "doc_id":docs[i].id,"title":docs[i].title,"rank":r+1,"score":fused(i),
                "similarity":dense[i],"lexical_score":lexical[i],"semantic_rank":dense_rank[i],
                "lexical_rank":lexical_rank[i],"query":query.text,
                "search_method":method,
                "score_label": if hybrid {"排名融合分（RRF）"} else {"余弦相似度"},
                "fallback_reason":fallback.then_some("BM25 无命中，回退到余弦相似度"),
                "hybrid_requested":options.hybrid,"lexical_matches":matches,
                "bm25_k1":options.hybrid.then_some(options.bm25_k1),
                "bm25_b":options.hybrid.then_some(options.bm25_b),
                "rrf_constant":options.hybrid.then_some(options.rrf_constant),
                "semantic_weight":options.hybrid.then_some(options.semantic_weight),
                "lexical_weight":options.hybrid.then_some(options.lexical_weight),
                "semantic_contribution":hybrid.then(|| semantic_part(i)),
                "lexical_contribution":hybrid.then(|| lexical_part(i)),
            })
        })
        .collect();
    Ok((
        rows,
        json!({
            "method":method,"query":query.text,"approximate":false,
            "hybrid_requested":options.hybrid, "lexical_matches":matches,
            "k1":options.bm25_k1, "b":options.bm25_b, "rrf_constant":options.rrf_constant,
            "semantic_weight":options.semantic_weight,"lexical_weight":options.lexical_weight,
            "min_similarity":options.search_min_similarity, "top_k":options.search_k(),
        }),
    ))
}
