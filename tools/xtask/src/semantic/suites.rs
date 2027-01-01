use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::{
    BGE, E5, INT8, OPERATIONS, RESEARCH, check_entity_offsets,
    checks::{doc_ids, vector},
    cosine, retrieval, rows,
    runner::{Mode, Release, Run},
};

pub(super) fn cache(app: &mut Release<'_>, docs: &[Value]) -> Result<()> {
    let mut titles = docs[..32].to_vec();
    for doc in &mut titles {
        doc["raw_text"] = doc["title"]
            .as_str()
            .context("expected titles for cache test")?
            .into();
    }
    let mut changed = titles.clone();
    changed[0]["raw_text"] = docs[0]["raw_text"]
        .as_str()
        .context("missing raw text")?
        .chars()
        .take(220)
        .collect::<String>()
        .into();
    let flags = || Mode::Flags(&["--embed", BGE, "--search", "battery materials"]);
    let before = app
        .run("fp32", &titles, &Value::Null, Some("zh"), flags())?
        .tables;
    let warm = app
        .run("fp32_warm", &titles, &Value::Null, Some("zh"), flags())?
        .tables;
    let after = app
        .run("fp32_one_edit", &changed, &Value::Null, Some("zh"), flags())?
        .tables;
    ensure!(
        before == warm && !rows(&before, "semantic_search")?.is_empty(),
        "FP32 repeat or search"
    );
    let count = app.runs["fp32"]["batches"]["inferred"]
        .as_u64()
        .context("missing FP32 count")?;
    ensure!(
        count > 0 && app.runs["fp32_warm"]["batches"]["cache_hits"] == count,
        "FP32 warm cache"
    );
    let edit = &app.runs["fp32_one_edit"]["batches"];
    ensure!(
        edit["inferred"] == 1 && edit["cache_hits"] == count - 1,
        "one changed FP32 title"
    );
    let prev = rows(&before, "semantic_embedding")?;
    let next = rows(&after, "semantic_embedding")?;
    ensure!(
        prev[0]["vector"] != next[0]["vector"] && prev[1..] == next[1..],
        "stale or unstable cache"
    );

    let flags = || Mode::Flags(&["--embed", INT8]);
    app.run("int8", &titles, &Value::Null, Some("zh"), flags())?;
    let edited = app
        .run("int8_one_edit", &changed, &Value::Null, Some("zh"), flags())?
        .tables;
    let uncached = app
        .run("int8_fresh", &changed, &Value::Null, None, flags())?
        .tables;
    ensure!(
        edited == uncached,
        "INT8 batch cache after one edit differs from clean recomputation"
    );
    ensure!(
        app.runs["int8"]["batches"]["cache_hits"] == 0
            && app.runs["int8_one_edit"]["batches"]["inferred"]
                .as_u64()
                .is_some_and(|n| n > 0),
        "cross-model reuse or stale INT8 results"
    );
    Ok(())
}

fn probability(row: &Value, fields: &[&str]) -> Result<()> {
    let mut sum = 0.;
    for &field in fields {
        let score = row[field]
            .as_f64()
            .context("missing classification score")?;
        ensure!((0.0..=1.).contains(&score), "score out of range: {field}");
        sum += score;
    }
    ensure!((sum - 1.).abs() < 1e-5, "invalid probability distribution");
    Ok(())
}

const LABELS: [&str; 2] = ["能源", "人工智能"];

fn check_labels(row: &Value) -> Result<()> {
    let scores: Vec<(String, f64)> =
        serde_json::from_str(row["label_scores"].as_str().context("missing NLI scores")?)?;
    ensure!(
        scores.len() == LABELS.len()
            && scores
                .iter()
                .map(|(label, _)| label.as_str())
                .collect::<HashSet<_>>()
                == HashSet::from(LABELS)
            && scores.iter().all(|(_, score)| score.is_finite()),
        "NLI labels"
    );
    let best = scores
        .iter()
        .reduce(|a, b| if a.1 >= b.1 { a } else { b })
        .context("missing NLI labels")?;
    ensure!(row["label"] == best.0, "NLI prediction");
    Ok(())
}

pub(super) fn chinese(app: &mut Release<'_>, docs: &[Value]) -> Result<()> {
    let zh: Vec<_> = docs
        .iter()
        .filter(|doc| {
            doc["raw_text"]
                .as_str()
                .is_some_and(|s| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
        })
        .cloned()
        .collect();
    ensure!(zh.len() >= 5, "need at least five Chinese texts");
    let plan = json!({
        "embedding":{"model":BGE},
        "analysis":{
            "search":true,"hybrid":true,"neighbors":true,"duplicates":true,"clusters":true,"projection":"umap","topics":true,
            "keywords":true,"top_k":5,"keyword_k":3,"candidate_limit":6,"index":"hnsw","min_similarity":0
        },
        "query":retrieval::QUERY,"rerank":true,"research":{},"sentiment":true,"ner":true,"labels":LABELS,"stance":"人工智能可以提高效率"
    });
    let Run { tables, details } = app.run("zh_all", &zh, &plan, None, Mode::Reports)?;
    ensure!(
        OPERATIONS
            .iter()
            .all(|&key| key == "semantic_research" || tables[key].is_array()),
        "missing semantic tables"
    );
    let ids = doc_ids(&zh)?;
    for key in [
        "embedding",
        "sentiment",
        "stance",
        "zero_shot",
        "projection",
        "clusters",
        "topics",
    ] {
        let records = rows(&tables, &format!("semantic_{key}"))?;
        ensure!(
            records.len() == zh.len() && doc_ids(records)? == ids,
            "incomplete {key}"
        );
    }
    let ner = rows(&tables, "semantic_ner")?;
    ensure!(
        !ner.is_empty() && !rows(&tables, "semantic_keywords")?.is_empty(),
        "empty Chinese extraction"
    );
    check_entity_offsets(ner, &zh)?;
    for row in rows(&tables, "semantic_sentiment")? {
        probability(row, &["positive_score", "negative_score"])?;
    }
    for row in rows(&tables, "semantic_stance")? {
        probability(row, &["entailment", "neutral", "contradiction"])?;
    }
    for row in rows(&tables, "semantic_zero_shot")? {
        check_labels(row)?;
    }
    let methods = &details["analysis"];
    ensure!(
        methods["neighbors"]["method"] == "hnsw" && methods["projection"]["method"] == "umap",
        "HNSW/UMAP"
    );
    retrieval::verify(app, &zh, &tables, &methods["search"])?;
    let pairs = &zh[..2];
    app.run(
        "m3_sentences",
        pairs,
        &json!({"embedding":{"model":"bge-m3","unit":"sentence"}}),
        None,
        Mode::Stdio,
    )?;
    app.run(
        "paragraphs",
        pairs,
        &json!({"embedding":{"model":INT8,"unit":"paragraph","source":"title_body"}}),
        None,
        Mode::Input,
    )?;
    app.run(
        "terms",
        pairs,
        &json!({"embedding":{"model":BGE,"source":"terms"}}),
        None,
        Mode::Input,
    )?;
    if app.args.accelerated {
        let reference = &rows(&tables, "semantic_embedding")?[..2];
        let backend = "ort";
        app.run(
            "rten_reference",
            pairs,
            &json!({"embedding":{"model":BGE}}),
            Some("accelerated"),
            Mode::Input,
        )?;
        let scenario = app.run(
            backend,
            pairs,
            &json!({"embedding":{"model":BGE},"backend":backend}),
            Some("accelerated"),
            Mode::Input,
        )?;
        ensure!(
            app.runs[backend]["batches"]["cache_hits"] == 0,
            "cross-backend cache reuse"
        );
        let embeddings = rows(&scenario.tables, "semantic_embedding")?;
        ensure!(
            embeddings.len() == reference.len(),
            "accelerated embedding count"
        );
        let mut min = 1_f64;
        for (row, expected) in embeddings.iter().zip(reference) {
            ensure!(
                row["doc_id"] == expected["doc_id"],
                "accelerated embedding order"
            );
            min = min.min(cosine(&vector(row)?, &vector(expected)?)?);
        }
        ensure!(min > 0.9999, "ORT CPU and RTen disagreement");
        app.runs[backend]["min_cosine_rten"] = ((min * 1e7).round() / 1e7).into();
        let warm = app.run(
            "ort_warm",
            pairs,
            &json!({"embedding":{"model":BGE},"backend":backend}),
            Some("accelerated"),
            Mode::Input,
        )?;
        ensure!(
            warm.tables == scenario.tables
                && app.runs["ort_warm"]["batches"]["inferred"] == 0
                && app.runs["ort_warm"]["batches"]["cache_hits"]
                    == app.runs[backend]["batches"]["inferred"]
                && app.runs[backend]["batches"]["inferred"]
                    .as_u64()
                    .is_some_and(|n| n > 0),
            "ORT CPU warm cache"
        );
    }
    Ok(())
}

fn check_history(tables: &Value) -> Result<()> {
    ensure!(
        RESEARCH.iter().all(|&key| tables[key].is_array()),
        "research tables"
    );
    for key in [
        "drift",
        "novelty",
        "transfer",
        "disciplines",
        "institutions",
        "routes",
    ] {
        ensure!(
            !rows(tables, &format!("research_{key}"))?.is_empty(),
            "missing research rows: {key}"
        );
    }
    for row in rows(tables, "research_novelty")? {
        if !row["matched_year"].is_null() {
            ensure!(
                row["matched_year"]
                    .as_i64()
                    .context("missing matched year")?
                    < row["year"].as_i64().context("missing year")?,
                "future novelty match"
            );
        }
    }
    for row in rows(tables, "research_drift")? {
        ensure!(
            row["source_year"].as_i64().context("missing source year")?
                < row["target_year"].as_i64().context("missing target year")?
                && row["drift"].as_f64().is_some_and(f64::is_finite),
            "drift direction"
        );
    }
    Ok(())
}

pub(super) fn research(
    app: &mut Release<'_>,
    docs: &[Value],
    sources: &BTreeMap<&str, usize>,
) -> Result<()> {
    let plan = json!({
        "embedding":{"model":E5,"window_chars":448},
        "analysis":{"neighbors":true,"duplicates":true,"clusters":true,"projection":"pca","topics":true,
            "search":true,"hybrid":true,"index":"exact","top_k":10},
        "query":"lithium battery materials","research":{}
    });
    let cache = Some("multilingual");
    let Run { tables, details } = app.run("e5", docs, &plan, cache, Mode::Input)?;
    check_history(&tables)?;
    for key in ["paper", "patent"] {
        ensure!(
            details["research"][format!("{key}s")]
                == *sources.get(key).context("need both papers and patents")?,
            "paper/patent mapping"
        );
    }
    ensure!(
        details["analysis"]["projection"]["method"] == "pca"
            && details["analysis"]["neighbors"]["method"] == "exact",
        "PCA or exact neighbors"
    );
    let warm = app.run("e5_warm", docs, &plan, cache, Mode::Input)?.tables;
    ensure!(warm == tables, "cached E5 analysis changed");
    drop(warm);
    let hits = &app.runs["e5_warm"]["batches"];
    ensure!(
        hits["cache_hits"].as_u64().is_some_and(|n| n > 0)
            && app.runs["e5"]["batches"]["inferred"] == hits["cache_hits"]
            && hits["inferred"] == 0,
        "E5 warm cache"
    );
    // Keep sort order and text length stable, and leave the source unchanged.
    let mut edited = docs.to_vec();
    let mut original = docs[0]["raw_text"]
        .as_str()
        .context("missing text")?
        .to_owned();
    let index = original
        .find(|c: char| c.is_ascii_alphabetic())
        .context("first scholarly document must contain an ASCII letter")?;
    let replacement = if original.as_bytes()[index].eq_ignore_ascii_case(&b'x') {
        "q"
    } else {
        "x"
    };
    original.replace_range(index..index + 1, replacement);
    edited[0]["raw_text"] = original.into();
    let updated = app
        .run("e5_one_edit", &edited, &plan, cache, Mode::Input)?
        .tables;
    ensure!(
        updated["semantic_embedding"][0]["vector"] != tables["semantic_embedding"][0]["vector"],
        "stale E5 row"
    );
    let audit = &app.runs["e5_one_edit"]["batches"];
    ensure!(
        audit["cache_hits"].as_u64().is_some_and(|n| n > 0)
            && matches!(audit["inferred"].as_u64(), Some(1..=16)),
        "unexpected E5 batch invalidation"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_checks_probabilities_and_first_tie() -> Result<()> {
        let fields = ["a", "b"];
        probability(&json!({"a":0.7,"b":0.3}), &fields)?;
        for bad in [
            json!({"a":0.7,"b":0.6}),
            json!({"a":-0.2,"b":1.2}),
            json!({"a":1}),
        ] {
            assert!(probability(&bad, &fields).is_err());
        }
        let row = json!({"label":"能源","label_scores":r#"[["能源",0.5],["人工智能",0.5]]"#});
        check_labels(&row)?;
        let mut bad = row.clone();
        bad["label"] = json!("人工智能");
        assert!(check_labels(&bad).is_err());
        Ok(())
    }
}
