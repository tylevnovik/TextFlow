//! KeyBERT-style and EmbedRank phrase extraction. Use identical enumeration
//! before and after inference, retaining only one document's pool at a time.
use super::{Check, Document, KeywordMethod, KeywordRole, Options, matrix::Unit};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug)]
struct Phrase {
    term: String,
    first: usize,
    tf: usize,
    full_span: bool,
}

/// Parallel to one document's original tokens. The vector encodes the
/// content-only text, leaving other analyses' document vectors untouched.
#[derive(Debug, Default)]
pub struct KeywordContent {
    pub roles: Vec<KeywordRole>,
    pub vector: Vec<f32>,
    /// Empty for token-only callers, otherwise parallel to `roles`. Never
    /// affects the independently encoded reference or the original tokens.
    pub gap_before: Vec<bool>,
}

/// The phrase map is shared across documents. Only EmbedRank requires
/// the additional document-aligned content views.
pub struct KeywordVectors<'a> {
    pub phrases: &'a BTreeMap<String, Vec<f32>>,
    pub content: &'a [KeywordContent],
}

/// Han and kana normally join without an inter-word space.
pub fn compact_script(c: char) -> bool {
    matches!(c as u32,0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af
        |0x3040..=0x30ff|0x31f0..=0x31ff)
}

fn append(text: &mut String, token: &str) {
    if let Some(last) = text.chars().next_back()
        && !(compact_script(last) && token.starts_with(compact_script))
    {
        text.push(' ');
    }
    text.push_str(token);
}

impl KeywordContent {
    /// Keep the original sequence and repetition for the denoised document,
    /// but keep boundaries in the token-aligned roles for phrase extraction.
    /// Encode the returned string with the document encoder into `vector`.
    pub fn prepare(
        tokens: &[String],
        tag: &dyn Fn(&str) -> KeywordRole,
        check: &Check<'_>,
    ) -> Result<(Self, String)> {
        Self::prepare_with_gaps(tokens, Vec::new(), tag, check)
    }

    /// Prepare with optional source alignment. A gap shields both phrase
    /// enumeration and contextual interpretation from removed input.
    pub fn prepare_with_gaps(
        tokens: &[String],
        gap_before: Vec<bool>,
        tag: &dyn Fn(&str) -> KeywordRole,
        check: &Check<'_>,
    ) -> Result<(Self, String)> {
        ensure!(
            gap_before.is_empty() || gap_before.len() == tokens.len(),
            "内容词与原文边界数量不一致。"
        );
        let mut text = String::new();
        let mut roles = Vec::with_capacity(tokens.len());
        let mut has_head = false;
        for (i, raw) in tokens.iter().enumerate() {
            if i % 2048 == 0 {
                check()?;
            }
            let token = raw.trim();
            let role = if token.is_empty()
                || token.len() > 512
                || super::is_reporting_boundary(tokens, &gap_before, i)
            {
                KeywordRole::Boundary
            } else {
                tag(token)
            };
            roles.push(role);
            if role != KeywordRole::Boundary {
                append(&mut text, token);
                has_head |= role == KeywordRole::Head;
            }
        }
        if !has_head {
            // No valid noun phrase. Skip inference rather than sending an
            // empty string or substituting the original document vector.
            text = String::new();
        }
        Ok((
            Self {
                roles,
                gap_before,
                ..Default::default()
            },
            text,
        ))
    }
}

fn local(
    tokens: &[String],
    content: Option<&KeywordContent>,
    limit: usize,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<Vec<Phrase>> {
    let mut space = budget.reserve("单篇候选短语", 0)?;
    let mut counts: HashMap<String, (usize, usize, bool)> = HashMap::new();
    let roles = content.map(|c| c.roles.as_slice());
    let gaps = content.map_or(&[][..], |c| c.gap_before.as_slice());
    ensure!(
        gaps.is_empty() || gaps.len() == tokens.len(),
        "EmbedRank 原文边界与词项数量不一致"
    );
    let gap = |index| gaps.get(index) == Some(&true);
    if let Some(tags) = roles {
        ensure!(tags.len() == tokens.len(), "EmbedRank 词性与词项数量不一致");
    }
    let width = if roles.is_some() { 4 } else { 3 };
    let mut text = String::new();
    for (i, _) in tokens.iter().enumerate() {
        if i % 2048 == 0 {
            check()?;
        }
        text.clear();
        let mut noun = false;
        let mut has_alpha = false;
        for (offset, raw) in tokens[i..].iter().take(width).enumerate() {
            if offset > 0 && gap(i + offset) {
                break;
            }
            let token = raw.trim();
            if token.is_empty() || token.len() > 512 || !token.chars().any(char::is_alphanumeric) {
                break;
            }
            if let Some(tags) = roles {
                match tags[i + offset] {
                    KeywordRole::Boundary => break,
                    KeywordRole::Modifier if noun => break,
                    KeywordRole::Modifier => {}
                    KeywordRole::Head => noun = true,
                }
            }
            append(&mut text, token);
            if text.len() > 512 {
                break;
            }
            has_alpha |= token.chars().any(char::is_alphabetic);
            if (roles.is_none() || noun) && has_alpha {
                let full_span = roles.is_some_and(|tags| {
                    (i == 0
                        || gap(i)
                        || tags[i - 1] == KeywordRole::Boundary
                        || (tags[i] == KeywordRole::Modifier && tags[i - 1] == KeywordRole::Head))
                        && (gap(i + offset + 1)
                            || tags.get(i + offset + 1) != Some(&KeywordRole::Head))
                });
                if let Some(entry) = counts.get_mut(text.as_str()) {
                    entry.1 += 1;
                    entry.2 |= full_span;
                } else {
                    space.grow("单篇候选短语", text.len() + 128)?;
                    counts.insert(text.clone(), (i, 1, full_span));
                }
            }
        }
    }
    let mut pool: Vec<_> = counts
        .into_iter()
        .map(|(term, (first, tf, full_span))| Phrase {
            term,
            tf,
            first,
            full_span,
        })
        .collect();
    let order = |a: &Phrase, b: &Phrase| {
        b.tf.cmp(&a.tf)
            .then(b.full_span.cmp(&a.full_span))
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
    candidates_for(
        docs,
        &Options {
            candidate_limit: limit,
            ..Options::default()
        },
        &[],
        check,
    )
}

fn validate_content(
    docs: &[Document<'_>],
    options: &Options,
    content: &[KeywordContent],
) -> Result<()> {
    let expected = if options.keyword_method == KeywordMethod::EmbedRank {
        docs.len()
    } else {
        0
    };
    ensure!(
        content.len() == expected,
        "EmbedRank 需要为每个文本单元提供内容词及其单独编码的向量"
    );
    Ok(())
}

pub fn candidates_for(
    docs: &[Document<'_>],
    options: &Options,
    content: &[KeywordContent],
    check: &Check<'_>,
) -> Result<Vec<String>> {
    options.validate_keywords()?;
    let limit = options.candidate_limit;
    let mut unique = BTreeSet::new();
    let budget = super::budget::Budget::new()?;
    check()?;
    validate_content(docs, options, content)?;
    let pools: Vec<Vec<Phrase>> = if docs.len() >= 16 && rayon::current_num_threads() > 1 {
        docs.par_iter()
            .enumerate()
            .map(|(i, doc)| {
                check()?;
                local(doc.tokens, content.get(i), limit, &budget, check)
            })
            .collect::<Result<_>>()?
    } else {
        docs.iter()
            .enumerate()
            .map(|(i, doc)| {
                check()?;
                local(doc.tokens, content.get(i), limit, &budget, check)
            })
            .collect::<Result<_>>()?
    };
    for (doc, pool) in docs.iter().zip(pools) {
        for p in pool {
            let cost = vector_cost(&p.term, doc.vector.len());
            if unique.insert(p.term) {
                budget.charge("候选短语向量", cost)?;
            }
        }
    }
    Ok(unique.into_iter().collect())
}

struct Scored<'a> {
    phrase: Phrase,
    vector: Unit<'a>,
    relevance: f32,
    redundancy: f32,
}

impl Scored<'_> {
    fn marginal(&self, lambda: f64) -> f64 {
        lambda * f64::from(self.relevance) - (1. - lambda) * f64::from(self.redundancy)
    }
}

/// Greedy MMR on raw cosines. Start with the most relevant phrase. Each
/// remaining item keeps the maximum cosine to previous choices, so there
/// is no square candidate matrix and no pair is evaluated twice.
fn diversify(
    pool: &mut Vec<Scored<'_>>,
    k: usize,
    lambda: f64,
    check: &Check<'_>,
) -> Result<usize> {
    if lambda == 1. {
        // Ordering is already final. Compute redundancy only for output rows.
        pool.truncate(k);
    }
    let mut comparisons = 0;
    for next in 1..k.min(pool.len()) {
        check()?;
        let last = pool[next - 1].vector;
        let mut best = next;
        let mut value = f64::NEG_INFINITY;
        let rest = &mut pool[next..];
        let (pairs, rem) = rest.as_chunks_mut::<2>();
        for (pi, pair) in pairs.iter_mut().enumerate() {
            let (sa, sb) = last.similarity_2(pair[0].vector, pair[1].vector);
            for (sub, (item, sim)) in pair.iter_mut().zip([sa, sb]).enumerate() {
                item.redundancy = if next == 1 {
                    sim
                } else {
                    item.redundancy.max(sim)
                };
                let score = item.marginal(lambda);
                if score > value {
                    value = score;
                    best = next + pi * 2 + sub;
                }
                comparisons += 1;
            }
        }
        if let Some(item) = rem.first_mut() {
            let sim = item.vector.similarity(last);
            item.redundancy = if next == 1 {
                sim
            } else {
                item.redundancy.max(sim)
            };
            let score = item.marginal(lambda);
            if score > value {
                best = next + pairs.len() * 2;
            }
            comparisons += 1;
        }
        // Keep remaining candidates in relevance order for deterministic ties.
        pool[next..=best].rotate_right(1);
    }
    Ok(comparisons)
}

pub(super) fn rank(
    docs: &[Document<'_>],
    matrix: &[Unit<'_>],
    options: &Options,
    inputs: KeywordVectors<'_>,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<(Vec<Value>, Value)> {
    let KeywordVectors { phrases, content } = inputs;
    validate_content(docs, options, content)?;
    let mut output = Vec::new();
    let mut empty = 0_usize;
    let mut compared = 0_usize;
    let mut vectors = HashMap::new();
    let mut pairwise = 0_usize;
    let mut filtered = 0_usize;
    let mut retained = 0_usize;
    for (i, doc) in docs.iter().enumerate() {
        check()?;
        let pool = local(
            doc.tokens,
            content.get(i),
            options.candidate_limit,
            budget,
            check,
        )?;
        if let Some(c) = content.get(i) {
            let tags = &c.roles;
            let skipped = tags.iter().filter(|&&t| t == KeywordRole::Boundary).count();
            filtered += skipped;
            retained += tags.len() - skipped;
        }
        if pool.is_empty() {
            empty += 1;
            continue;
        }
        let reference = if let Some(c) = content.get(i) {
            ensure!(
                c.vector.len() == doc.vector.len(),
                "文档 {} 的内容词向量维数不一致",
                doc.id
            );
            Unit::new(&c.vector, doc.id)?
        } else {
            matrix[i]
        };
        let mut scored = Vec::with_capacity(pool.len());
        for phrase in pool {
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
            scored.push(Scored {
                phrase,
                vector: unit,
                relevance: reference.similarity(unit),
                redundancy: 0.,
            });
        }
        compared += scored.len();
        scored.sort_by(|a, b| b.relevance.total_cmp(&a.relevance));
        if options.mmr {
            pairwise += diversify(&mut scored, options.keyword_k, options.mmr_lambda, check)?;
        }
        for (r, v) in scored.into_iter().take(options.keyword_k).enumerate() {
            let mut row = json!({
                "doc_id":doc.id,"title":doc.title,"rank":r+1,
                "term":v.phrase.term,"score":v.relevance,"tf":v.phrase.tf,
            });
            if options.mmr {
                row["max_similarity"] = json!(v.redundancy);
                row["mmr_score"] = json!(v.marginal(options.mmr_lambda));
            }
            budget.push("语义关键词", &mut output, row)?;
        }
    }
    let mut audit = json!({"method":"document_phrase_cosine","ngrams":[1,2,3],
        "unique_candidates":vectors.len(), "comparisons":compared,
        "empty_documents":empty,"candidate_limit":options.candidate_limit,
        "keyword_k":options.keyword_k});
    if options.keyword_method == KeywordMethod::EmbedRank {
        audit["method"] = json!("embedrank");
        audit["ngrams"] = json!([1, 2, 3, 4]);
        audit["candidate_rule"] = json!("modifier* head+");
        audit["reference"] = json!("ordered_content_tokens");
        audit["retained_tokens"] = json!(retained);
        audit["filtered_tokens"] = json!(filtered);
    }
    if options.keyword_method == KeywordMethod::EmbedRank || options.mmr {
        audit["keyword_method"] = json!(options.keyword_method);
        audit["mmr"] = json!(options.mmr);
    }
    if options.mmr {
        audit["mmr_lambda"] = json!(options.mmr_lambda);
        audit["mmr_metric"] = json!("cosine");
        audit["mmr_comparisons"] = json!(pairwise);
    }
    Ok((output, audit))
}
