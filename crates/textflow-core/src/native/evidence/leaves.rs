use super::*;
use concordance::{CacheScope, Spelling};

impl Walk<'_> {
    fn original(&mut self, run: &Value, id: &str) -> Result<&Document> {
        let rid = field(run, "run_id");
        if !self.originals.contains_key(rid) {
            let snapshot = store::corpus::Snapshot::for_run(self.source.root(), run)?;
            let mut map = HashMap::new();
            snapshot.scan(|reader| {
                crate::table::stream::scan(reader, self.control, |_, d: Document| {
                    ensure!(
                        !d.doc_id.is_empty() && map.insert(d.doc_id.clone(), d).is_none(),
                        "快照中的文档编号缺失或重复"
                    );
                    Ok(())
                })
            })?;
            self.originals.insert(rid.into(), map);
        }
        self.originals[rid]
            .get(id)
            .with_context(|| format!("原文快照缺少文档 {id}"))
    }
    pub(super) fn leaf(
        &mut self,
        run: &Value,
        key: &str,
        ids: &Ids,
        table: &[Value],
    ) -> Result<()> {
        let rid = field(run, "run_id");
        let base = result_base(key);
        let has_corpus = super::forward::native_source(run, key);
        let route = run["execution_plan"]["analysis_outputs"][key]["route"]
            .as_u64()
            .unwrap_or(1) as usize;
        let has_stream = header(run, &result_key("filtered_documents", route)).is_some();
        let batch = has_stream
            && ids.len() > 1
            && matches!(
                base,
                "frequency_table" | "term_year_table" | "selected_feature_terms"
            );
        let mut storage = if batch { self.cache.take() } else { None };
        let request = json!({"run_id":rid,"project_id":self.pid,"result_key":key});
        let lookup = if batch {
            let mut lookup = concordance::prepare(
                self.source,
                run,
                &request,
                &mut storage,
                CacheScope::Request,
            )?;
            lookup.index_terms(
                ids.iter()
                    .filter_map(|&i| table.get(i))
                    .map(|row| field(row, "term")),
                self.control,
            )?;
            Some(lookup)
        } else {
            None
        };
        for &i in ids {
            self.control.check()?;
            let row = table.get(i).context("来源行号超出原始表范围")?;
            let mut entry = json!({"run_id":rid,"source_table":key,"source_row":i+1});
            // Only trusted analysis outputs can establish document identity.
            // A pasted column called doc_id never identifies an internal text.
            let target = if base == "term_year_table" {
                Target::for_row("frequency_table", row)
            } else if ids.len() > 1 && base == "term_document_table" {
                None
            } else {
                Target::for_row(key, row)
            };
            if let Some(query) = target.filter(|_| has_stream) {
                let label = query.label();
                let evidence = if let Some(lookup) = &lookup {
                    lookup.resolve(query)?
                } else {
                    // YAKE decides which title, keyword or body fields can
                    // contribute from the selected candidate and its owner.
                    let mut p = request.clone();
                    p["target"] = json!(&query);
                    p["expected_count"] = row["cooccurrence_count"].clone();
                    concordance::prepare(
                        self.source,
                        run,
                        &p,
                        &mut self.cache,
                        CacheScope::Request,
                    )?
                    .resolve(query)?
                };
                let mut hits = 0;
                let mut matched = 0;
                for d in evidence.documents {
                    if base == "term_year_table" && row["year"] != json!(d.year) {
                        continue;
                    }
                    let mut e = entry.clone();
                    let snippet = d.snippet(0, evidence.window, 150);
                    let matched_text = match snippet.spelling {
                        Spelling::Literal => "原文拼写一致",
                        Spelling::Approximate => "近似定位",
                        Spelling::Partial => "部分定位",
                        Spelling::Missing => "仅提供词序位置",
                    };
                    matched += 1;
                    hits += d.positions.len();
                    let positions = d
                        .positions
                        .iter()
                        .map(|at| (at + 1, d.hit_end(*at)))
                        .collect::<Vec<_>>();
                    if !d.keyword_source.is_empty() {
                        e["keyword_source"] = d.source_at(0).into();
                        e["hit_fields"] = serde_json::to_string(
                            &(0..d.positions.len())
                                .map(|at| d.source_at(at))
                                .collect::<Vec<_>>(),
                        )?
                        .into();
                    }
                    e["doc_id"] = d.id.into();
                    e["title"] = d.title.into();
                    e["year"] = json!(d.year);
                    e["source"] = d.source.into();
                    e["target"] = label.clone().into();
                    e["contribution"] = d.positions.len().into();
                    e["token_ranges"] = serde_json::to_string(&positions)?.into();
                    e["alignment"] = matched_text.into();
                    e["context"] = snippet.text.into();
                    e["raw_text"] = d.original.into();
                    self.push(e)?;
                }
                if matches!(
                    base,
                    "frequency_table" | "term_year_table" | "term_document_table"
                ) {
                    let expected = match base {
                        "term_year_table" => &row["tf_in_year"],
                        "frequency_table" => &row["tf"],
                        _ => &row["term_count_in_doc"],
                    };
                    ensure!(
                        expected.as_u64().is_none_or(|n| n == hits as u64),
                        "贡献数 {hits} 与归档次数 {expected} 不符，请核对统计范围"
                    );
                    let df = if base == "term_year_table" {
                        &row["df_in_year"]
                    } else {
                        &row["df"]
                    };
                    ensure!(
                        df.as_u64().is_none_or(|n| n == matched as u64),
                        "贡献文档数与归档篇数不符"
                    );
                }
                if matched == 0 {
                    self.proof
                        .notes
                        .insert(format!("在「{key}」对应的词序中没有定位到「{label}」。"));
                }
                continue;
            }
            let keys: Vec<_> = super::forward::document_fields(base, row)
                .filter(|_| has_corpus)
                .collect();
            if keys.is_empty() {
                entry["record"] = serde_json::to_string(row)?.into();
                if base == "wasm_table" {
                    self.proof.notes.insert(format!(
                        "「{key}」是插件输出。插件可筛选、重排或汇总输入，未提供可核对的贡献行，追溯到此为止。"
                    ));
                } else if matches!(
                    base,
                    "institution_group_summary" | "document_group_summary" | "topic_summary_table"
                ) {
                    self.proof.notes.insert("当次未保存完整的分组成员索引，可能缺少对应的明细表或超过 40 万条成员关系。这里只能核对概览行。".into());
                } else if base != "source_rows" {
                    self.proof.notes.insert(format!(
                        "「{key}」仅能确定到来源记录，没有可验证的逐篇贡献。"
                    ));
                }
                self.push(entry)?;
                continue;
            }
            for &name in &keys {
                let id = field(row, name);
                let d = self.original(run, id)?;
                let mut e = entry.clone();
                e["doc_id"] = id.into();
                e["title"] = json!(d.title);
                e["raw_text"] = json!(d.raw_text);
                e["year"] = json!(d.year);
                e["source"] = json!(d.source);
                e["alignment"] = "按当次文档编号".into();
                if keys.len() > 1 {
                    e["side"] = name.into()
                }
                if base == "document_changes" {
                    for k in [
                        "scope_reason",
                        "retained_doc_id",
                        "field",
                        "criterion",
                        "retained_input",
                        "retained_input_order",
                        "removed_input",
                        "removed_input_order",
                    ] {
                        if let Some(value) = row.get(k) {
                            e[k] = value.clone();
                        }
                    }
                }
                if base == "filtered_documents" {
                    if row["year"].is_i64() {
                        e["year"] = row["year"].clone();
                    }
                    let count = rows(&row["filtered_tokens"]).len();
                    e["kept_tokens"] = count.into();
                    if count == 0 {
                        e["exclusion"] =
                            "保留词为空，无法构造词袋向量。具体删词原因请查当次规则审计。".into();
                    }
                }
                if base == "term_document_table" {
                    e["target"] = row["term"].clone();
                    e["contribution"] = row["term_count_in_doc"].clone();
                }
                self.push(e)?;
            }
        }
        if batch {
            self.cache = storage;
        }
        Ok(())
    }
}
/// The denominator is the set of documents on this exact token stream.
pub(super) fn losses(db: &Connection, run: &Value, key: &str) -> Result<(String, Ids)> {
    ensure!(
        matches!(
            result_base(key),
            "clustering_result" | "document_topic_table" | "term_document_table"
        ),
        "该表不具备文档覆盖口径"
    );
    let route = run["execution_plan"]["analysis_outputs"][key]["route"]
        .as_u64()
        .unwrap_or(1) as usize;
    let src = result_key("filtered_documents", route);
    let members = data(db, run, key)?;
    let assigned = members
        .iter()
        .filter_map(|r| r["doc_id"].as_str())
        .collect::<BTreeSet<_>>();
    let docs = data(db, run, &src)?;
    let mut lost = Ids::new();
    for (i, row) in docs.iter().enumerate() {
        let id = row["doc_id"].as_str().context("保留词表缺少文档编号")?;
        if !assigned.contains(id) {
            lost.insert(i);
        }
    }
    Ok((src, lost))
}
