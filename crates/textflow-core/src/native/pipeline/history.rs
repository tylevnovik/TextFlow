//! Persist one complete run. Only the latest result index is replaced.
//! Historical artifacts remain addressable even after subsequent experiments.
use super::{
    outputs::Export,
    plan::{self, Plan},
};
use crate::{
    model::{field, rows},
    native::store,
};
use anyhow::Result;
use flate2::{Compression, write::GzEncoder};
mod algorithms;
mod encoded;
pub(super) mod groups;
pub(super) use encoded::ArchiveCache;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    collections::{HashMap, HashSet},
    io::{BufWriter, Write},
    path::Path,
};
use textflow_compute::Report;
use textflow_kernels::runtime;

fn gzip(write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    {
        let mut writer = BufWriter::with_capacity(65536, &mut encoder);
        write(&mut writer)?;
        writer.flush()?;
    }
    Ok(encoder.finish()?)
}
fn compressed(v: &Value) -> Result<Vec<u8>> {
    gzip(|w| Ok(serde_json::to_writer(w, v)?))
}

pub struct Table {
    pub(super) key: String,
    pub(super) sheet_label: Option<String>,
    /// Historical-only audit data, excluded from the active result tables.
    pub(super) audit_owner: Option<String>,
    pub(super) count: usize,
    pub(super) data: Arc<Vec<u8>>,
    pub(super) preview: Value,
    pub(super) columns: Vec<String>,
    pub(super) measures: Arc<textflow_files::metrics::Measures>,
    pub(super) lineage: Option<Arc<Vec<u8>>>,
}
impl Table {
    pub(super) fn changes(
        plan: &Plan,
        index: usize,
        changes: &textflow_compute::DocumentChanges,
    ) -> Result<Self> {
        let owner = if let Some(id) = &changes.node {
            plan.graph.node(id)
        } else {
            plan.node(changes.operation)
        };
        let owner = owner
            .filter(|n| n.node_type == changes.operation)
            .ok_or_else(|| anyhow::anyhow!("无法核对文档去留记录对应的处理步骤"))?;
        let mut columns = vec![
            "doc_id",
            "scope_reason",
            "retained_doc_id",
            "criterion",
            "field",
        ];
        if changes.operation == "merge_corpora" {
            columns.extend([
                "retained_input",
                "retained_input_order",
                "removed_input",
                "removed_input_order",
            ]);
        }
        Ok(Self {
            key: textflow_compute::result_key("document_changes", index + 1),
            count: changes.rows.len(),
            columns: columns.into_iter().map(str::to_owned).collect(),
            data: Arc::new(gzip(|w| Ok(serde_json::to_writer(w, &changes.rows)?))?),
            preview: serde_json::to_value(&changes.rows[..changes.rows.len().min(50)])?,
            measures: Default::default(),
            lineage: None,
            sheet_label: None,
            audit_owner: Some(owner.node_id.clone()),
        })
    }
    /// Write a contiguous projection without allocating a Vec per source row.
    pub(super) fn attach_range(&mut self, source: &str, start: usize) -> Result<()> {
        struct Consecutive(std::ops::Range<usize>);
        impl serde::Serialize for Consecutive {
            fn serialize<S: serde::Serializer>(
                &self,
                s: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                s.collect_seq(
                    self.0
                        .clone()
                        .map(|index| [textflow_compute::frame::Origin(0, index)]),
                )
            }
        }
        let entries = Consecutive(start..start + self.count);
        self.lineage = Some(Arc::new(gzip(|w| {
            Ok(serde_json::to_writer(w, &([source], entries))?)
        })?));
        Ok(())
    }
    pub(super) fn attach(
        &mut self,
        inputs: &[String],
        origins: &[Vec<textflow_compute::frame::Origin>],
    ) -> Result<()> {
        anyhow::ensure!(origins.len() == self.count, "快照行数和来源记录不符");
        self.lineage = Some(Arc::new(gzip(|w| {
            Ok(serde_json::to_writer(w, &(inputs, origins))?)
        })?));
        Ok(())
    }
}
struct Archive<'a> {
    db: &'a Connection,
    run: &'a str,
    now: &'a str,
    records: Vec<Value>,
    index: Value,
    unchanged: usize,
}
impl Archive<'_> {
    fn table(&mut self, t: &Table) -> Result<()> {
        let n = rows(&t.preview).len();
        // Unlike artifacts, this is only the latest projection. Rewriting
        // unchanged blobs journals the entire previous result on Windows.
        // Compare every byte in SQLite, including changes after row 50.
        let changed = self.db.execute(
            "INSERT INTO result_tables
            (result_key,row_count,preview_json,payload_json_gz,updated_at) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(result_key) DO UPDATE SET
              row_count=excluded.row_count,preview_json=excluded.preview_json,
              payload_json_gz=excluded.payload_json_gz,updated_at=excluded.updated_at
            WHERE result_tables.row_count IS NOT excluded.row_count
               OR result_tables.preview_json IS NOT excluded.preview_json
               OR result_tables.payload_json_gz IS NOT excluded.payload_json_gz",
            params![
                t.key,
                t.count as i64,
                t.preview.to_string(),
                t.data.as_slice(),
                self.now
            ],
        )?;
        self.unchanged += usize::from(changed == 0);
        self.index[&t.key] = json!({"row_count":t.count,"preview_rows":n});
        Ok(())
    }
    fn artifact(&mut self, node: &str, kind: &str, t: &Table) -> Result<&mut Value> {
        let id = store::id("artifact");
        let preview = rows(&t.preview).len();
        let preview_json = t.preview.to_string();
        self.db.execute("INSERT INTO artifacts (artifact_id,run_id,node_id,kind,row_count,preview_json,payload_json_gz,created_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![id,self.run,node,kind,t.count as i64,preview_json,t.data.as_slice(),self.now])?;
        if let Some(payload) = &t.lineage {
            self.db.execute(
                "INSERT INTO workflow_origins(artifact_id,run_id,payload_gz) VALUES(?1,?2,?3)",
                params![id, self.run, payload.as_slice()],
            )?;
        }
        let columns = &t.columns;
        self.records.push(json!({"columns":columns,"has_origins":t.lineage.is_some(),"artifact_id":id,"result_key":t.key,"run_id":self.run,"node_id":node,"kind":kind,
            "path":format!("project.db:artifacts/{id}/payload"),"preview_path":format!("project.db:artifacts/{id}/preview"),
            "row_count":t.count,"preview_rows":preview}));
        let record = self.records.last_mut().unwrap();
        if kind == "table" {
            crate::archive::seal(
                record,
                &t.data,
                &preview_json,
                t.lineage.as_ref().map(|v| v.as_slice()),
            )?;
        }
        if let Some(label) = &t.sheet_label {
            record["sheet_label"] = json!(label);
        }
        if !t.measures.is_empty() {
            record["metric_codes"] = json!(t.measures.as_ref());
        }
        Ok(record)
    }
}

fn retain_keys(db: &Connection, tables: &[Table]) -> Result<()> {
    let keep = tables
        .iter()
        .filter(|t| t.audit_owner.is_none())
        .map(|t| &t.key)
        .collect::<Vec<_>>();
    db.execute(
        "DELETE FROM result_tables WHERE result_key IS NULL
         OR result_key NOT IN (SELECT value FROM json_each(?1))",
        [serde_json::to_string(&keep)?],
    )?;
    Ok(())
}

// created_at follows the compressed BLOB in the v2 record. A table scan
// for this sort key may walk every overflow page in every historical run.
// Build once on a writable publication, never as a side effect of reading.
fn index_history(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_artifacts_history ON artifacts(created_at,artifact_id);",
    )?;
    Ok(())
}

pub fn persist(
    db: &Connection,
    m: &mut Value,
    run: &mut Value,
    plan: &Plan,
    tables: &[Table],
    exports: &[Export],
) -> Result<()> {
    index_history(db)?;
    if tables.iter().any(|t| t.lineage.is_some()) {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS workflow_origins(
            artifact_id TEXT PRIMARY KEY REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
            run_id TEXT NOT NULL,payload_gz BLOB NOT NULL);",
        )?;
    }
    retain_keys(db, tables)?;
    let lookup = plan.owners();
    let mut archive = Archive {
        db,
        run: field(run, "run_id"),
        now: field(run, "ended_at"),
        records: vec![],
        index: json!({}),
        unchanged: 0,
    };
    for t in tables {
        if let Some(node) = &t.audit_owner {
            archive.artifact(node, "table", t)?;
            continue;
        }
        archive.table(t)?;
        if let Some(&i) = lookup.get(&t.key) {
            archive.artifact(&plan.graph.nodes[i].node_id, "table", t)?;
        }
    }
    let mut files = vec![];
    for e in exports {
        let info = json!({"kind":e.format,"count":e.files.len()});
        let t = Table {
            key: e.node.clone(),
            columns: vec![],
            measures: Default::default(),
            sheet_label: None,
            audit_owner: None,
            lineage: None,
            count: 1,
            data: Arc::new(compressed(&info)?),
            preview: json!([info]),
        };
        let record = archive.artifact(&e.node, "export", &t)?;
        record["output_files"] = json!(e.files);
        record["output_checksums"] = json!(e.checksums);
        record["output_format"] = json!(e.format);
        if let Some(speech) = &e.speech {
            record["speech"] = speech.clone();
        }
        record["output_keys"] = json!(e.table_keys);
        files.extend(e.files.iter().cloned());
    }
    archive.table(&Table {
        key: "report_files".into(),
        columns: vec![],
        measures: Default::default(),
        sheet_label: None,
        audit_owner: None,
        lineage: None,
        count: files.len(),
        preview: json!(files),
        data: Arc::new(compressed(&json!(files))?),
    })?;
    let n: i64 = db.query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))?;
    m["results"] = json!({"storage":"project.db","table":"result_tables","keys":archive.index});
    m["artifact_records"] = json!({"storage":"project.db","table":"artifacts","current_run_artifact_count":archive.records.len(),"artifact_count":n});
    let Archive {
        records, unchanged, ..
    } = archive;
    for t in tables {
        if let Some(node) = &t.audit_owner
            && let Some(record) = run
                .get_mut("node_runs")
                .and_then(Value::as_array_mut)
                .and_then(|all| all.iter_mut().find(|n| n["node_id"] == *node))
        {
            record["document_changes"] = json!({"key":t.key,"row_count":t.count});
        }
    }
    run["artifacts"] = Value::Array(records);
    run["output_binding_sha256"] = super::outputs::output_binding(run)?.into();
    run["execution_plan"]["io"]["unchanged_tables"] = unchanged.into();
    Ok(())
}

fn terms<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    values
        .filter(|v| !v.is_empty() && seen.insert(*v))
        .take(25)
        .collect()
}
pub fn comparison(report: &Report, plan: &Plan) -> Value {
    let t = &report.tables;
    let owners = plan.owners();
    let mut summary = json!({"version":2});
    for node in plan.ordered() {
        let port = match node.node_type.as_str() {
            "document_clustering" => "document_cluster_table",
            "topic_modeling" => "document_topic_table",
            _ => continue,
        };
        if let Some(coverage) =
            t.document_coverage(plan.stream_of(node), &plan.result_key(node, port))
        {
            summary["coverage"][&node.node_id] = coverage;
        }
    }
    if owners.contains_key("frequency_table") {
        summary["frequency_table"] =
            json!(terms(t.frequency_table.iter().map(|r| r.term.as_str())));
        summary["frequency_count"] = t.frequency_table.len().into();
    }
    if owners.contains_key("keyword_result") {
        // Document and project keywords share one table. Their ranks are
        // independent and the physical order can change on export.
        let mut project = t
            .keyword_result
            .iter()
            .filter(|r| r.scope == "project")
            .collect::<Vec<_>>();
        project.sort_by_key(|r| r.rank);
        summary["keyword_scope"] = "project".into();
        summary["keyword_count"] = project.len().into();
        summary["keyword_result"] = json!(terms(project.into_iter().map(|r| r.keyword.as_ref())));
    }
    if owners.contains_key("keyword_cluster_result") {
        summary["keyword_cluster_result"] = t
            .keyword_cluster_result
            .iter()
            .map(|r| r.cluster_id)
            .collect::<HashSet<_>>()
            .len()
            .into();
    }
    summary
}

pub fn trace(
    plan: &Plan,
    report: &Report,
    workflow_hash: &str,
    dictionary_hash: &str,
    compile_ms: f64,
) -> Value {
    let mut groups = vec![];
    let mut candidates = vec![];
    for nodes in plan.groups() {
        let ids = nodes.iter().map(|n| n.node_id.as_str()).collect::<Vec<_>>();
        candidates.extend(ids.iter().copied());
        if nodes.len() >= 2
            && let Some((parent, port)) = plan.producer_of(nodes[0], "token_corpus_in")
        {
            let duration =
                if let Some(op) = report.operations.get(&format!("@{}", nodes[0].node_id)) {
                    op.duration_ms
                } else if parent.node_type == "focus_terms" {
                    report
                        .operations
                        .get("focused_statistics")
                        .map_or(report.statistics_ms, |op| op.duration_ms)
                } else {
                    report.statistics_ms
                };
            groups.push(json!({"backend":"rust","operator":"token_statistics","node_ids":ids,
                "source":[parent.node_id,port],"analysis_pass":plan.pass(nodes[0]),"route":plan.stream_of(nodes[0]),"document_count":report.routes.get(plan.stream_of(nodes[0])-1).map_or(report.document_count,|v|v.documents),"duration_ms":ms(duration)}));
        }
    }
    let mut readers = HashMap::<usize, usize>::new();
    for node in plan
        .ordered()
        .filter(|n| plan::VECTORS.contains(&n.node_type.as_str()))
    {
        if node.node_type == "keyword_extraction"
            && report
                .operations
                .get(&format!("@{}", node.node_id))
                .or_else(|| report.operations.get("keyword_extraction"))
                .and_then(|op| op.details["keyword_method"].as_str())
                .is_some_and(|m| m != "tfidf")
        {
            continue;
        }
        let route = plan.stream_of(node);
        let same = if route == 1 {
            "shared_tfidf".to_string()
        } else {
            format!("shared_tfidf__{route}")
        };
        let assignment = if report.operations.contains_key(&same) {
            route + plan.pass_count()
        } else {
            plan.pass(node)
        };
        *readers.entry(assignment).or_default() += 1;
    }
    let tfidf = readers.values().map(|n| n - 1).sum::<usize>();
    let reused = report.reuse.as_ref().map_or(0, |c| c.hits);
    let cached = if reused == report.document_count {
        plan.ordered().filter(|n| local(&n.node_type)).count()
    } else {
        0
    };
    let mut algorithms = json!({});
    let phrase_table = plan.config("dictionary_input")["use_phrase_lexicon"] != false;
    for n in plan.ordered() {
        let method = report
            .operations
            .get(&format!("@{}", n.node_id))
            .or_else(|| report.operations.get(&n.node_type))
            .filter(|op| {
                op.details.get("timing_scope").is_none()
                    || op.details.get("keyword_method").is_some()
                    || op.details.get("similarity_method").is_some()
            })
            .map_or_else(
                || {
                    if n.node_type == "institution_topic_analysis"
                        && plan.producer_of(n, "document_cluster_table_in").is_some()
                    {
                        "按文档聚类汇总机构主题"
                    } else {
                        algorithms::fallback(n, phrase_table)
                    }
                },
                |s| s.method,
            );
        algorithms[&n.node_id] = json!({"backend":"rust","method":method});
    }
    json!({"version":2,"mode":"rust","engine":report.engine,"engine_version":report.version,"workflow_hash":workflow_hash,
        "frequency_top_n":plan.config("frequency_statistics")["top_n"],
        "preparation":report.preparation,"phrase_labels":report.phrase_labels,
        "count_inputs":plan.count_inputs(),
        "input_sha256":report.input_sha256,"dictionary_hash":dictionary_hash,"workers":report.parallelism,
        "batches":plan.batches_json(),"analysis_outputs":plan.published(),"analysis_passes":plan.pass_count(),"text_routes":report.routes,"route_names":plan.route_names(),"candidates":candidates,"groups":groups,"cache_hits":cached,"reused_documents":reused,"document_count":report.document_count,
        "compile_ms":ms(compile_ms),"statistics_ms":ms(report.statistics_ms),"preparation_ms":ms(report.preparation_ms),
        "vectors_ms":ms(report.vectors_ms),"total_compute_ms":ms(report.duration_ms),"parallel_branches":report.parallel_branches,
        "operations":report.operations,"algorithms":algorithms,"fallback_reasons":[],"chart_cache_hits":[],
        "shared_inputs":{"tfidf":tfidf,"keywords":plan.has("institution_keyword_analysis") as usize,
            "group_index":report.operations.get("group_compare").is_some_and(|op|op.details["shared_group_index"]==true) as usize}})
}
fn local(kind: &str) -> bool {
    matches!(
        kind,
        "clean_text" | "normalize_text" | "tokenize" | "apply_dictionary_rules"
    )
}

pub fn ms(ms: f64) -> f64 {
    (ms * 1000.).round() / 1000.
}
pub struct Details<'a> {
    pub(super) keyword_previews: &'a super::keyword_scopes::Previews,
    pub plan: &'a Plan,
    pub report: &'a Report,
    pub tables: &'a [Table],
    pub exports: &'a [Export],
    pub inputs: &'a [Value],
    pub input_count: usize,
    pub input_ms: f64,
    pub trace: &'a Value,
}

impl Details<'_> {
    pub fn node_runs(&self) -> Vec<Value> {
        let by_key = self
            .tables
            .iter()
            .map(|t| (t.key.as_str(), t))
            .collect::<HashMap<_, _>>();
        let mut records = vec![];
        let plan = self.plan;
        let mut bindings = plan.bindings();
        let paths = plan.dictionary_paths();
        for node in plan.ordered() {
            let kind = node.node_type.as_str();
            let export = self.exports.iter().find(|e| e.node == node.node_id);
            let op = self
                .report
                .operations
                .get(&format!("@{}", node.node_id))
                .or_else(|| self.report.operations.get(kind));
            let (duration, scope) = if let Some(info) = op {
                (
                    info.duration_ms,
                    info.details["timing_scope"].as_str().unwrap_or("node"),
                )
            } else if let Some(e) = export {
                (e.elapsed, "node")
            } else if plan::COUNTS.contains(&kind) {
                (
                    if plan.is_focused(kind) {
                        self.report
                            .operations
                            .get("focused_statistics")
                            .map_or(self.report.statistics_ms, |op| op.duration_ms)
                    } else {
                        self.report.statistics_ms
                    },
                    "statistics",
                )
            } else if plan::VECTORS.contains(&kind) || kind == "institution_keyword_analysis" {
                (self.report.vectors_ms, "vectors")
            } else if kind == "corpus_input" || plan::RESOURCES.contains(&kind) {
                (self.input_ms, "input")
            } else {
                (
                    self.report
                        .routes
                        .first()
                        .map_or(self.report.preparation_ms, |r| r.preparation_ms),
                    "preparation",
                )
            };
            let mut previews = json!({});
            let mut counts = vec![];
            let mut ports = vec![];
            for port in node
                .outputs
                .iter()
                .filter(|p| node.port_enabled(&p.port_id))
            {
                let alias = &port.port_id;
                ports.push(alias);
                let (n, samples) = if let Some(e) = export {
                    (e.files.len(), json!(e.files))
                } else if let Some(t) = by_key.get(plan.result_key(node, alias).as_str()) {
                    (
                        t.count,
                        Value::Array(rows(&t.preview).iter().take(5).cloned().collect()),
                    )
                } else if kind == "keyword_extraction"
                    && let Some(scope) = self.keyword_previews.get(&plan.result_key(node, alias))
                {
                    scope.clone()
                } else if let Some(info) = op
                    && alias == "unmatched_corpus"
                    && info.details.get("unmatched_count").is_some()
                {
                    (
                        info.details["unmatched_count"].as_u64().unwrap_or_default() as usize,
                        info.details["unmatched_preview"].clone(),
                    )
                } else if let Some(info) = op {
                    (info.output_count, Value::Array(info.samples.clone()))
                } else if plan::RESOURCES.contains(&kind) && !self.report.routes.is_empty() {
                    let mut samples = vec![];
                    let mut count = 0;
                    for (index, (path, route)) in paths.iter().zip(&self.report.routes).enumerate()
                    {
                        if path.contains(&node.node_id) {
                            count += 1;
                            if samples.len() < 5 {
                                samples.push(json!({"text_route": index+1,"enabled_rules":route.enabled_rules,
                                    "sha256":route.dictionary_sha256.as_deref().unwrap_or_else(||field(self.trace,"dictionary_hash"))}));
                            }
                        }
                    }
                    (count, Value::Array(samples))
                } else if plan::RESOURCES.contains(&kind) {
                    (
                        self.report.enabled_rules,
                        json!([{"enabled_rules":self.report.enabled_rules,"sha256":self.trace["dictionary_hash"]}]),
                    )
                } else if kind == "corpus_input" {
                    (self.input_count, Value::Array(self.inputs.to_vec()))
                } else {
                    let fields: &[&str] = match kind {
                        "clean_text" => &["raw_text", "clean_text"],
                        "normalize_text" => &["normalized_text"],
                        "tokenize" => &["tokens", "phrase_hits", "word_rules"],
                        "apply_dictionary_rules" => &["applied_tokens"],
                        _ => &["filtered_tokens", "preparation", "drop_examples"],
                    };
                    (
                        self.report
                            .routes
                            .first()
                            .map_or(self.report.document_count, |r| r.documents),
                        Value::Array(
                            self.report
                                .stage_previews
                                .iter()
                                .map(|row| {
                                    let mut v =
                                        json!({"doc_id":row["doc_id"],"title":row["title"]});
                                    for f in fields {
                                        v[f] = row[f].clone();
                                    }
                                    v
                                })
                                .collect(),
                        ),
                    )
                };
                if plan::RESOURCES.contains(&kind) && !self.report.routes.is_empty() {
                    counts.push(format!("{} · 供 {} 条文本路径使用", port.label, n));
                } else {
                    counts.push(format!("{} · {} 条", port.label, n));
                }
                previews[alias] = json!({"kind":"table","row_count":n,"rows":samples});
            }
            let route = self.report.routes.get(plan.stream_of(node) - 1);
            let hit = local(kind)
                && route.map_or_else(
                    || self.trace["cache_hits"].as_u64().unwrap_or(0) > 0,
                    |r| r.documents > 0 && r.reused == r.documents,
                );
            let mut record = json!({"node_id":node.node_id,"text_route":plan.stream_of(node),"label":node.label,"node_type":kind,"status":"completed",
                "duration_ms":ms(duration),"timing_scope":scope,"cache_hit":hit,
                "output_ports":ports,"output_summary":counts.join("，"),"output_previews":previews,"sample_outputs":[]});
            if matches!(
                kind,
                "normalize_text" | "tokenize" | "apply_dictionary_rules"
            ) && let Some(binding) = bindings.nodes.get_mut(&node.node_id)
                && let Some(route) = route
            {
                binding
                    .settings
                    .insert("本路径启用规则".into(), route.enabled_rules.to_string());
                if let Some(sha) = &route.dictionary_sha256 {
                    binding
                        .settings
                        .insert("本路径词表 SHA-256".into(), sha.clone());
                }
            }
            record["binding"] = json!(bindings.nodes.get(&node.node_id));
            if kind == "semantic_research"
                && let Some(info) = op
                && let Some(study) = info
                    .details
                    .get("research_coverage")
                    .or_else(|| info.details.get("research"))
            {
                let mut coverage = json!({});
                for key in [
                    "papers",
                    "patents",
                    "valid_years",
                    "types",
                    "ungrouped",
                    "grouping",
                    "fields",
                    "empty_reasons",
                ] {
                    coverage[key] = study[key].clone();
                }
                record["research_coverage"] = coverage;
            }
            if self.trace["result_reuse_source"].is_string() && super::memo::analysis(kind) {
                record["timing_scope"] = "result_reuse".into();
                record["duration_ms"] = 0.into();
                record["cache_hit"] = true.into();
            }
            if let Some(g) = rows(&self.trace["groups"])
                .iter()
                .position(|g| rows(&g["node_ids"]).iter().any(|n| *n == node.node_id))
            {
                record["fusion_group"] = (g + 1).into();
            }
            records.push(record);
        }
        records
    }
}

pub fn save_logs(target: &Path, run: &Value) -> Result<()> {
    store::atomic(&target.join("logs.json"), &run["logs"])?;
    let mut log = BufWriter::new(std::fs::File::create_new(target.join("logs.txt"))?);
    for entry in rows(&run["logs"]) {
        writeln!(
            log,
            "{} [{}] {}  {}",
            field(entry, "timestamp"),
            field(entry, "level"),
            field(entry, "step"),
            field(entry, "message")
        )?;
    }
    log.flush()?;
    Ok(())
}
#[cfg(test)]
mod projection {
    use super::*;

    #[test]
    fn history_index_preserves_tie_breaks_and_skips_sorting_large_payloads() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE artifacts(
             artifact_id TEXT PRIMARY KEY,run_id TEXT,node_id TEXT,kind TEXT,row_count INTEGER,
             preview_json TEXT,payload_json_gz BLOB,created_at TEXT);
             INSERT INTO artifacts VALUES
             ('z','r1','n','table',100,'[1]',zeroblob(1048576),'2026-01-01'),
             ('a','r2','n','table',120,'[2]',zeroblob(1048576),'2026-01-02'),
             ('b','r1','n','table',200,'[3]',zeroblob(1048576),'2026-01-01');",
        )?;
        let before = crate::repository::artifacts(&db)?;
        assert_eq!(before[0]["artifact_id"], "b");
        assert_eq!(before[1]["artifact_id"], "z");
        assert_eq!(before[2]["artifact_id"], "a");
        let tx = db.transaction()?;
        index_history(&tx)?;
        index_history(&tx)?;
        assert_eq!(crate::repository::artifacts(&tx)?, before);
        let sql = format!("EXPLAIN QUERY PLAN {}", crate::repository::ARTIFACT_HEADERS);
        let plan = tx
            .prepare(&sql)?
            .query_map([], |row| row.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(" ");
        assert!(
            plan.contains("idx_artifacts_history") && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
        tx.rollback()?;
        let n: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='idx_artifacts_history'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(n, 0);
        Ok(())
    }

    #[test]
    fn retains_only_unchanged_results_and_still_records_history() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE result_tables(
            result_key TEXT PRIMARY KEY,row_count INTEGER NOT NULL,preview_json TEXT NOT NULL,
            payload_json_gz BLOB NOT NULL,updated_at TEXT NOT NULL);
            CREATE TABLE artifacts(
            artifact_id TEXT PRIMARY KEY,run_id TEXT,node_id TEXT,kind TEXT,row_count INTEGER,
            preview_json TEXT,payload_json_gz BLOB,created_at TEXT);
            INSERT INTO result_tables VALUES('obsolete',0,'[]',X'00','before');",
        )?;
        let data = |end: u64| -> Result<Table> {
            let mut rows = (0..50).map(|i| json!({"n":i})).collect::<Vec<_>>();
            let preview = json!(rows);
            rows.push(json!({"n":end}));
            Ok(Table {
                key: "样本".to_string(),
                columns: vec!["n".into()],
                measures: Default::default(),
                sheet_label: None,
                audit_owner: None,
                lineage: None,
                count: rows.len(),
                data: Arc::new(compressed(&json!(rows))?),
                preview,
            })
        };
        let save = |db: &Connection, stamp: &str, t: &Table| -> Result<usize> {
            retain_keys(db, std::slice::from_ref(t))?;
            let mut a = Archive {
                db,
                run: stamp,
                now: stamp,
                records: vec![],
                index: json!({}),
                unchanged: 0,
            };
            a.table(t)?;
            a.artifact("node", "table", t)?;
            Ok(a.unchanged)
        };
        let read = |db: &Connection| {
            db.query_row(
                "SELECT updated_at,payload_json_gz FROM result_tables WHERE result_key='样本'",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
        };
        let count = |db: &Connection, table: &str| {
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
        };
        let first = data(50)?;
        let last = data(51)?;
        assert_eq!(save(&db, "1", &first)?, 0);
        assert_eq!(count(&db, "result_tables")?, 1);
        assert_eq!(save(&db, "2", &first)?, 1);
        assert_eq!(read(&db)?, ("1".into(), first.data.as_ref().clone()));
        assert_eq!(count(&db, "artifacts")?, 2);
        assert_eq!(save(&db, "3", &last)?, 0);
        assert_eq!(read(&db)?, ("3".into(), last.data.as_ref().clone()));
        {
            let tx = db.transaction()?;
            assert_eq!(save(&tx, "4", &first)?, 0);
            tx.rollback()?;
        }
        assert_eq!(read(&db)?, ("3".into(), last.data.as_ref().clone()));
        assert_eq!(count(&db, "artifacts")?, 3);
        retain_keys(&db, &[])?;
        assert_eq!(count(&db, "result_tables")?, 0);
        Ok(())
    }
}
