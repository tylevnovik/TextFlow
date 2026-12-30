use super::{
    Run, Runner, Sample, cutoff,
    graph::{Graph, verify_clusters},
    number, rows,
};
use crate::semantic::BGE;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Hybrid search filters on cosine in the original order, then renumbers.
pub(super) fn search_rows(hits: &[Value], limit: usize, threshold: f64) -> Result<Vec<Value>> {
    let mut expected = Vec::new();
    for hit in hits {
        if expected.len() == limit {
            break;
        }
        if number(&hit["similarity"])? as f32 >= threshold as f32 {
            let mut row = hit.clone();
            row["rank"] = json!(expected.len() + 1);
            expected.push(row);
        }
    }
    Ok(expected)
}

fn verify_reranking(tables: &Value, capped: &Run) -> Result<()> {
    let hits = rows(tables, "semantic_search")?;
    let ranked = rows(tables, "semantic_rerank")?;
    ensure!(
        ranked.len() > 2 && ranked.len() == hits.len(),
        "rerank candidates"
    );
    let mut ids = HashSet::new();
    let mut last = f64::INFINITY;
    for (i, row) in ranked.iter().enumerate() {
        let first = row["first_rank"]
            .as_u64()
            .and_then(|rank| rank.checked_sub(1))
            .and_then(|index| hits.get(index as usize))
            .context("rerank first rank")?;
        let score = number(&row["rerank_logit"])?;
        ensure!(
            row["rank"] == i + 1
                && row["doc_id"] == first["doc_id"]
                && ids.insert(&row["doc_id"])
                && score <= last,
            "rerank order or candidates"
        );
        last = score;
    }
    let mut expected = tables.clone();
    expected["semantic_rerank"] = json!(&ranked[..2]);
    ensure!(capped.tables == expected, "rerank cap after scoring");
    ensure!(
        capped.details["analysis"]["rerank"]
            == json!({"candidates":ranked.len(),"limit":2,"retained":2}),
        "rerank audit"
    );
    Ok(())
}

fn without_labels(rows: impl IntoIterator<Item = Value>) -> Result<Vec<Value>> {
    rows.into_iter()
        .map(|mut row| {
            row.as_object_mut()
                .context("expected topic row")?
                .remove("label");
            Ok(row)
        })
        .collect()
}

fn verify_topics(before: &Value, tables: &Value) -> Result<()> {
    let full = rows(before, "semantic_topic_terms")?;
    let mut selected = Vec::new();
    for row in full {
        if row["rank"].as_u64().context("missing term rank")? <= 2 {
            selected.push(row.clone());
        }
    }
    ensure!(
        !selected.is_empty() && selected.len() < full.len(),
        "need topics with more than two terms"
    );
    ensure!(
        without_labels(rows(tables, "semantic_topic_terms")?.iter().cloned())?
            == without_labels(selected)?,
        "retained topic terms"
    );
    ensure!(
        without_labels(rows(tables, "semantic_topics")?.iter().cloned())?
            == without_labels(rows(before, "semantic_topics")?.iter().cloned())?,
        "topic memberships"
    );
    Ok(())
}

fn cluster_report(before: &Run, narrowed: &Run, controls: &Value, error: f64) -> Result<Value> {
    let full = &before.details["analysis"];
    let analysis = &narrowed.details["analysis"];
    ensure!(
        full["clusters"]["iterations"]
            .as_u64()
            .is_some_and(|n| n > 1)
            && analysis["clusters"]["iterations"] == 1,
        "cluster iteration limit not exercised"
    );
    verify_clusters(&before.tables)?;
    verify_clusters(&narrowed.tables)?;
    let moved = rows(&narrowed.tables, "semantic_projection")?
        .iter()
        .zip(rows(&before.tables, "semantic_projection")?)
        .any(|(a, b)| a["x"] != b["x"] || a["y"] != b["y"]);
    ensure!(
        analysis["projection"]["epochs"] == controls["projection_iterations"]
            && full["projection"]["epochs"] != analysis["projection"]["epochs"]
            && moved,
        "UMAP iteration limit not exercised"
    );
    verify_topics(&before.tables, &narrowed.tables)?;
    let changed = rows(&narrowed.tables, "semantic_clusters")?
        .iter()
        .zip(rows(&before.tables, "semantic_clusters")?)
        .filter(|(a, b)| a["cluster_id"] != b["cluster_id"])
        .count();
    Ok(json!({"controls":controls, "max_cosine_error":error,
        "cluster_iterations":[full["clusters"]["iterations"],analysis["clusters"]["iterations"]],
        "changed_cluster_labels":changed,
        "cluster_converged":[full["clusters"]["converged"],analysis["clusters"]["converged"]],
        "projection_epochs":[full["projection"]["epochs"],analysis["projection"]["epochs"]],
        "rerank_limit":2}))
}

pub(super) fn check(runner: &mut Runner<'_>, sample: &Sample) -> Result<Value> {
    let docs = &sample.docs;
    let mut plan = json!({"embedding":{"model":BGE},"query":sample.query,
        "analysis":{"neighbors":true,"duplicates":true,"search":true,"hybrid":true,"index":"exact",
            "clusters":true,"cluster_k":4,"projection":"umap","topics":true,"min_topic_size":2,
            "top_k":docs.len(),"min_similarity":-1,"duplicate_threshold":-1}});
    let before = runner.execute("full", docs, plan.clone())?;
    let mut explicit = plan.clone();
    explicit["rerank_limit"] = json!(0);
    let defaults = json!({"cluster_iterations":48, "projection_iterations":0, "topic_terms":0,
        "neighbor_limit":0, "duplicate_limit":0, "search_limit":0, "search_min_similarity":-1});
    explicit["analysis"]
        .as_object_mut()
        .context("invalid plan")?
        .extend(defaults.as_object().context("invalid defaults")?.clone());
    let defaults = runner.execute("defaults", docs, explicit)?;
    ensure!(
        before.hashes == defaults.hashes,
        "omitted and explicit defaults differ"
    );
    ensure!(defaults.cache_hits > 0, "missing warm vector cache hits");
    let graph = Graph::new(
        rows(&before.tables, "semantic_embedding")?,
        rows(&before.tables, "semantic_neighbors")?,
    )?;
    graph.verify(
        rows(&before.tables, "semantic_duplicates")?,
        docs.len(),
        -1.0,
    )?;
    let hits = rows(&before.tables, "semantic_search")?;
    ensure!(
        hits.len() == docs.len()
            && hits.iter().map(|r| &r["doc_id"]).collect::<HashSet<_>>()
                == docs.iter().map(|r| &r["doc_id"]).collect::<HashSet<_>>(),
        "incomplete search"
    );
    let neighbor_min = graph.threshold(1)?;
    let duplicate_min = graph.threshold(3)?;
    let search_min = cutoff(
        hits.iter()
            .take(8)
            .map(|r| number(&r["similarity"]))
            .collect::<Result<Vec<_>>>()?,
        "search",
    )?;
    let controls = json!({"neighbor_limit":1, "min_similarity":neighbor_min,
        "duplicate_limit":3, "duplicate_threshold":duplicate_min, "search_limit":5,
        "search_min_similarity":search_min,"cluster_iterations":1,"projection_iterations":12,"topic_terms":2});
    plan["analysis"]
        .as_object_mut()
        .context("invalid plan")?
        .extend(controls.as_object().context("invalid controls")?.clone());
    plan["rerank"] = json!(true);
    let narrowed = runner.execute("narrowed", docs, plan.clone())?;
    graph.verify(
        rows(&narrowed.tables, "semantic_neighbors")?,
        1,
        neighbor_min,
    )?;
    graph.verify(
        rows(&narrowed.tables, "semantic_duplicates")?,
        3,
        duplicate_min,
    )?;
    ensure!(
        rows(&narrowed.tables, "semantic_search")? == search_rows(hits, 5, search_min)?,
        "filtered search"
    );

    // A different candidate pool can change dynamically quantized scores.
    plan["rerank_limit"] = json!(2);
    let capped = runner.execute("capped", docs, plan.clone())?;
    verify_reranking(&narrowed.tables, &capped)?;
    let repeat = runner.execute("repeat", docs, plan)?;
    ensure!(capped.hashes == repeat.hashes, "repeated request differs");
    ensure!(
        capped.hashes["input"] != narrowed.hashes["input"],
        "changed cap did not change the input fingerprint"
    );

    let report = cluster_report(&before, &narrowed, &controls, graph.max_error)?;
    let bounded = runner.execute(
        "upstream_limit",
        docs,
        json!({"embedding":{"model":BGE},"query":sample.query,
        "analysis":{"neighbors":true, "duplicates":true,"index":"exact","search":true,"hybrid":true,
            "top_k":2, "neighbor_limit":5, "duplicate_limit":6, "search_limit":7,
            "min_similarity":-1,"duplicate_threshold":1}}),
    )?;
    graph.verify(rows(&bounded.tables, "semantic_neighbors")?, 2, -1.0)?;
    let duplicates = rows(&bounded.tables, "semantic_duplicates")?;
    graph.verify(duplicates, 2, 1.0)?;
    ensure!(
        rows(&bounded.tables, "semantic_search")? == &hits[..2],
        "upstream search limit"
    );
    ensure!(bounded.details["analysis"]["neighbors"]["k"] == 2 && duplicates.iter().any(|r|
        r["source_doc_id"] == docs[0]["doc_id"] && r["target_doc_id"]=="control"),
        "effective graph width or duplicate control");
    Ok(report)
}
