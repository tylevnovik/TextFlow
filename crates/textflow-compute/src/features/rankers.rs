//! Keyword algorithms over the selected token stream. Never read imported
//! keywords or titles here: either may hold a user's evaluation labels.
mod graph;
mod terms;

use super::{
    decimal,
    keywords::{KeywordFields, Publication},
};
use crate::{Keyword, KeywordMethod, Options, RunControl, StageRun, Tables, prepare::Prepared};
use anyhow::Result;
use foldhash::HashSet;
use rayon::prelude::*;
use serde_json::json;
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
    time::Instant,
};
use textflow_kernels::runtime;
use textflow_language::semantic::{
    KeywordRole, compact_script, is_reporting_boundary, keyword_role, token_boundaries,
};

/// Use the source only to veto unsafe joins. All ranks and positions are still
/// computed on the filtered stream, including on a preprocessing cache hit.
pub(crate) fn align_keywords(
    docs: &mut [Prepared],
    sources: &crate::language::Sources,
    control: &RunControl,
) -> Result<()> {
    let align = |(index, doc): (usize, &mut Prepared)| -> Result<()> {
        control.check()?;
        let tokens = doc.keyword_tokens();
        if tokens.len() >= 2
            && let Some(text) = sources.keyword_context(index)
        {
            let found = token_boundaries(&text, tokens, &|| control.check())?;
            if found.matched_tokens == 0 && sources.multiple_fields(index) {
                // All terms were replaced. The token-only fallback cannot
                // safely infer which of the source columns owns a join.
                doc.keyword_gaps = vec![true; tokens.len()];
                doc.keyword_gaps[0] = false;
            } else if found.matched_tokens > 0 || found.gap_before.contains(&true) {
                doc.keyword_gaps = found.gap_before;
            }
        }
        Ok(())
    };
    if docs.len() >= 4 && runtime::threads() > 1 {
        runtime::install(|| docs.par_iter_mut().enumerate().try_for_each(align))
    } else {
        docs.iter_mut().enumerate().try_for_each(align)
    }
}

// The shared lexical filter already covers English reporting verbs. Keep
// these Chinese boundaries explicit and match only whole input tokens.
const ZH_BOUNDARIES: &[&str] = &[
    "本文",
    "研究表明",
    "表明",
    "结果表明",
    "提出",
    "指出",
    "说明",
    "阐述",
    "介绍",
    "报道",
    "探讨",
    "考察",
    "发现",
    "探究",
    "分别",
    "开展",
    "进行",
    "采用",
    "利用",
    "具有",
    "包括",
    "涉及",
    "结合",
    "得到",
    "得出",
    "认为",
    "基于",
    "针对",
    "旨在",
    "随着",
    "作为",
    "从而",
    "进一步",
];

static ZH_BOUNDARY_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| ZH_BOUNDARIES.iter().copied().collect());

fn is_content(token: &str) -> bool {
    keyword_role(token) != KeywordRole::Boundary
        && (token.is_ascii() || !ZH_BOUNDARY_SET.contains(token))
}

impl KeywordMethod {
    pub(crate) fn batch(self) -> &'static str {
        match self {
            Self::Tfidf => "tfidf_keywords",
            Self::Yake => "yake_keywords",
            Self::TextRank => "textrank_keywords",
            Self::PositionRank => "positionrank_keywords",
            Self::TopicRank => "topicrank_keywords",
            Self::MultipartiteRank => "multipartiterank_keywords",
            Self::Rake => "rake_keywords",
            Self::CValue => "c_value_keywords",
            Self::NcValue => "nc_value_keywords",
            Self::Auto => unreachable!("resolve automatic selection before scoring"),
        }
    }
}

fn normalize(token: &str) -> Cow<'_, str> {
    let s = token.trim();
    if s.bytes().all(|b| !b.is_ascii_uppercase())
        && (s.is_ascii()
            || s.chars()
                .all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || c.is_lowercase()))
    {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.to_lowercase())
    }
}

fn join_terms(tokens: &[&str]) -> String {
    let mut phrase =
        String::with_capacity(tokens.iter().map(|s| s.len()).sum::<usize>() + tokens.len());
    let mut previous = None;
    for &token in tokens {
        if let Some(last) = previous
            && !(compact_script(last) && token.starts_with(compact_script))
        {
            phrase.push(' ');
        }
        phrase.push_str(token);
        previous = token.chars().next_back();
    }
    phrase
}

pub(super) fn extract(
    docs: &[Prepared],
    options: &Options,
    tables: &mut Tables,
    control: &RunControl,
) -> Result<StageRun> {
    use KeywordMethod::*;
    let clock = Instant::now();
    let method = options.keyword_method;
    let (name, score) = match method {
        TextRank => ("TextRank", "词共现图的节点权重之和"),
        PositionRank => ("PositionRank", "按出现位置加权的词图分数之和"),
        TopicRank => ("TopicRank", "短语所在主题的图排序分数"),
        MultipartiteRank => ("MultipartiteRank", "跨主题候选图的节点权重"),
        Rake => ("RAKE", "短语中各词的度与词频之比的总和"),
        CValue => ("C-Value", "结合嵌套频次与长度的术语分数"),
        NcValue => ("NC-Value", "结合 C-Value 与上下文贡献的术语分数"),
        _ => unreachable!("matrix and YAKE have dedicated paths"),
    };
    let corpus = matches!(method, CValue | NcValue);
    let graph = !matches!(method, Rake | CValue | NcValue);
    let cfg = &options.tuning;
    let mut publication = Publication::for_corpus(corpus);
    let mut empty = 0;
    let mut source_checked = 0;
    let mut gap_count = 0;
    let mut excluded_appended_ngrams = 0;
    let workers = runtime::threads();
    let rank = |doc: &Prepared| {
        control.check()?;
        let run = if graph { graph::rank } else { terms::rank };
        run(
            doc.keyword_tokens(),
            &doc.keyword_gaps,
            method,
            options.top_k_per_doc,
            cfg,
            control,
        )
    };
    // Bound scratch output independently of corpus size. Indexed collection
    // keeps input order stable even when slow documents finish last.
    for chunk in docs.chunks((workers * 8).clamp(8, 128)) {
        let rows = if chunk.len() >= 4 && workers > 1 {
            runtime::install(|| chunk.par_iter().map(rank).collect::<Result<Vec<_>>>())?
        } else {
            chunk.iter().map(rank).collect::<Result<Vec<_>>>()?
        };
        for (doc, ranked) in chunk.iter().zip(rows) {
            empty += usize::from(ranked.is_empty());
            source_checked += usize::from(!doc.keyword_gaps.is_empty());
            gap_count += doc.keyword_gaps.iter().filter(|&&gap| gap).count();
            excluded_appended_ngrams += doc.tokens.len() - doc.keyword_tokens().len();
            for (i, (term, score)) in ranked.into_iter().enumerate() {
                publication.push(
                    doc,
                    options,
                    tables,
                    (&Arc::from(term), KeywordFields::BODY),
                    decimal(score, 1_000_000.),
                    i + 1,
                );
            }
        }
    }
    control.check()?;
    publication.finish(options, tables, false);
    if corpus && options.keywords {
        let ranked = terms::project(docs, method, options.top_k_project, cfg, control)?;
        tables
            .keyword_result
            .extend(
                ranked
                    .into_iter()
                    .enumerate()
                    .map(|(i, (term, score))| Keyword {
                        scope: "project",
                        doc_id: None,
                        keyword: term.into(),
                        score: decimal(score, 1_000_000.),
                        rank: i + 1,
                        source_fields: "filtered_tokens",
                        document_count: None,
                    }),
            );
    }
    control.check()?;
    let mut run = StageRun::elapsed(clock, name, docs.len(), tables.keyword_result.len());
    run.details = json!({
        "requested_keyword_method": method, "keyword_method": method,
        "source_fields": if source_checked > 0 { json!(["filtered_tokens", "raw_text"]) } else { json!(["filtered_tokens"]) },
        "boundaries": {
            "method": "source_gaps_when_ordered",
            "reporting_context": "zh_self_reference_v1",
            "source_checked_documents": source_checked,
            "token_only_documents": docs.len() - source_checked,
            "excluded_appended_ngrams": excluded_appended_ngrams,
            "gap_count": gap_count
        },
        "score": score, "empty_documents": empty,
        "project_scoring": if corpus { "corpus" } else { cfg.project_scoring.audit_name() },
        "project_min_docs": cfg.project_min_docs, "keyword_min_chars": cfg.keyword_min_chars,
        "project_coverage_basis": if corpus { "full_corpus_occurrences" } else { "document_top_k" },
        "top_k_per_doc": options.top_k_per_doc, "top_k_project": options.top_k_project,
        "parameters": if graph { graph::parameters(method, cfg) } else { terms::parameters(method, cfg) },
    });
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_boundaries_keep_dictionary_terms_and_mixed_scripts() {
        let terms = ["  AI", "语义", "模型", "Solar Energy "].map(normalize);
        let refs: Vec<&str> = terms.iter().map(Cow::as_ref).collect();
        assert_eq!(join_terms(&refs), "ai 语义模型 solar energy");
        for stop in ["the", "of", "的", "，", "20.5"] {
            assert!(!is_content(stop), "{stop}");
        }
        for term in ["ai", "模型", "n-gram", "lithium ion"] {
            assert!(is_content(term), "{term}");
        }
    }
}
