//! Session-local identity at two distinct boundaries. Exact runs can reissue
//! whole files. A change to derived steps can still reuse a strictly bounded
//! typed Compute result while re-checking the graph and running all sinks.
use super::{
    Plan,
    history::Table,
    outputs::{self, Delivery, Export},
    plan, store,
};
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use textflow_compute::{Report, Reuse, Snapshot};

pub(super) struct Product {
    pub report: Report,
    pub problems: super::views::Problems,
    pub tables: Vec<Table>,
    pub exports: Vec<Export>,
    pub comparison: Value,
    pub report_notes: Vec<String>,
    pub keyword_previews: super::keyword_scopes::Previews,
}

#[derive(Eq, PartialEq)]
pub(super) struct Identity {
    revision: i64,
    digest: String,
}
/// Only the position of a node is guaranteed irrelevant to computation AND file delivery.
/// Unknown extensions, workflow identity, order, disabled flags and sink options stay in the key.
pub(super) fn layout_independent_hash(graph: &crate::workflow::Workflow) -> Result<String> {
    let mut v = serde_json::to_value(graph)?;
    if let Some(object) = v.as_object_mut() {
        object.remove("components");
    }
    if let Some(nodes) = v["nodes"].as_array_mut() {
        for node in nodes {
            if let Some(n) = node.as_object_mut() {
                n.remove("position");
            }
        }
    }
    store::digest(&v)
}
impl Identity {
    pub fn read(
        db: &Connection,
        project: &str,
        title: &str,
        workflow: &str,
        request: &Snapshot,
    ) -> Result<Self> {
        // This is the same connection and BEGIN IMMEDIATE as the input read.
        let revision = db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let digest = store::digest(&json!([project, title, workflow, request.input_sha256()]))?;
        Ok(Self { revision, digest })
    }
}

/// This checkpoint belongs to the same live SQLite session as the dictionary
/// and request snapshot. A revision change, project switch, or full computation
/// drops it. The request digest covers ordered documents, rules, effective
/// options, model versions and routed analysis instances.
pub(super) struct Analysis {
    pub report: Report,
    pub source: String,
}
impl Analysis {
    pub(super) fn safe(plan: &Plan) -> bool {
        plan.partial.is_none()
            && !plan.ordered().any(|n| {
                plan::plugin(&n.node_type).is_some()
                    || matches!(n.node_type.as_str(), "manual_review_gate" | "apply_review")
            })
    }
    pub fn retain(plan: &Plan, report: &mut Report, source: &str) -> Option<Box<Self>> {
        if !Self::safe(plan) || report.resources.as_ref().is_some_and(|d| d.tight()) {
            return None;
        }
        // Move typed rows instead of making an extra live copy. The ordinary
        // reissue cache already owns any independently packed output bytes.
        let tables = std::mem::take(&mut report.tables);
        let mut budget = Budget((8usize << 20).checked_sub(tables.group_index_bytes())?);
        budget.tables(&tables)?;
        serde_json::to_writer(&mut budget, &report).ok()?;
        let mut report = report.clone();
        report.tables = tables;
        for n in plan.ordered() {
            if plan.post(n) {
                report.operations.remove(&format!("@{}", n.node_id));
            } else if let Some(info) = report.operations.get_mut(&n.node_type)
                && let Some(fields) = info.details.as_object_mut()
            {
                fields.remove("output_label");
            }
        }
        clear_work(&mut report);
        Some(Box::new(Self {
            report,
            source: source.into(),
        }))
    }
}

pub(super) struct Saved {
    tag: Identity,
    previous: String,
    source: String,
    product: Product,
    detached: Vec<Detached>,
}

/// The latest projection already stores these exact compressed bytes. Pin
/// only their fingerprints in this process if the in-memory budget is full.
/// Never trust the DB, a saved manifest, row count or previews alone.
struct Detached {
    pos: usize,
    bytes: usize,
    digest: [u8; 32],
}
impl Detached {
    fn take(pos: usize, data: &mut std::sync::Arc<Vec<u8>>) -> Self {
        let owned = std::mem::take(data);
        Self {
            pos,
            bytes: owned.len(),
            digest: Sha256::digest(owned.as_slice()).into(),
        }
    }
    fn load(&self, db: &Connection, table: &Table) -> Option<Vec<u8>> {
        let data: Vec<u8> = db
            .query_row(
                "SELECT payload_json_gz FROM result_tables
             WHERE result_key=?1 AND row_count=?2 AND length(payload_json_gz)=?3",
                params![table.key, table.count as i64, self.bytes as i64],
                |row| row.get(0),
            )
            .ok()?;
        let digest: [u8; 32] = Sha256::digest(&data).into();
        (digest == self.digest).then_some(data)
    }
}

impl Saved {
    pub fn forecast(&self, cold: &crate::resources::Decision) -> crate::resources::Forecast {
        // Pinned Arc payloads are already in the host working set. SQLite
        // may keep the largest returned blob while it is copied into Vec.
        let (detached, largest) = self
            .detached
            .iter()
            .fold((0u64, 0u64), |(total, max), row| {
                (
                    total.saturating_add(row.bytes as u64),
                    max.max(row.bytes as u64),
                )
            });
        crate::resources::Forecast::reissue(
            cold,
            detached.saturating_add(METADATA_LIMIT as u64),
            largest,
            self.product.exports.len(),
        )
    }
    pub fn matches(&self, tag: &Identity, last: Option<&str>) -> bool {
        self.tag == *tag && last == Some(self.previous.as_str())
    }
    pub fn reissue(
        mut self,
        db: &Connection,
        target: &Delivery<'_>,
    ) -> Result<Option<(Product, String)>> {
        for detached in self.detached {
            target.control.check()?;
            let t = &mut self.product.tables[detached.pos];
            let Some(bytes) = detached.load(db, t) else {
                return Ok(None);
            };
            t.data = std::sync::Arc::new(bytes);
        }
        if !outputs::reissue(
            target,
            &self.product.report,
            &self.previous,
            &self.source,
            &mut self.product.exports,
        )? {
            return Ok(None);
        }
        Ok(Some((self.product, self.source)))
    }
    pub fn remember(
        tag: Identity,
        id: &str,
        source: Option<String>,
        mut product: Product,
    ) -> Option<Box<Self>> {
        if !product.problems.is_empty() || !product.exports.iter().all(Export::cacheable) {
            return None;
        }
        let mut detached = Vec::new();
        let mut remaining = 32usize << 20;
        for (pos, t) in product.tables.iter_mut().enumerate() {
            remaining = remaining.checked_sub(t.lineage.as_ref().map_or(0, |v| v.capacity()))?;
            if let Some(left) = remaining.checked_sub(t.data.capacity()) {
                remaining = left;
            } else if t.audit_owner.is_some() {
                // These live in historical artifacts only, not result_tables.
                return None;
            } else {
                detached.push(Detached::take(pos, &mut t.data));
            }
        }
        // Repeated runs only change the delivery paths, with an id of the same length.
        if source.is_none() {
            let mut metadata = Budget(METADATA_LIMIT);
            for t in &product.tables {
                serde_json::to_writer(&mut metadata, &t.preview).ok()?;
            }
            for sink in &product.exports {
                serde_json::to_writer(&mut metadata, &(&sink.files, &sink.table_keys)).ok()?;
            }
            let report = &mut product.report;
            report.tables = Default::default();
            clear_work(report);
            serde_json::to_writer(
                &mut metadata,
                &(
                    &*report,
                    &product.comparison,
                    &product.report_notes,
                    &product.keyword_previews,
                ),
            )
            .ok()?;
        }
        Some(Box::new(Self {
            detached,
            tag,
            previous: id.into(),
            source: source.unwrap_or_else(|| id.into()),
            product,
        }))
    }
}

const METADATA_LIMIT: usize = 2 << 20;

fn clear_work(report: &mut Report) {
    report.reuse = Some(Reuse {
        hits: report.document_count,
        program_reused: false,
        misses: 0,
        changed: vec![],
        shared_from: None,
    });
    report.duration_ms = 0.;
    report.parallel_branches = false;
    report.statistics_ms = 0.;
    report.preparation_ms = 0.;
    report.vectors_ms = 0.;
    for route in &mut report.routes {
        route.reused = route.documents;
        route.shared_from = None;
        route.duration_ms = 0.;
        route.preparation_ms = 0.;
        route.statistics_ms = 0.;
        route.vectors_ms = 0.;
    }
    for op in report.operations.values_mut() {
        op.reuse();
    }
}

pub(super) fn analysis(kind: &str) -> bool {
    kind != "corpus_input" && !plan::RESOURCES.contains(&kind) && !plan::SINKS.contains(&kind)
}
pub(super) fn annotate(trace: &mut Value, source: &str, plan: &Plan) {
    trace["result_reuse_source"] = source.into();
    if let Some(ops) = trace["operations"].as_object_mut() {
        for item in ops.values_mut() {
            let info = &mut item["details"];
            if info["checkpoint_key"].is_string() {
                info["checkpoint_decision"] = "complete_result".into();
                info["checkpoint_source"] = source.into();
            }
        }
    }
    trace["cache_hits"] = plan
        .ordered()
        .filter(|n| analysis(&n.node_type))
        .count()
        .into();
    trace["shared_inputs"] = json!({});
    trace["groups"] = json!([]);
}

// Count serialized metadata without materializing a second representation.
struct Budget(usize);

pub(super) fn fits(value: &impl serde::Serialize, limit: usize) -> bool {
    serde_json::to_writer(Budget(limit), value).is_ok()
}
impl Budget {
    fn charge(&mut self, size: usize) -> Option<()> {
        self.0 = self.0.checked_sub(size)?;
        Some(())
    }

    fn allocation<T>(&mut self, rows: &Vec<T>) -> Option<()> {
        self.charge(rows.capacity().checked_mul(size_of::<T>())?)
    }

    // Count typed buffers directly, including spare capacity. An Arc shared
    // between rows is conservatively charged per reference. Keep the bounded
    // writer for dynamic projections and opaque secondary instances.
    fn tables(&mut self, t: &textflow_compute::Tables) -> Option<()> {
        macro_rules! rows {
            ($field:ident, $row:ident, $($cost:expr),+ $(,)?) => {{
                self.allocation(&t.$field)?;
                for $row in &t.$field {
                    $(self.charge($cost)?;)+
                }
            }};
        }
        let optional = |s: &Option<std::sync::Arc<str>>| s.as_ref().map_or(0, |s| s.len());
        rows!(frequency_table, r, r.term.capacity());
        rows!(
            term_document_table,
            r,
            r.term.len(),
            r.doc_id.len(),
            r.title.len(),
            r.source.len()
        );
        rows!(term_year_table, r, r.term.len());
        rows!(cooccurrence_table, r, r.term_a.len(), r.term_b.len());
        rows!(
            similarity_table,
            r,
            r.doc_id_a.len(),
            r.doc_id_b.len(),
            r.title_a.len(),
            r.title_b.len(),
            optional(&r.institution_a),
            optional(&r.institution_b)
        );
        rows!(selected_feature_terms, r, r.term.capacity());
        rows!(keyword_result, r, r.keyword.len(), optional(&r.doc_id));
        rows!(
            institution_keyword_cooccurrence,
            r,
            r.institution.len(),
            r.keyword.len()
        );
        rows!(
            clustering_result,
            r,
            r.doc_id.len(),
            r.title.len(),
            r.source.len(),
            optional(&r.institution),
            r.topic_label.len()
        );
        rows!(
            keyword_cluster_result,
            r,
            r.term.capacity(),
            r.topic_label.len()
        );
        rows!(
            topic_summary_table,
            r,
            r.topic_label.len(),
            r.top_terms.capacity()
        );
        for d in t
            .topic_summary_table
            .iter()
            .filter_map(|r| r.diagnostics.as_ref())
        {
            self.charge(d.original_topic_label.len())?;
            self.charge(d.topic_year_counts.capacity())?;
        }
        rows!(
            institution_topic_cooccurrence,
            r,
            r.institution.len(),
            r.topic_label.len()
        );
        for r in &t.institution_topic_cooccurrence {
            self.allocation(&r.representative_terms)?;
            for term in &r.representative_terms {
                self.charge(term.len())?;
            }
        }
        rows!(
            audit_table,
            r,
            r.doc_id.len(),
            r.source_term.capacity(),
            r.target_term.as_ref().map_or(0, String::capacity),
            r.rule_type.len(),
            r.rule_key.capacity(),
            r.rule_entry_id.capacity(),
            r.action.len()
        );
        rows!(filtered_documents, r, r.doc_id.len());
        for r in &t.filtered_documents {
            for words in [&r.filtered_tokens, &r.phrase_hits] {
                self.allocation(words)?;
                for word in words {
                    self.charge(word.capacity())?;
                }
            }
        }
        serde_json::to_writer(
            self,
            &(
                &t.document_changes,
                &t.extra,
                &t.instances,
                &t.declared_columns,
            ),
        )
        .ok()
    }
}

#[test]
fn analysis_budget_counts_empty_reserved_buffers_and_nested_tokens() {
    let tables = textflow_compute::Tables {
        frequency_table: Vec::with_capacity(256),
        ..Default::default()
    };
    assert!(Budget(512).tables(&tables).is_none());
    let mut tables = textflow_compute::Tables::default();
    tables.filtered_documents.push(textflow_compute::TokenRow {
        doc_id: "one".into(),
        year: None,
        filtered_tokens: vec![String::with_capacity(4096)],
        phrase_hits: vec![],
    });
    assert!(Budget(2048).tables(&tables).is_none());
    assert!(Budget(8192).tables(&tables).is_some());
}

impl Write for Budget {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or_else(|| io::Error::other("metadata budget"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// The audit uses the same hit definition for table-only and mixed runs.
/// A checkpoint refers to a completed step, possibly from an attempt whose
/// exports never committed. It is never a link to the current result table.
pub(super) fn record_reuse(run: &mut Value, history: &[Value]) {
    // Compare the nearest committed occurrence of each instance in the
    // same workflow. A partial or local run may omit unrelated steps.
    let mut previous = std::collections::HashMap::new();
    let mut wanted = run["execution_plan"]["operations"]
        .as_object()
        .into_iter()
        .flat_map(|ops| ops.iter())
        .filter(|(_, op)| op["details"]["checkpoint_key"].is_string())
        .map(|(id, _)| id.clone())
        .collect::<std::collections::HashSet<_>>();
    if !wanted.is_empty() {
        for prior in history
            .iter()
            .rev()
            .filter(|r| r["workflow_id"] == run["workflow_id"])
        {
            if let Some(ops) = prior["execution_plan"]["operations"].as_object() {
                for (id, op) in ops {
                    let d = &op["details"];
                    if d["checkpoint_input"].is_string() && wanted.remove(id) {
                        previous.insert(id, (&prior["run_id"], d));
                    }
                }
            }
            if wanted.is_empty() {
                break;
            }
        }
    }
    let Some(obj) = run.as_object_mut() else {
        return;
    };
    let Some(mut records) = obj.remove("node_runs") else {
        return;
    };
    let plan = &mut obj["execution_plan"];
    let mut checkpoints = serde_json::Map::new();
    let mut hits = 0;
    if let Some(list) = records.as_array_mut() {
        for row in list {
            if row["status"] != "completed" {
                continue;
            }
            let id = row["node_id"].as_str().unwrap_or_default().to_owned();
            let key = format!("@{id}");
            let op = &plan["operations"][&key]["details"];
            if op["checkpoint_key"].is_string() {
                let mut comparison = json!({"decision":if plan["result_reuse_source"].is_string(){
                    json!("complete_result")
                }else{op["checkpoint_decision"].clone()}});
                if let Some(&(prior, then)) = previous.get(&key) {
                    comparison["previous_run"] = prior.clone();
                    for name in ["input", "calculation", "style"] {
                        let k = format!("checkpoint_{name}");
                        if op[&k].is_string() && then[&k].is_string() {
                            comparison[name] = (op[&k] == then[&k]).into();
                        }
                    }
                }
                row["step_reuse"] = comparison;
            }
            let source = if analysis(row["node_type"].as_str().unwrap_or_default()) {
                plan["result_reuse_source"].as_str()
            } else {
                None
            }
            .or_else(|| plan["analysis_checkpoints"][&id].as_str())
            .or_else(|| op["checkpoint_source"].as_str());
            if let Some(source) = source {
                row["cache_hit"] = true.into();
                row["reuse_source"] = source.into();
                if plan["analysis_checkpoints"][&id].is_string() {
                    row["duration_ms"] = 0.0.into();
                    row["timing_scope"] = "checkpoint".into();
                }
                checkpoints.insert(id, json!(source));
            }
            hits += usize::from(row["cache_hit"] == true);
        }
    }
    plan["cache_hits"] = hits.into();
    if !checkpoints.is_empty() {
        plan["checkpoint_hits"] = checkpoints.into();
    }
    obj.insert("node_runs".to_owned(), records);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn detached_table_rejects_modified_payload_even_at_equal_length() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE result_tables(result_key TEXT, row_count INTEGER, payload_json_gz BLOB);
            INSERT INTO result_tables VALUES('table',81,X'00010203')",
        )?;
        let mut t = Table {
            key: "table".into(),
            columns: vec![],
            measures: Default::default(),
            sheet_label: None,
            audit_owner: None,
            lineage: None,
            count: 81,
            data: Arc::new(vec![0, 1, 2, 3]),
            preview: json!([]),
        };
        let item = Detached::take(0, &mut t.data);
        assert!(t.data.is_empty());
        assert_eq!(item.load(&db, &t), Some(vec![0, 1, 2, 3]));
        db.execute("UPDATE result_tables SET payload_json_gz=X'00010204'", [])?;
        assert!(item.load(&db, &t).is_none());
        db.execute(
            "UPDATE result_tables SET payload_json_gz=X'00010203', row_count=82",
            [],
        )?;
        assert!(item.load(&db, &t).is_none());
        db.execute("DELETE FROM result_tables", [])?;
        assert!(item.load(&db, &t).is_none());
        Ok(())
    }
    #[test]
    fn metadata_budget_stops_before_retaining_excessive_previews() {
        let mut budget = Budget(128);
        assert!(serde_json::to_writer(&mut budget, &json!({"a":"短"})).is_ok());
        assert!(serde_json::to_writer(&mut budget, &"b".repeat(129)).is_err());
    }
}
