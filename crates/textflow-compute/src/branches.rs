//! Identity for each independent consumer of a shared prepared stream.
//! Fused scans stay fused on a miss. On a partial hit we remove only complete
//! consumers, then attach their typed results before downstream table steps.
//! The caller owns this bounded, session-local cache. No query can enable it.
use crate::{
    AnalysisTuning, Options, RunControl, features, fingerprint, incremental, passes,
    projection::{Computed, Execution, Rows, plan::PassNeeds},
};
use anyhow::Result;
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub struct BranchCache(Arc<Mutex<Store>>);
#[derive(Clone)]
pub(crate) struct Session {
    cache: BranchCache,
    run: Arc<str>,
    read: bool,
}
impl RunControl {
    pub fn with_branch_cache(mut self, cache: &BranchCache, run: &str, read: bool) -> Self {
        self.branches = Some(Session {
            cache: cache.clone(),
            run: run.into(),
            read,
        });
        self
    }
}

#[derive(Default)]
struct Store {
    entries: VecDeque<Entry>,
    used: usize,
}
struct Entry {
    key: String,
    source: Arc<str>,
    size: usize,
    result: Arc<Packed>,
}
const LIMIT: usize = 8 << 20;
const ENTRY: usize = 4 << 20;
const CAP: usize = 96;
struct Budget(usize);
impl Write for Budget {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(buf.len())
            .ok_or_else(|| io::Error::other("branch cache budget"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// Preserve typed columns directly. Dynamic rows can be mostly repeated
/// object keys and tiny hash tables. Keep those exact ordered JSON values
/// once as bytes, restoring them only if this projection is actually reused.
struct Packed {
    typed: Computed,
    extra: Vec<(&'static str, Box<[u8]>)>,
}
struct Sink<'a> {
    budget: &'a mut Budget,
    data: Vec<u8>,
}
impl Write for Sink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.budget.write_all(bytes)?;
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Packed {
    fn capture(source: &mut Computed) -> Option<(Self, usize)> {
        let mut budget = Budget(ENTRY.checked_sub(source.tables.group_index_bytes())?);
        let mut extra = Vec::with_capacity(source.tables.extra.len());
        for (&name, rows) in &source.tables.extra {
            let mut sink = Sink {
                budget: &mut budget,
                data: Vec::new(),
            };
            serde_json::to_writer(&mut sink, rows).ok()?;
            extra.push((name, sink.data.into_boxed_slice()));
        }
        let columns = std::mem::take(&mut source.tables.extra);
        let typed = serde_json::to_writer(&mut budget, &*source)
            .ok()
            .map(|()| source.clone());
        source.tables.extra = columns;
        Some((
            Self {
                typed: typed?,
                extra,
            },
            ENTRY - budget.0,
        ))
    }
    fn restore(&self) -> Option<Computed> {
        let mut out = self.typed.clone();
        for &(key, ref data) in &self.extra {
            out.tables
                .extra
                .insert(key, serde_json::from_slice(data).ok()?);
        }
        Some(out)
    }
}
impl Session {
    fn load(&self, key: &str) -> Option<(Arc<str>, Arc<Packed>)> {
        if !self.read {
            return None;
        }
        let mut store = self.cache.0.lock().ok()?;
        let i = store.entries.iter().position(|e| e.key == key)?;
        let entry = store.entries.remove(i)?;
        let hit = (entry.source.clone(), entry.result.clone());
        store.entries.push_back(entry);
        Some(hit)
    }
    fn save(&self, key: String, result: Packed, size: usize) {
        if let Ok(mut store) = self.cache.0.lock() {
            if let Some(i) = store.entries.iter().position(|e| e.key == key)
                && let Some(old) = store.entries.remove(i)
            {
                store.used -= old.size;
            }
            while store.entries.len() >= CAP || store.used + size > LIMIT {
                if let Some(old) = store.entries.pop_front() {
                    store.used -= old.size;
                } else {
                    return;
                }
            }
            store.used += size;
            store.entries.push_back(Entry {
                key,
                source: self.run.clone(),
                size,
                result: Arc::new(result),
            });
        }
    }
}

/// Hash the exact input after corpus selection. Global thresholds are included
/// even when a document-local row would hit. Changed order and metadata matter.
pub(super) fn stream(
    stage: crate::Stage,
    docs: &[crate::Document],
    o: &Options,
    dict: &str,
) -> Result<String> {
    fingerprint(&(
        stage,
        docs,
        dict,
        incremental::scoped_options(o, true)?,
        o.include_tokens,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Frequency,
    Documents,
    Years,
    Pairs,
    Comparison,
    Keywords,
    Semantic,
    Vectors,
    Focus,
}
use Group::*;

const GROUPS: [Group; 9] = [
    Frequency, Documents, Years, Pairs, Comparison, Keywords, Semantic, Vectors, Focus,
];
fn group(op: &str, o: &Options) -> Group {
    if op.starts_with("semantic_") {
        return Semantic;
    }
    let own = match op {
        "focus_terms" | "focused_statistics" => Focus,
        "frequency_statistics" => Frequency,
        "term_document_analysis" => Documents,
        "term_year_analysis" if o.technology.is_none() => Years,
        "cooccurrence_analysis"
        | "build_network"
        | "graph_metrics"
        | "community_detection"
        | "main_path_analysis"
        | "link_prediction"
        | "term_year_analysis"
        | "technology_indicators"
        | "technology_classification" => Pairs,
        "group_compare" | "keyness_analysis" => Comparison,
        "keyword_extraction" | "institution_keyword_analysis" => Keywords,
        _ => Vectors,
    };
    own.connected(o)
}

impl Group {
    // Only readers of the selected vocabulary are dependent on it.
    // Technology reads years and potentially graph metrics. They remain
    // together until the internal graph has its own materialized handle.
    fn connected(self, o: &Options) -> Group {
        use crate::focus::{Candidates, Projection::*};
        let Some(focus) = &o.focus else { return self };
        let has = |which| focus.consumers.contains(&which);
        let joined = match self {
            Frequency => has(FrequencyStatistics),
            Documents => has(TermDocumentAnalysis),
            Years => has(TermYearAnalysis) && o.technology.is_none(),
            Pairs => has(CooccurrenceAnalysis) || (o.technology.is_some() && has(TermYearAnalysis)),
            Keywords => focus.from.from_keywords(),
            Vectors => matches!(focus.from, Candidates::FeatureTerms),
            Comparison => o
                .group_compare
                .iter()
                .chain(o.keyness.iter())
                .any(|c| c.focused),
            _ => false,
        };
        if joined { Focus } else { self }
    }
    // Keep all unknown fields in the key. The fields below are only removed
    // when their owner belongs to another, independent consumer.
    fn knobs(self, o: &Options) -> &'static [&'static str] {
        match self {
            Frequency => &["frequency"],
            Documents => &["term_document"],
            Years if o.technology.is_none() => &["term_year"],
            Years => &[],
            Pairs if o.technology.is_some() => &[
                "term_year",
                "technology",
                "network",
                "cooccurrence",
                "cooccurrence_window",
                "min_cooccurrence",
            ],
            Pairs => &[
                "technology",
                "network",
                "cooccurrence",
                "cooccurrence_window",
                "min_cooccurrence",
            ],
            Comparison => &["group_compare", "keyness"],
            Keywords => &[
                "keyword_method",
                "keywords",
                "top_k_per_doc",
                "top_k_project",
                "institution_keywords",
            ],
            Semantic => &["semantic"],
            Vectors => &[
                "similarity",
                "similarity_method",
                "min_similarity",
                "similarity_top_k",
                "feature_terms",
                "feature_term_count",
                "document_clusters",
                "keyword_clusters",
                "institution_topics",
                "cluster_k",
                "branches",
                "cluster_evaluation",
                "topic_model",
                "institution_topic_k",
                "institution_keyword_members",
            ],
            Focus => &["focus"],
        }
    }
    fn skip(self, o: &mut Options, original: &Options) {
        match self {
            Frequency => o.frequency = false,
            Documents => o.term_document = false,
            Years => o.term_year = false,
            Pairs => {
                if o.technology.is_some() {
                    o.term_year = false;
                }
                o.technology = None;
                o.network = None;
                o.cooccurrence = false;
            }
            Comparison => {
                o.group_compare = None;
                o.keyness = None;
            }
            Keywords => {
                o.keywords = false;
                o.institution_keywords = false;
            }
            Semantic => o.semantic = None,
            Vectors => {
                o.similarity = false;
                o.feature_terms = false;
                o.document_clusters = false;
                o.keyword_clusters = false;
                o.institution_topics = false;
                o.cluster_evaluation = false;
                o.topic_model = None;
                o.institution_topic_k = None;
                o.institution_keyword_members = false;
            }
            Focus => {
                for group in GROUPS {
                    if group != Focus && group.connected(original) == Focus {
                        group.skip(o, original);
                    }
                }
                o.focus = None;
            }
        }
    }
}

struct Slice {
    group: Group,
    clusters: bool,
    key: String,
    operators: Vec<&'static str>,
}
impl Slice {
    fn for_options(needs: PassNeeds<'_>, stream: &str) -> Result<Vec<Self>> {
        let o = needs.options;
        let mut base = serde_json::to_value(o)?;
        let all = base.as_object_mut().unwrap();
        for key in [
            "corpus_graph",
            "corpus_stages",
            "table_steps",
            "analysis_passes",
            "text_routes",
            // The stream includes the selected rules in order. Pool offsets
            // alone may have moved after a different branch was edited.
            "dictionary_spans",
        ] {
            all.shift_remove(key);
        }
        // A default tuning struct is omitted on the wire. Normalize it
        // before projecting parameters to prevent unrelated misses.
        all.shift_remove("tuning");
        all.insert("tuning".into(), serde_json::to_value(&o.tuning)?);
        let mut slices = vec![];
        for g in GROUPS {
            let operators = passes::OPERATORS
                .iter()
                .copied()
                .filter(|op| group(op, o) == g && passes::enabled(o, op))
                .collect::<Vec<_>>();
            if operators.is_empty() {
                continue;
            }
            let mut spec = base.clone();
            let fields = spec.as_object_mut().unwrap();
            let independent = |which: Group| which.connected(o) != g;
            for other in GROUPS.into_iter().filter(|&which| independent(which)) {
                for &name in other.knobs(o) {
                    fields.shift_remove(name);
                }
            }
            if let Some(tuning) = fields.get_mut("tuning").and_then(|t| t.as_object_mut()) {
                for &kind in passes::OPERATORS
                    .iter()
                    .filter(|k| independent(group(k, o)))
                {
                    for &name in AnalysisTuning::parameters(kind) {
                        tuning.shift_remove(name);
                    }
                }
            }
            // A legacy mask zeroes TF-IDF keyword weights before ranking.
            // Workflow axes and other keyword methods do not consume it.
            let mask = if g == Keywords.connected(o) {
                needs.keyword_mask()
            } else {
                None
            };
            let key = fingerprint(&(stream, &operators, &spec, mask))?;
            slices.push(Self {
                group: g,
                clusters: Vectors.connected(o) == g,
                key,
                operators,
            });
        }
        Ok(slices)
    }
    fn belongs(&self, kind: &str, o: &Options) -> bool {
        group(kind, o) == self.group
    }
    fn batch(&self, name: &str, all: &[&str], o: &Options) -> bool {
        let uses = |owner: Group| self.group == owner.connected(o);
        match name {
            "semantic_inference" => uses(Semantic),
            "focus_terms" => uses(Focus),
            "tfidf" => uses(Vectors) || (uses(Keywords) && all.contains(&"tfidf_keywords")),
            "network" | "technology" => uses(Pairs),
            "group_statistics" => uses(Comparison),
            "token_statistics" => self.operators.iter().any(|op| {
                matches!(
                    *op,
                    "frequency_statistics"
                        | "term_document_analysis"
                        | "term_year_analysis"
                        | "cooccurrence_analysis"
                )
            }),
            method if method.ends_with("_keywords") => uses(Keywords),
            _ => uses(Vectors),
        }
    }
    fn split(&self, total: &mut Computed, o: &Options) -> Computed {
        let mut part = Computed::default();
        total.tables.split_projection(&mut part.tables, |base| {
            if base == "focused_documents" {
                self.belongs("focus_terms", o)
            } else {
                passes::operator(base).is_some_and(|k| self.belongs(k, o))
            }
        });
        part.operations = total
            .operations
            .extract_if(.., |op, _| self.belongs(op, o))
            .collect();
        part.batches = total
            .batches
            .iter()
            .copied()
            .filter(|b| self.batch(b, &total.batches, o))
            .collect();
        if self.clusters {
            part.clusters = std::mem::take(&mut total.clusters);
        }
        part
    }
    fn restore(&self, total: &mut Computed, source: &str, mut entry: Computed) {
        for &op in &self.operators {
            total.checkpoints.insert(op.to_string(), source.into());
        }
        for op in entry.operations.values_mut() {
            op.reuse();
        }
        total.operations.append(&mut entry.operations);
        entry.tables.split_projection(&mut total.tables, |_| true);
        if self.clusters {
            total.clusters = entry.clusters;
        }
        for batch in entry.batches {
            if !total.batches.contains(&batch) {
                total.batches.push(batch);
            }
        }
    }
}
struct Hit {
    slice: Slice,
    source: Arc<str>,
    packed: Arc<Packed>,
}

/// Lookup is read-only with respect to the result. Keep the packed handles
/// alive until this pass runs, not a decoded copy of every branch up front.
pub(super) struct Pending<'a> {
    original: PassNeeds<'a>,
    reduced: Option<Box<Options>>,
    hits: Vec<Hit>,
    missed: Vec<Slice>,
}
impl Pending<'_> {
    pub(super) fn needs(&self) -> Option<PassNeeds<'_>> {
        if self.hits.is_empty() {
            Some(self.original)
        } else {
            self.reduced.as_deref().map(|o| self.original.remaining(o))
        }
    }
}

impl Execution<'_> {
    pub(super) fn lookup<'a>(
        &self,
        options: &'a Options,
        docs: &[crate::prepare::Prepared],
    ) -> Result<Pending<'a>> {
        self.control.check()?;
        let mut plan = Pending {
            original: PassNeeds::measured(options, docs),
            reduced: None,
            hits: Vec::new(),
            missed: Vec::new(),
        };
        let Some((session, stream)) = self.control.branches.as_ref().zip(self.stream.as_deref())
        else {
            return Ok(plan);
        };
        for slice in Slice::for_options(plan.original, stream)? {
            if let Some((source, packed)) = session.load(&slice.key) {
                plan.hits.push(Hit {
                    slice,
                    source,
                    packed,
                });
            } else {
                plan.missed.push(slice);
            }
        }
        if !plan.hits.is_empty() && !plan.missed.is_empty() {
            let mut remaining = Box::new(options.clone());
            for hit in &plan.hits {
                hit.slice.group.skip(&mut remaining, options);
            }
            plan.reduced = Some(remaining);
        }
        Ok(plan)
    }

    pub(super) fn calculate(
        &self,
        input: Rows<'_>,
        plan: Pending<'_>,
        matrix: Option<&features::Shared<'_>>,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        self.control.check()?;
        let mut restored = Vec::with_capacity(plan.hits.len());
        for hit in &plan.hits {
            self.control.check_memory_now()?;
            let Some(cached) = hit.packed.restore() else {
                // An unreadable value invalidates the projected plan. Fall
                // back to the original isolated pass, including its own mask.
                drop(restored);
                return self.fresh(input, plan.original, None, progress);
            };
            restored.push(cached);
        }
        let mut result = if let Some(needs) = plan.needs() {
            self.fresh(input, needs, matrix, progress)?
        } else {
            progress(0.86, "已核对共享输入，复用独立分支");
            Computed::default()
        };
        if !plan.missed.is_empty()
            && let Some(session) = &self.control.branches
        {
            self.control.check_memory_now()?;
            for slice in plan.missed {
                // Move, measure, copy only if eligible, then put the result
                // back unchanged. Peak copy is at most one bounded slice.
                let mut part = slice.split(&mut result, plan.original.options);
                if let Some((packed, size)) = Packed::capture(&mut part) {
                    session.save(slice.key, packed, size);
                }
                part.tables.split_projection(&mut result.tables, |_| true);
                result.operations.append(&mut part.operations);
                if slice.clusters {
                    result.clusters = part.clusters;
                }
                self.control.check()?;
            }
        }
        for (hit, cached) in plan.hits.into_iter().zip(restored) {
            self.control.check_memory_now()?;
            hit.slice.restore(&mut result, &hit.source, cached);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
