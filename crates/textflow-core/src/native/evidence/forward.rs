//! Follow one archived document through all materialized outputs of this run.
//! No comparisons with today's words, names, document list or most recent graph.
use super::*;
use serde::de::{Deserializer, SeqAccess, Visitor};
use std::{fmt, marker::PhantomData};
mod counts;
use counts::{Counts, Tokens};
const MAX_VISITED: usize = 8_000_000;
const MAX_RETURNED: usize = 10_000;

/// A 'doc_id' spelling is not an identity grant. In particular, project and
/// native plugin tables can come from entirely different corpora.
pub(super) fn native_source(run: &Value, key: &str) -> bool {
    let base = result_base(key);
    if matches!(
        base,
        "filtered_documents"
            | "focused_documents"
            | "text_documents"
            | "audit_table"
            | "selected_corpus"
            | "document_fields"
            | "document_changes"
            | "metadata_audit_table"
            | "split_assignments"
            | "time_bucket_assignments"
    ) {
        return true;
    }
    let meta = &run["execution_plan"]["analysis_outputs"][key];
    if meta["plugin_sha256"].is_string() || base.starts_with("wasm_table") {
        return false;
    }
    let Some(node) = meta["node_id"]
        .as_str()
        .or_else(|| header(run, key)?.get("node_id")?.as_str())
    else {
        return false;
    };
    rows(&run["node_runs"])
        .iter()
        .find(|record| record["node_id"] == node)
        .is_some_and(|record| {
            textflow_compute::analysis_outputs(field(record, "node_type")).contains(&base)
        })
}

pub(super) fn document_fields<'a>(
    base: &str,
    row: &'a Value,
) -> impl Iterator<Item = &'static str> + 'a {
    let metadata = base == "document_fields";
    let fields = [
        "doc_id",
        "doc_id_a",
        "doc_id_b",
        "source_doc_id",
        "target_doc_id",
        "matched_doc_id",
    ];
    fields.into_iter().enumerate().filter_map(move |(i, k)| {
        if metadata && k != "doc_id" {
            return None;
        }
        let id = field(row, k);
        (!id.is_empty() && fields[..i].iter().all(|alt| field(row, alt) != id)).then_some(k)
    })
}

/// Consume one array element at a time even for wide embeddings and large
/// collections. Decompression, parsing and origin walking are cancellable.
struct Scan<'a, T, F>(&'a RunControl, F, PhantomData<T>);
impl<'de, T: DeserializeOwned, F: FnMut(usize, T) -> Result<()>> Visitor<'de> for Scan<'_, T, F> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("已归档的记录数组")
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<usize, A::Error> {
        let mut index = 0;
        while let Some(row) = seq.next_element::<T>()? {
            if index % 128 == 0 {
                self.0.check().map_err(serde::de::Error::custom)?;
            }
            (self.1)(index, row).map_err(serde::de::Error::custom)?;
            index += 1;
        }
        Ok(index)
    }
}
fn scan<T: DeserializeOwned>(
    reader: impl Read,
    control: &RunControl,
    callback: impl FnMut(usize, T) -> Result<()>,
) -> Result<usize> {
    let mut data = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let result = data.deserialize_seq(Scan(control, callback, PhantomData));
    control.check()?;
    let n = result?;
    data.end()?;
    Ok(n)
}
#[derive(Default)]
struct Hits {
    rows: Ids,
    reason: &'static str,
    detail: Option<String>,
    incomplete: bool,
}
impl Hits {
    fn unknown(reason: &'static str) -> Self {
        Self {
            reason,
            incomplete: true,
            ..Self::default()
        }
    }
}
struct Search<'a> {
    source: &'a ProjectSource,
    db: &'a Connection,
    doc: &'a Document,
    run: &'a Value,
    control: &'a RunControl,
    streams: HashMap<String, Tokens>,
    resolved: HashMap<String, Hits>,
    active: BTreeSet<String>,
    remaining: usize,
    chosen: usize,
}
impl Search<'_> {
    fn resolve(&mut self, key: &str) -> Result<()> {
        if self.resolved.contains_key(key) {
            return Ok(());
        }
        self.control.check()?;
        ensure!(
            self.active.len() < 256 && self.active.insert(key.into()),
            "原运行的来源链过深或存在循环"
        );
        let hits = if let Some(a) = header(self.run, key) {
            let n = usize::try_from(a["row_count"].as_u64().context("归档缺少行数")?)?;
            self.remaining = self
                .remaining
                .checked_sub(n)
                .context("本次追踪超过 800 万行或关联，请缩小运行范围")?;
            if a["has_origins"] == true {
                self.propagated(a)?
            } else if native_source(self.run, key) {
                self.observe(key)?
            } else {
                Hits::unknown("外部、历史或未提供逐篇对应关系的记录，不按列名猜测")
            }
        } else {
            Hits::unknown("来源未单独归档，无法确认对应行")
        };
        self.chosen += hits.rows.len();
        ensure!(
            self.chosen <= MAX_LINKS,
            "匹配行超过 40 万条，请在具体结果中查证据"
        );
        self.active.remove(key);
        self.resolved.insert(key.into(), hits);
        Ok(())
    }
    fn propagated(&mut self, a: &Value) -> Result<Hits> {
        let (parents, links) = links(self.db, self.run, a)?;
        let edges = links.iter().map(Vec::len).sum::<usize>();
        self.remaining = self
            .remaining
            .checked_sub(edges)
            .context("本次追踪超过 800 万行或关联")?;
        for key in &parents {
            self.resolve(key)?;
        }
        let matches = parents
            .iter()
            .map(|k| {
                (
                    &self.resolved[k],
                    header(self.run, k).and_then(|a| a["row_count"].as_u64()),
                )
            })
            .collect::<Vec<_>>();
        let incomplete = matches.is_empty() || matches.iter().any(|(m, _)| m.incomplete);
        let mut hits = Hits {
            reason: if incomplete {
                "仅按能核对的上游行追踪，另有未核实的来源"
            } else {
                "由上游记录的原行号关联，不代表得分的因果贡献"
            },
            incomplete,
            ..Hits::default()
        };
        for (i, origins) in links.iter().enumerate() {
            if i.is_multiple_of(512) {
                self.control.check()?;
            }
            for &Origin(slot, index) in origins {
                let (m, n) = matches
                    .get(slot as usize)
                    .context("归档索引引用了不存在的来源")?;
                ensure!(
                    n.is_none_or(|total| (index as u64) < total),
                    "来源索引引用的行超出原表范围"
                );
                if m.rows.contains(&index) {
                    hits.rows.insert(i);
                }
            }
        }
        Ok(hits)
    }
    fn observe(&mut self, key: &str) -> Result<Hits> {
        let base = result_base(key);
        let plan = &self.run["execution_plan"];
        let route = plan["analysis_outputs"][key]["route"]
            .as_u64()
            .or_else(|| plan["count_inputs"][key]["route"].as_u64())
            .or_else(|| {
                let owner = header(self.run, key)?.get("node_id")?;
                rows(&self.run["node_runs"])
                    .iter()
                    .find(|n| n["node_id"] == *owner)?["text_route"]
                    .as_u64()
            })
            .unwrap_or(1);
        let stream = result_key("filtered_documents", usize::try_from(route)?);
        let id = &self.doc.doc_id;
        let count = matches!(
            base,
            "frequency_table" | "term_year_table" | "cooccurrence_table"
        );
        let membership = matches!(
            base,
            "clustering_result" | "term_document_table" | "document_topic_table"
        );
        if (count || membership) && header(self.run, &stream).is_some() {
            self.resolve(&stream)?;
        }
        let is_stream = base == "filtered_documents";
        let mut words = Tokens::default();
        let mut hits = Hits {
            reason: "按归档文档编号逐行核对",
            ..Hits::default()
        };
        let mut counted = None;
        if count {
            if !plan["count_inputs"][key].is_object() {
                return Ok(Hits::unknown("未保存统计范围，无法可靠还原计数"));
            }
            let Some(tokens) = self.streams.get(&stream) else {
                return Ok(Hits::unknown("未保存对应分词分支，无法核对词项"));
            };
            if !tokens.present {
                hits.reason = "该分支的保留词表里没有这篇文档";
                return Ok(hits);
            }
            counted = Some(Counts::new(self.source, self.run, key, self.doc, tokens)?);
            hits.reason = match base {
                "term_year_table" => "按该分支的保留词、聚焦设置和文档年份",
                "cooccurrence_table" => "按该分支的原始词序、计数单元和聚焦设置",
                _ => "按该分支的保留词和聚焦设置",
            };
        }
        let keywords = base == "keyword_result";
        let mut picked = BTreeSet::new();
        let mut projected = Vec::new();
        let mut has_ids = false;
        let (expected, bytes) = table_blob(self.db, self.run, key)?;
        let mut decoder = GzDecoder::new(bytes.as_slice()).take((MAX_ARCHIVE + 1) as u64);
        let n = scan(&mut decoder, self.control, |i, mut row: Value| {
            if let Some(measure) = &counted {
                if measure.contains(&row) {
                    hits.rows.insert(i);
                }
            } else if keywords && row["scope"] == "project" {
                if row["document_count"].is_u64() {
                    projected.push((i, field(&row, "keyword").to_owned()));
                } else {
                    hits.incomplete = true;
                }
            } else {
                let mut matched = false;
                for name in document_fields(base, &row) {
                    has_ids = true;
                    matched |= row[name] == *id;
                }
                if matched {
                    hits.rows.insert(i);
                    if keywords {
                        picked.insert(field(&row, "keyword").to_owned());
                    }
                    if base == "document_changes" {
                        let mut reason = field(&row, "scope_reason").to_owned();
                        if let Some(winner) = row["retained_doc_id"].as_str() {
                            reason.push_str(&format!(" · 保留 {winner}"));
                        }
                        if let Some(rule) = row["criterion"].as_u64() {
                            reason.push_str(&format!(" · 第 {rule} 条 · {}", field(&row, "field")));
                        }
                        hits.detail = Some(reason);
                    }
                    if is_stream {
                        ensure!(!words.present, "保留词表含重复文档编号");
                        words.present = true;
                        words.year = row["year"].as_i64();
                        words.items = serde_json::from_value(row["filtered_tokens"].take())
                            .context("分词快照的格式无效")?;
                    }
                }
            }
            ensure!(
                hits.rows.len() <= MAX_LINKS,
                "单表结果超过 40 万行，请从目标行回查"
            );
            Ok(())
        })
        .with_context(|| format!("追踪原表「{key}」时读取失败"))?;
        ensure!(
            decoder.limit() > 0 && n == expected,
            "归档表过大或行数与记录不符"
        );
        if keywords {
            for (i, word) in projected {
                if picked.contains(&word) {
                    hits.rows.insert(i);
                }
            }
            hits.reason = if hits.incomplete {
                "列出篇内入选词。全库直接计分的部分不能分摊到本篇"
            } else {
                "篇内入选记录和据此统计入选文档数的项目词，不拆分项目总分"
            };
        } else if !count && !has_ids && n > 0 {
            return Ok(Hits::unknown(
                "汇总结果未保存逐篇对照，不能从名称或数值反推",
            ));
        }
        if base == "document_changes" && hits.rows.is_empty() {
            hits.reason = "这一步没有为该篇记载例外，不代表它一定到达本步";
        }
        if is_stream {
            hits.reason = if words.present && words.items.is_empty() {
                "该篇没有保留词，无法构造非空词袋向量"
            } else {
                "该分词分支的原始保留词记录"
            };
            self.streams.insert(key.into(), words);
        } else if membership && hits.rows.is_empty() {
            hits.reason = match self.streams.get(&stream) {
                Some(t) if !t.present => "该分词分支中没有这篇文档",
                Some(t) if t.items.is_empty() => "保留词为空，没有可用的词袋向量",
                _ => "本表没有这篇文档的输出行。请核对筛选、取词限制及有效特征",
            };
        }
        Ok(hits)
    }
}

pub(super) fn trace(
    source: &ProjectSource,
    db: &Connection,
    run: &Value,
    p: &Value,
    mut task: Task<'_>,
) -> Result<Value> {
    let rid = field(run, "run_id");
    let id = field(p, "doc_id");
    ensure!(
        !id.is_empty() && source.matches(field(p, "project_id")),
        "请选择当前项目的一篇文档"
    );
    let dir = store::child(&store::child(source.root(), "runs")?, rid)?;
    let original = store::child(&dir, "corpus_snapshot.json")?;
    let mut doc = None;
    task.step(0.08, "在原运行中核对文档编号")?;
    scan(
        std::fs::File::open(original).context("这次运行没有归档语料，请选择使用项目正文的运行")?,
        task.control,
        |_, row: Document| {
            if row.doc_id == id {
                ensure!(doc.is_none(), "原运行的文档编号重复，无法确定是哪一篇");
                doc = Some(row);
            }
            Ok(())
        },
    )?;
    let query = json!({"run_id":rid,"doc_id":id,"mode":"downstream"});
    let pid = field(p, "project_id");
    let Some(doc) = doc else {
        return Ok(json!({"project_id":pid,"query":query,"in_scope":false,"steps":[]}));
    };
    let mut search = Search {
        source,
        db,
        doc: &doc,
        run,
        control: task.control,
        streams: HashMap::new(),
        resolved: HashMap::new(),
        active: BTreeSet::new(),
        remaining: MAX_VISITED,
        chosen: 0,
    };
    let tables = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "table")
        .collect::<Vec<_>>();
    let mut steps = Vec::new();
    for (i, a) in tables.iter().enumerate() {
        let key = field(a, "result_key");
        task.step(
            0.15 + 0.82 * i as f32 / tables.len() as f32,
            format!("核对文档去向  {} / {}", i + 1, tables.len()),
        )?;
        search.resolve(key)?;
        let m = &search.resolved[key];
        let label = rows(&run["node_runs"])
            .iter()
            .find(|n| n["node_id"] == a["node_id"])
            .map(|n| field(n, "label"))
            .unwrap_or("");
        steps.push(json!({"key":key,"label":label,"artifact_id":a["artifact_id"],"node_id":a["node_id"],
            "total":a["row_count"],"selected":m.rows.len(),"indices":m.rows.iter().take(MAX_RETURNED).collect::<Vec<_>>(),
            "reason":m.detail.as_deref().unwrap_or(m.reason),"incomplete":m.incomplete}));
    }
    let text = doc.raw_text.as_deref().unwrap_or_default();
    Ok(
        json!({"project_id":pid,"query":query,"in_scope":true,"title":doc.title,"year":doc.year,
        "snippet":text.chars().take(200).collect::<String>(),"steps":steps}),
    )
}

#[test]
fn unfamiliar_columns_never_bind_a_plugin_to_project_text() {
    let run = json!({"execution_plan":{"analysis_outputs":{"wasm_table__2":{"node_id":"plugin","plugin_sha256":"abc"},"frequency_table":{"node_id":"real"}}},
    "node_runs":[{"node_id":"plugin","node_type":"wasm_abc"},{"node_id":"real","node_type":"frequency_statistics"}]});
    for key in [
        "source_rows",
        "wasm_table__2",
        "wasm_table",
        "unknown",
        "grouped_rows",
    ] {
        assert!(!native_source(&run, key));
    }
    assert!(native_source(&run, "frequency_table"));
    let record = json!({"doc_id":"a","source_doc_id":"a","target_doc_id":"b","doc_id_b":null});
    assert_eq!(
        document_fields("document_fields", &record).collect::<Vec<_>>(),
        ["doc_id"]
    );
    assert_eq!(
        document_fields("similarity_table", &record).collect::<Vec<_>>(),
        ["doc_id", "target_doc_id"]
    );
}
