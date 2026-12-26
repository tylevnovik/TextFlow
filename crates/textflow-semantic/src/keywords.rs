//! KeyBERT-style phrase extraction. Both the pre-inference candidate list
//! and post-inference ranking run the exact same token-window enumeration.
use super::{Check, Document, Options, matrix::Unit};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug)]
struct Phrase {
    term: String,
    first: usize,
    tf: usize,
}

fn compact(c: char) -> bool {
    matches!(c as u32,0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af
        |0x3040..=0x30ff|0x31f0..=0x31ff)
}

fn local(
    tokens: &[String],
    limit: usize,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<Vec<Phrase>> {
    let mut space = budget.reserve("单篇候选短语", 0)?;
    let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
    for (i, _) in tokens.iter().enumerate() {
        if i % 2048 == 0 {
            check()?;
        }
        let mut text = String::new();
        let mut end = None;
        for raw in tokens[i..].iter().take(3) {
            let token = raw.trim();
            if token.is_empty() || token.len() > 512 || !token.chars().any(char::is_alphanumeric) {
                break;
            }
            let first = token.chars().next().expect("nonempty token");
            if let Some(last) = end
                && !(compact(last) && compact(first))
            {
                text.push(' ');
            }
            text.push_str(token);
            if text.len() > 512 {
                break;
            }
            end = token.chars().next_back();
            if text.chars().any(char::is_alphabetic) {
                if let Some(entry) = counts.get_mut(text.as_str()) {
                    entry.1 += 1;
                } else {
                    space.grow("单篇候选短语", text.len() + 128)?;
                    counts.insert(text.clone(), (i, 1));
                }
            }
        }
    }
    let mut pool: Vec<_> = counts
        .into_iter()
        .map(|(term, (first, tf))| Phrase { term, tf, first })
        .collect();
    let order = |a: &Phrase, b: &Phrase| {
        b.tf.cmp(&a.tf)
            .then(a.first.cmp(&b.first))
            .then(a.term.cmp(&b.term))
    };
    if pool.len() > limit {
        pool.select_nth_unstable_by(limit, order);
        pool.truncate(limit);
    }
    pool.sort_unstable_by(order);
    Ok(pool)
}

pub(super) fn vector_cost(term: &str, dim: usize) -> usize {
    dim.saturating_mul(size_of::<f32>())
        .saturating_add(term.len().saturating_mul(2))
        .saturating_add(192)
}

/// Generate a stable deduplicated list for batched *document-mode* encoding.
/// The exact tokens must be passed again to [crate::analyze].
pub fn candidates(docs: &[Document<'_>], limit: usize, check: &Check<'_>) -> Result<Vec<String>> {
    ensure!(
        (1..=256).contains(&limit),
        "每篇短语候选上限须在 1 至 256 之间"
    );
    let mut unique = BTreeSet::new();
    let budget = super::budget::Budget::new()?;
    check()?;
    for doc in docs {
        check()?;
        for p in local(doc.tokens, limit, &budget, check)? {
            let cost = vector_cost(&p.term, doc.vector.len());
            if unique.insert(p.term) {
                budget.charge("候选短语向量", cost)?;
            }
        }
    }
    Ok(unique.into_iter().collect())
}

pub(super) fn rank(
    docs: &[Document<'_>],
    matrix: &[Unit<'_>],
    options: &Options,
    phrases: &BTreeMap<String, Vec<f32>>,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<(Vec<Value>, Value)> {
    let mut output = Vec::new();
    let mut empty = 0_usize;
    let mut compared = 0_usize;
    let mut vectors = HashMap::new();
    for (i, doc) in docs.iter().enumerate() {
        check()?;
        let mut scored = Vec::new();
        for phrase in local(doc.tokens, options.candidate_limit, budget, check)? {
            let (text, row) = phrases
                .get_key_value(phrase.term.as_str())
                .with_context(|| format!("文档 {} 的短语“{}”缺少向量", doc.id, phrase.term))?;
            ensure!(
                row.len() == doc.vector.len(),
                "文档 {} 的短语“{}”向量维数不一致",
                doc.id,
                text
            );
            let unit = match vectors.entry(text.as_str()) {
                std::collections::hash_map::Entry::Occupied(v) => *v.get(),
                std::collections::hash_map::Entry::Vacant(v) => *v.insert(Unit::new(row, text)?),
            };
            scored.push((phrase, matrix[i].similarity(unit)));
        }
        if scored.is_empty() {
            empty += 1;
        }
        compared += scored.len();
        // Stable ties preserve frequency / position / term ordering.
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (r, (v, score)) in scored.into_iter().take(options.keyword_k).enumerate() {
            budget.push(
                "语义关键词",
                &mut output,
                json!({
                    "doc_id":doc.id,"title":doc.title,"rank":r+1,
                    "term":v.term,"score":score,"tf":v.tf,
                }),
            )?;
        }
    }
    Ok((
        output,
        json!({"method":"document_phrase_cosine","ngrams":[1,2,3],
        "unique_candidates":vectors.len(), "comparisons":compared,
        "empty_documents":empty,"candidate_limit":options.candidate_limit,
        "keyword_k":options.keyword_k}),
    ))
}
