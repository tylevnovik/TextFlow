//! Known-answer tests use private fixtures. Keep them separate from measured
//! corpus metrics and from the real articles included in Studio.
use super::{
    BGE, INT8, RESEARCH,
    checks::{check_entity_offsets, doc_ids},
    rows,
    runner::{Mode, Release, read},
};
use crate::common::{canonical, file_digest, root};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

pub(super) fn contracts(app: &mut Release<'_>) -> Result<()> {
    let unicode = "背景数据记录。".repeat(56) + "🚆 李明从北京出发，到达上海。";
    let stance = "一只猫坐在沙发上。";
    let texts = [
        ("positive", "服务热情，房间宽敞明亮，干净舒适，非常满意！"),
        (
            "negative",
            "房间非常脏，服务太差，糟糕的体验，下次不会再来了。",
        ),
        ("agree", stance),
        ("disagree", "没有任何一只猫在沙发上。"),
        ("unknown", "天气晴朗。"),
        (
            "sports",
            "本场足球比赛中，中国队以三比零战胜对手，夺得冠军。",
        ),
        (
            "cooking",
            "将西红柿切块，与打好的鸡蛋一起下锅翻炒，最后撒上葱花。",
        ),
        ("unicode", &unicode),
        ("duo", "上海的 Apple 公司和微软公司达成协议。"),
        ("short_negation", "沙发上没有猫。"),
    ];
    let docs: Vec<_> = texts
        .iter()
        .map(|(id, text)| json!({"doc_id":id,"raw_text":text}))
        .collect();
    let plan = json!({
        "embedding":{"model":BGE}, "ner":true,"sentiment":true,"stance":stance,"labels":["足球比赛","美食烹饪"]
    });
    let tables = app
        .run("synthetic_contracts", &docs, &plan, None, Mode::Input)?
        .tables;
    for (key, field, expected) in [
        (
            "semantic_sentiment",
            "sentiment",
            &[("positive", "正向"), ("negative", "负向")][..],
        ),
        (
            "semantic_stance",
            "stance",
            &[
                ("agree", "支持"),
                ("disagree", "反对"),
                ("unknown", "未表明"),
            ],
        ),
        (
            "semantic_zero_shot",
            "label",
            &[("sports", "足球比赛"), ("cooking", "美食烹饪")],
        ),
    ] {
        let records = rows(&tables, key)?;
        ensure!(doc_ids(records)? == doc_ids(&docs)?, "missing predictions");
        for row in records {
            if let Some(&(_, label)) = expected.iter().find(|(id, _)| row["doc_id"] == *id) {
                ensure!(row[field] == label, "{field} class order");
            }
        }
    }
    let entities = rows(&tables, "semantic_ner")?;
    check_entity_offsets(entities, &docs)?;
    for (id, entity, kind) in [
        ("unicode", "李明", "PER"),
        ("unicode", "上海", "LOC"),
        ("duo", "Apple 公司", "ORG"),
    ] {
        let start = texts
            .iter()
            .find(|(key, _)| *key == id)
            .and_then(|(_, text)| text.find(entity))
            .context("missing fixture entity")?;
        ensure!(
            entities.iter().any(|row| row["doc_id"] == id
                && row["entity"] == entity
                && row["entity_type"] == kind
                && row["start_byte"] == start
                && row["end_byte"] == start + entity.len()),
            "NER UTF-8 offsets or class"
        );
    }
    // Record this counterexample without requiring an incorrect classification.
    let negation = rows(&tables, "semantic_stance")?
        .iter()
        .find(|r| r["doc_id"] == "short_negation")
        .context("missing negation")?;
    app.runs["synthetic_contracts"]["short_negation_correct"] =
        (negation["stance"] == "反对").into();
    Ok(())
}

pub(super) fn bounded_cache(app: &mut Release<'_>) -> Result<()> {
    let docs: Vec<_> = (0..640)
        .map(|i| json!({"doc_id":i.to_string(),"raw_text":format!("研究编号 {i} 城市交通")}))
        .collect();
    let input = canonical(
        &json!({"documents":docs,"options":{"semantic":{"embedding":{"model":INT8,"export_vectors":true}}}}),
    );
    let folder = app.home.join("tiny-cache");
    let database = folder.join("textflow-vectors-v1.sqlite");
    let run = |mib: &str| -> Result<(Value, u64)> {
        let mut report = read(
            app.command(&["--threads", &app.args.threads.to_string(), "--vector-cache"])
                .arg(&folder)
                .env("TEXTFLOW_VECTOR_CACHE_MIB", mib),
            Some(input.as_bytes()),
        )?;
        let detail = &report["operations"]["semantic_embedding"]["details"];
        ensure!(
            detail["cache_warning"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "missing storage warning"
        );
        ensure!(
            fs::metadata(&database)?.len() <= 1024 * 1024,
            "vector cache grew beyond its limit"
        );
        let hits = detail["batches"][0]["cache_hits"]
            .as_u64()
            .context("missing cache hits")?;
        Ok((report["tables"]["semantic_embedding"].take(), hits))
    };
    let (first, first_hits) = run("1")?;
    let (warm, warm_hits) = run("1")?;
    let (disabled, disabled_hits) = run("0")?;
    ensure!(
        first.as_array().is_some_and(|v| v.len() == 640) && first == warm && first == disabled,
        "cache limits changed embedding results"
    );
    ensure!(
        first_hits == 0 && disabled_hits == 0 && (1..640).contains(&warm_hits),
        "partial cache reuse"
    );
    app.runs["bounded_cache"] = json!({
        "documents":640,"database_bytes":fs::metadata(database)?.len(),"partial_hits":warm_hits,"identical_to_disabled":true
    });
    Ok(())
}

fn top_two<'a>(rows: &'a [Value], expected: [&str; 2]) -> Result<Vec<&'a str>> {
    let ids = rows
        .iter()
        .take(2)
        .map(|row| row["doc_id"].as_str().context("missing search ID"))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        ids.iter().copied().collect::<HashSet<_>>() == HashSet::from(expected),
        "example retrieval top two"
    );
    Ok(ids)
}

pub(super) fn examples(app: &mut Release<'_>) -> Result<()> {
    let query = |file: &Path| {
        read(
            app.command(&["--input"])
                .arg(file)
                .arg("--threads")
                .arg(app.args.threads.to_string()),
            None,
        )
    };
    let file = root().join("fixtures/semantic-query.json");
    let sample = query(&file)?;
    ensure!(sample["document_count"] == 12, "example count");
    let tables = &sample["tables"];
    let ids = top_two(rows(tables, "semantic_search")?, ["A1", "A2"])?;
    let pairs = rows(tables, "semantic_duplicates")?;
    ensure!(
        pairs.len() == 1
            && [
                pairs[0]["source_doc_id"].as_str(),
                pairs[0]["target_doc_id"].as_str()
            ]
            .into_iter()
            .flatten()
            .collect::<HashSet<_>>()
                == HashSet::from(["C3", "C4"]),
        "example duplicate pair"
    );
    ensure!(
        RESEARCH
            .iter()
            .all(|&key| tables[key].as_array().is_some_and(|rows| !rows.is_empty())),
        "missing research output in example"
    );
    let fixture = json!({"documents":12,"example_sha256":file_digest(&file)?,"first_results":ids,
        "duplicate_pairs":1,"research_tables":RESEARCH.len()});

    let bundled = app.args.exe.with_file_name("example-semantic.json");
    if bundled.try_exists()? {
        let result = query(&bundled)?;
        let hits = rows(&result["tables"], "semantic_search")?;
        let top = top_two(hits, ["A24", "A25"])?;
        let term = rows(&result["tables"], "frequency_table")?
            .iter()
            .find(|row| row["term"] == "退货")
            .context("missing bundled term")?;
        ensure!(
            result["document_count"] == 63
                && result["operations"]["semantic_embedding"]["details"]["embedding"]["model"]
                    == INT8,
            "bundled article count or model"
        );
        ensure!(
            hits.len() == 5
                && hits.iter().any(|r| r["doc_id"] == "A54")
                && hits.iter().all(|r| r["query"] == "哪些条文提到七日内退货？"
                    && r["search_method"] == "bm25_rrf"),
            "bundled article retrieval"
        );
        ensure!(
            term["tf"] == 13 && term["df"] == 6,
            "bundled article counts"
        );
        app.runs["example"] = json!({"documents":63,"example_sha256":file_digest(bundled)?,
            "first_results":top,"term_count":term["tf"],"article_count":term["df"]});
    }
    app.runs["semantic_fixture"] = fixture;
    Ok(())
}
