//! Load the canonical run input, not an editable workflow or the current
//! corpus. The outer trace/pin receipt covers all versions and source keys.
use super::*;
use crate::table::{changes, stream};
use sha2::{Digest, Sha256};
use textflow_compute::{DocumentVersions, Query};

struct Request<'a, R> {
    file: R,
    hash: Sha256,
    control: &'a RunControl,
}
impl<R: Read> Read for Request<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.control
            .check()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let n = self.file.read(bytes)?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }
}

fn archived_request(source: &ProjectSource, run: &Value, control: &RunControl) -> Result<Query> {
    let expected = field(&run["execution_plan"], "input_sha256");
    ensure!(
        expected.len() == 64,
        "原运行没有保存请求摘要，无法验证逐篇重放"
    );
    let folder = store::child(&store::child(source.root(), "runs")?, field(run, "run_id"))?;
    let file = std::fs::File::open(store::child(&folder, "request.json.gz")?)
        .context("无法打开当时的处理请求，请检查运行档案")?;
    let mut input = Request {
        file: flate2::read::MultiGzDecoder::new(BufReader::new(file)),
        hash: Sha256::new(),
        control,
    };
    let query =
        textflow_compute::exchange::read_request_with_budget(&mut input, control.memory_budget()?);
    control.check()?;
    let query = query.context("无法读取原运行的处理设置和规则")?;
    ensure!(
        table_source::hex(input.hash.finalize().into()) == expected,
        "当时的请求与记录摘要不符，已停止复算"
    );
    Ok(query)
}

struct Review {
    positions: BTreeMap<String, Vec<changes::Change>>,
    panels: Vec<changes::Pair>,
}
impl Review {
    fn push(&mut self, c: changes::Compared) {
        self.positions.insert(c.pair.key.clone(), c.positions);
        self.panels.push(c.pair);
    }
    fn build(
        t: &DocumentVersions,
        control: &RunControl,
        jump: Option<&changes::Jump>,
    ) -> Result<Self> {
        let mut review = Self {
            positions: BTreeMap::new(),
            panels: vec![],
        };
        if let Some(clean) = &t.clean {
            review.push(changes::text("clean", &t.text, clean, jump)?);
            control.check()?;
            if let Some(norm) = &t.normalized {
                review.push(changes::text("normalize", clean, norm, jump)?);
            }
        }
        if let Some(tokens) = &t.filtered {
            control.check_memory_now()?;
            let drops = t
                .rules
                .iter()
                .filter(|r| {
                    r.action == "drop"
                        && matches!(r.rule_type.as_ref(), "stopwords" | "exclusion_terms")
                })
                .filter_map(|r| r.position)
                .collect::<Vec<_>>();
            let excluded = t.removed.iter().map(|&(pos, _)| pos).collect::<Vec<_>>();
            review.push(changes::tokens(
                "tokenize",
                &t.segmented,
                &t.tokens,
                None,
                jump,
            )?);
            review.push(changes::tokens(
                "dictionary",
                &t.tokens,
                &t.applied,
                Some(&drops),
                jump,
            )?);
            review.push(changes::tokens(
                "filter",
                &t.applied,
                tokens,
                Some(&excluded),
                jump,
            )?);
        }
        if review.panels.is_empty() {
            review.push(changes::text("input", &t.text, &t.text, jump)?);
        }
        ensure!(
            jump.is_none_or(|j| review.positions.contains_key(&j.phase)),
            "所选步骤不在此文档的处理路径上"
        );
        Ok(review)
    }
}

/// Bounded snippets travel to the window. Full data stays on the worker,
/// and is saved only when the user explicitly confirms the displayed size.
pub(super) fn inspect(
    walk: &mut Walk<'_>,
    run: &Value,
    a: &Value,
    index: usize,
    location: &Value,
    task: &mut Task<'_>,
) -> Result<Value> {
    let key = field(a, "result_key");
    let rid = field(run, "run_id");
    let base = result_base(key);
    ensure!(
        matches!(base, "text_documents" | "filtered_documents"),
        "请先选择归档的逐篇文本或过滤后词项"
    );
    let row = {
        let (count, blob) = table_blob(walk.db, run, key)?;
        let mut source = GzDecoder::new(blob.as_slice()).take((MAX_ARCHIVE + 1) as u64);
        let mut row = None;
        let n = stream::scan(&mut source, task.control, |i, r: Value| {
            if i == index {
                row = Some(r);
            }
            Ok(())
        })?;
        ensure!(source.limit() > 0 && n == count, "保存的原表过大或行数不符");
        row.context("原运行没有所选的记录")?
    };
    let id = field(&row, "doc_id");
    ensure!(!id.is_empty(), "这条结果没有文档编号");
    task.step(0.24, "读取并校验当时的语料、规则和处理设置")?;
    let q = archived_request(walk.source, run, task.control)?;
    let route = (1..=1 + q.options.text_routes.len())
        .find(|&i| result_key(base, i) == key)
        .context("这份归档未保存对应的词序分支")?;
    task.step(0.39, "按当时的语料范围复算处理步骤")?;
    let o = if route == 1 {
        &q.options
    } else {
        &q.options.text_routes[route - 2].options
    };
    let filter = json!({"min_length":o.min_token_length,"max_length":o.max_token_length,
        "min_df":o.min_document_frequency,"min_tf":o.min_term_frequency,
        "numeric":o.filter_numeric_tokens,"pos":o.filter_by_pos});
    let t = textflow_compute::inspect_document(q, route, id, task.control)?;
    if let Some(terms) = &t.filtered {
        ensure!(
            base == "filtered_documents"
                && row["filtered_tokens"]
                    .as_array()
                    .is_some_and(|saved| saved.len() == terms.len()
                        && saved.iter().zip(terms).all(|(a, b)| a == b)),
            "复算词序与归档不同，无法核实处理差异。请以归档表为准。"
        );
    } else {
        ensure!(
            base == "text_documents" && row["text"] == t.final_text(),
            "复算文本与归档不同，无法核实处理差异。请以归档表为准。"
        );
    }
    task.step(0.6, "对照各版正文和逐词变化")?;
    let jump: Option<changes::Jump> = serde_json::from_value(location.clone())?;
    let review = Review::build(&t, task.control, jump.as_ref())?;
    let mut summary = BTreeMap::new();
    for &(_, reason) in &t.removed {
        *summary.entry(reason).or_insert(0usize) += 1;
    }
    let rule = |s: &str| s.chars().take(72).collect::<String>();
    let preview = t
        .rules
        .iter()
        .take(12)
        .map(|r| {
            json!({"type":r.rule_type,"action":r.action,
        "from":rule(&r.source_term),"to":r.target_term.as_deref().map(rule),"hits":r.occurrences})
        })
        .collect::<Vec<_>>();
    let offsets = t
        .removed
        .iter()
        .map(|&(i, kind)| (i + 1, kind))
        .collect::<Vec<_>>();
    let bounds = review
        .panels
        .iter()
        .find(|p| p.key == "filter")
        .and_then(|p| p.before.first.map(|first| first..=p.before.last));
    let example = offsets
        .iter()
        .filter(|(n, _)| bounds.as_ref().is_some_and(|r| r.contains(n)))
        .take(12)
        .map(|(n, k)| json!([n, k, rule(&t.applied[n - 1])]))
        .collect::<Vec<_>>();
    let scope = json!({"doc_id":id,"total":t.corpus_size,"global_filter":t.global_filter,
        "ordered":t.ordered,"min_before":t.min_before,"ngrams":t.ngrams,"original_audit":t.original_audit,
        "rules":t.rules.len(),"filter":filter,"removed":summary,"route":route,"has_tokens":t.filtered.is_some()});
    let mut entry = json!({"run_id":rid,"source_table":key,"source_row":index+1,"doc_id":id,
        "request_sha256":run["execution_plan"]["input_sha256"],
        "change_basis":serde_json::to_string(&scope)?,"raw_text":t.text,"clean_text":t.clean,"normalized_text":t.normalized,
        "rule_log":serde_json::to_string(&t.rules)?,"change_ranges":serde_json::to_string(&review.positions)?});
    if t.filtered.is_some() {
        entry["segmented_tokens"] = serde_json::to_string(&t.segmented)?.into();
        entry["tokens"] = serde_json::to_string(&t.tokens)?.into();
        entry["applied_tokens"] = serde_json::to_string(&t.applied)?.into();
        entry["filtered_tokens"] = serde_json::to_string(&t.filtered)?.into();
        entry["removed_positions"] = serde_json::to_string(&offsets)?.into();
    }
    walk.proof.steps.push(json!({"run_id":rid,"key":key,"rows":[index],"total":a["row_count"],"artifact_id":a["artifact_id"]}));
    walk.push(entry)?;
    Ok(json!({"scope":scope,"jump":jump,"pairs":review.panels,"rules":preview,"removed":example}))
}
