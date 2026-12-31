//! Keep the reference query stable even on corpora without a lexical hit.
//! A correct fallback still needs a positive fusion and reranking control.
use super::{
    BGE,
    checks::doc_ids,
    rows,
    runner::{Mode, Release, Run},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) const QUERY: &str = "机器学习";

fn check_fusion(row: &Value, audit: &Value, matches: u64) -> Result<()> {
    let k = audit["rrf_constant"]
        .as_u64()
        .context("missing RRF constant")? as f64;
    let part = |weight: &str, rank: u64| -> Result<f64> {
        ensure!(rank > 0, "one-based RRF rank required");
        Ok(audit[weight].as_f64().context("missing RRF weight")? / (k + rank as f64))
    };
    let dense = part(
        "semantic_weight",
        row["semantic_rank"]
            .as_u64()
            .context("missing semantic rank")?,
    )?;
    let sparse = if row["lexical_rank"].is_null() {
        0.
    } else {
        let rank = row["lexical_rank"]
            .as_u64()
            .context("invalid lexical rank")?;
        ensure!(rank <= matches, "lexical rank beyond BM25 hits");
        part("lexical_weight", rank)?
    };
    for (key, expected) in [
        ("semantic_contribution", dense),
        ("lexical_contribution", sparse),
        ("score", dense + sparse),
    ] {
        ensure!(
            row[key]
                .as_f64()
                .is_some_and(|n| (n - expected).abs() <= 1e-12),
            "incorrect RRF {key}"
        );
    }
    Ok(())
}

fn check(tables: &Value, audit: &Value, query: &str, require_hit: bool) -> Result<u64> {
    let matches = audit["lexical_matches"]
        .as_u64()
        .context("missing BM25 match count")?;
    let method = if matches > 0 { "bm25_rrf" } else { "cosine" };
    ensure!(
        audit["hybrid_requested"] == true && audit["method"] == method && audit["query"] == query,
        "hybrid retrieval audit"
    );
    ensure!(
        !require_hit || matches > 0,
        "expected a BM25 hit for the positive control"
    );
    let hits = rows(tables, "semantic_search")?;
    let ranked = rows(tables, "semantic_rerank")?;
    let candidates = doc_ids(hits)?;
    ensure!(
        ranked.len() == 5
            && hits.len() == 5
            && candidates.len() == 5
            && doc_ids(ranked)? == candidates,
        "rerank candidates"
    );
    for (i, row) in hits.iter().enumerate() {
        ensure!(
            row["search_method"] == method
                && row["query"] == query
                && row["rank"] == i + 1
                && row["hybrid_requested"] == true
                && row["lexical_matches"] == matches,
            "inconsistent search rows"
        );
        if matches == 0 {
            ensure!(
                row["fallback_reason"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                    && row["lexical_rank"].is_null()
                    && row["lexical_score"].as_f64() == Some(0.)
                    && row["score"].is_number()
                    && row["score"] == row["similarity"]
                    && row["semantic_rank"] == i + 1,
                "BM25 miss must preserve cosine scores and ranks and explain the fallback"
            );
        } else {
            ensure!(
                row["fallback_reason"].is_null(),
                "unexpected hybrid fallback"
            );
            check_fusion(row, audit, matches)?;
        }
    }
    let mut previous = f64::INFINITY;
    for row in ranked {
        let score = row["rerank_logit"]
            .as_f64()
            .context("missing rerank logit")?;
        ensure!(score.is_finite() && score <= previous, "rerank ordering");
        previous = score;
    }
    Ok(matches)
}

pub(super) fn verify(
    app: &mut Release<'_>,
    docs: &[Value],
    tables: &Value,
    audit: &Value,
) -> Result<()> {
    // Keep expecting hits on the original benchmark. Only a different corpus
    // can exercise the additional, explicitly identified miss case.
    let mut texts = docs.iter().filter_map(|d| d["raw_text"].as_str());
    let exact = texts.clone().any(|s| s.contains(QUERY));
    let hits = check(tables, audit, QUERY, exact)?;
    app.runs["zh_all"]["lexical_matches"] = hits.into();
    if hits != 0 {
        return Ok(());
    }

    let query: String = texts
        .find(|s| !s.trim().is_empty())
        .context("missing control source")?
        .trim()
        .chars()
        .take(48)
        .collect();
    let plan = json!({
        "embedding":{"model":BGE},
        "analysis":{"search":true,"hybrid":true,"top_k":5},
        "query":query,"rerank":true
    });
    let Run { tables, details } = app.run("zh_hybrid_control", docs, &plan, None, Mode::Input)?;
    let matches = check(&tables, &details["analysis"]["search"], &query, true)?;
    app.runs["zh_hybrid_control"]["lexical_matches"] = matches.into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(matches: u64) -> (Value, Value) {
        let method = if matches > 0 { "bm25_rrf" } else { "cosine" };
        let audit = json!({"query":QUERY, "hybrid_requested":true, "method":method, "lexical_matches":matches,
              "rrf_constant":60,"semantic_weight":1.0,"lexical_weight":1.0});
        let mut hits = vec![];
        let mut rerank = vec![];
        for rank in 1..=5 {
            let id = rank.to_string();
            let cosine = 1.0 / f64::from(rank);
            let dense = 1.0 / (60. + f64::from(rank));
            let lexical = (rank as u64 <= matches).then_some(rank);
            let sparse = lexical.map_or(0., |_| dense);
            let score = if matches == 0 { cosine } else { dense + sparse };
            hits.push(json!({
                "doc_id":id, "query":QUERY, "rank":rank, "semantic_rank":rank,
                "score":score, "similarity":cosine, "search_method":method,
                "hybrid_requested":true,"lexical_matches":matches,"lexical_score":0.0,
                "lexical_rank":lexical, "fallback_reason": (matches == 0).then_some("No matches"),
                "semantic_contribution":(matches>0).then_some(dense),
                "lexical_contribution":(matches>0).then_some(sparse)
            }));
            rerank.push(json!({"doc_id":id, "rerank_logit":cosine}));
        }
        (
            json!({"semantic_search":hits,"semantic_rerank":rerank}),
            audit,
        )
    }

    #[test]
    fn accepting_a_miss_does_not_satisfy_the_required_hybrid_control() -> Result<()> {
        let (tables, audit) = results(0);
        assert_eq!(check(&tables, &audit, QUERY, false)?, 0);
        assert!(check(&tables, &audit, QUERY, true).is_err());
        for (key, value) in [
            ("fallback_reason", Value::Null),
            ("semantic_rank", json!(5)),
            ("score", json!(0.8)),
            ("lexical_score", json!(0.2)),
            ("hybrid_requested", json!(false)),
        ] {
            let mut changed = tables.clone();
            changed["semantic_search"][0][key] = value;
            assert!(check(&changed, &audit, QUERY, false).is_err(), "{key}");
        }
        Ok(())
    }

    #[test]
    fn rows_must_match_the_query_method_and_reranked_candidates() -> Result<()> {
        let (tables, mut audit) = results(2);
        assert_eq!(check(&tables, &audit, QUERY, true)?, 2);
        assert!(check(&tables, &audit, "other", true).is_err());
        for (key, value) in [("doc_id", json!("3")), ("rerank_logit", json!(5.0))] {
            let mut changed = tables.clone();
            changed["semantic_rerank"][1][key] = value;
            assert!(check(&changed, &audit, QUERY, true).is_err(), "{key}");
        }
        for (key, value) in [
            ("semantic_contribution", json!(0.)),
            ("score", json!(0.5)),
            ("lexical_rank", json!(3)),
        ] {
            let mut changed = tables.clone();
            changed["semantic_search"][0][key] = value;
            assert!(check(&changed, &audit, QUERY, true).is_err(), "{key}");
        }
        audit["method"] = json!("cosine");
        assert!(check(&tables, &audit, QUERY, false).is_err());
        Ok(())
    }
}
