use crate::workflow::{CatalogEntry, Compatibility, Workflow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

/// The edit model never contains a writable copy of the projected dictionary or results.
#[derive(Debug, Default, Deserialize)]
pub struct Workspace {
    pub recent_projects: Vec<Summary>,
    pub current_project: Option<Project>,
    pub corpus: Corpus,
    /// The installed built-ins share the compiler registry. Custom catalogs
    /// and workspace-specific table plugins receive an owned slice.
    pub node_definitions: std::borrow::Cow<'static, [CatalogEntry]>,
    pub port_compatibility: Compatibility,
    pub profiles: Vec<Value>,
    #[serde(default)]
    pub plugin_errors: Vec<Value>,
    #[serde(skip)]
    pub wasm_plugins: Vec<Value>,
    #[serde(skip)]
    pub models: Vec<textflow_models::Status>,
    #[serde(skip)]
    pub model_root: PathBuf,
    #[serde(skip)]
    pub model_space: Option<u64>,
    #[serde(default)]
    pub index_warnings: Vec<String>,
}

/// Immutable rows and their small projections are built together on the
/// workspace worker. Replacing a corpus always updates both projections.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(from = "Vec<Value>")]
pub struct Corpus {
    rows: Vec<Value>,
    // Build once on the workspace worker. A form edit or monitor refresh
    // must never scan all the text on the GPUI thread.
    sizes: Vec<(u64, bool)>,
    years: Vec<(String, usize)>,
    ranking: Vec<(String, usize)>,
    missing: Vec<(&'static str, usize)>,
    #[serde(skip)]
    dimension: &'static str,
}
impl std::ops::Deref for Corpus {
    type Target = [Value];
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}
impl Corpus {
    pub fn input_size(
        &self,
        indices: impl IntoIterator<Item = usize>,
    ) -> crate::resources::InputSize {
        let mut input = crate::resources::InputSize::default();
        for (bytes, cjk) in indices
            .into_iter()
            .filter_map(|i| self.sizes.get(i).copied())
        {
            input.documents = input.documents.saturating_add(1);
            input.text_bytes = input.text_bytes.saturating_add(bytes);
            input.max_text_bytes = input.max_text_bytes.max(bytes);
            input.cjk |= cjk;
        }
        input
    }
    pub fn as_slice(&self) -> &[Value] {
        &self.rows
    }
    pub fn years(&self) -> &[(String, usize)] {
        &self.years
    }
    pub fn top_sources(&self) -> (&'static str, &[(String, usize)]) {
        (self.dimension, &self.ranking)
    }
    /// Includes optional metadata. A missing field is not a rejected row.
    pub fn missing(&self) -> &[(&'static str, usize)] {
        &self.missing
    }
}
impl From<Vec<Value>> for Corpus {
    fn from(rows: Vec<Value>) -> Self {
        use crate::table;
        use textflow_kernels::runtime;
        if rows.is_empty() {
            return Self::default();
        }
        let sources = || {
            let sources = table::ranking(&rows, "source", 5);
            if sources.len() > 1 {
                return ("source", sources);
            }
            let institutions = table::ranking(&rows, "institution", 5);
            if institutions.len() > sources.len() {
                return ("institution", institutions);
            }
            if !sources.is_empty() {
                return ("source", sources);
            }
            ("source_profile", table::ranking(&rows, "source_profile", 5))
        };
        let coverage = || {
            let years = table::by_year(&rows);
            let year_count: usize = years.iter().map(|(_, count)| count).sum();
            let mut missing = vec![
                ("year", rows.len() - year_count),
                ("title", 0),
                ("raw_text", 0),
                ("institution", 0),
                ("source", 0),
            ];
            let mut sizes = Vec::with_capacity(rows.len());
            for row in &rows {
                let text = field(row, "raw_text");
                sizes.push((text.len() as u64, crate::resources::has_cjk(text)));
                for (key, n) in &mut missing[1..] {
                    *n += usize::from(table::missing(row, key));
                }
            }
            (years, missing, sizes)
        };
        let ((years, missing, sizes), (dimension, ranking)) =
            if rows.len() >= 16_384 && runtime::threads() > 1 {
                runtime::install(|| rayon::join(coverage, sources))
            } else {
                (coverage(), sources())
            };
        Self {
            rows,
            sizes,
            years,
            ranking,
            missing,
            dimension,
        }
    }
}

#[test]
fn one_source_can_still_have_several_institutions() {
    let rows = vec![
        json!({"source":"论文集","institution":"甲","year":" 2025 ","title":"  ","raw_text":"　 "}),
        json!({"source":"论文集","institution":"乙","year":"未填","title":"甲","raw_text":"甲乙"}),
        json!({"source":"论文集","institution":"乙","year":2025,"title":"A","raw_text":"x"}),
    ];
    let corpus = Corpus::from(rows);
    assert_eq!(
        corpus.top_sources(),
        ("institution", &[("乙".into(), 2), ("甲".into(), 1)][..])
    );
    assert_eq!(corpus.years(), &[("2025".into(), 2)]);
    assert_eq!(
        corpus.missing(),
        &[
            ("year", 1),
            ("title", 1),
            ("raw_text", 1),
            ("institution", 0),
            ("source", 0)
        ]
    );
    for &(key, n) in corpus.missing() {
        assert_eq!(
            n,
            corpus
                .iter()
                .filter(|r| crate::table::missing(r, key))
                .count()
        );
    }
}
#[test]
fn loaded_corpus_replaces_years_and_source_ranking_together() {
    let rows = json!([{"id":"A","year":"2000","source":"B"},{"year":1999,"source":"A"},{"year":2000,"source":"A"}]);
    let mut corpus: Corpus = serde_json::from_value(rows.clone()).unwrap();
    assert_eq!(corpus.as_slice(), rows.as_array().unwrap());
    assert_eq!(corpus.years(), [("1999".into(), 1), ("2000".into(), 2)]);
    assert_eq!(
        corpus.top_sources(),
        ("source", &[("A".into(), 2), ("B".into(), 1)][..])
    );
    corpus = vec![json!({"source":" ","institution":"研究院"})].into();
    assert!(corpus.years().is_empty());
    assert_eq!(
        corpus.top_sources(),
        ("institution", &[("研究院".into(), 1)][..])
    );
    corpus = vec![json!({"source_profile":"WoS"})].into();
    assert_eq!(
        corpus.top_sources(),
        ("source_profile", &[("WoS".into(), 1)][..])
    );
}

#[derive(Debug, Deserialize, PartialEq)]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub updated_at: String,
    pub document_count: usize,
    pub run_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    pub updated_at: String,
    pub source_files: Vec<Value>,
    #[serde(default)]
    pub table_sources: Vec<Value>,
    pub settings: Value,
    pub workflow_definitions: Vec<Workflow>,
    pub active_workflow_id: String,
    pub import_template: Value,
    pub dictionary_set: Dictionary,
    pub run_history: Vec<Value>,
    pub results: Value,
    pub result_counts: BTreeMap<String, usize>,
    pub corpus_resources: Vec<Value>,
    pub corpus_views: Vec<Value>,
    pub ingestion_specs: Vec<Value>,
    pub review_tasks: Vec<Value>,
    pub experiment_specs: Vec<Value>,
    pub artifact_records: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct Dictionary {
    pub collections: BTreeMap<String, Collection>,
}

#[derive(Debug, Deserialize)]
pub struct Collection {
    pub name: String,
    pub description: String,
    pub tables: Vec<Sheet>,
}

#[derive(Debug, Deserialize)]
pub struct Sheet {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub editable: bool,
    pub built_in: bool,
    pub enabled: bool,
    pub entry_count: usize,
}

impl Workspace {
    pub fn active_summary(&self) -> Option<&Summary> {
        let id = &self.current_project.as_ref()?.id;
        self.recent_projects.iter().find(|s| &s.id == id)
    }
    pub fn workflow(&self) -> Option<&Workflow> {
        self.current_project.as_ref()?.workflow()
    }
    pub fn definition(&self, kind: &str) -> Option<&CatalogEntry> {
        self.node_definitions.iter().find(|def| def.kind == kind)
    }
}

pub const RESULT_ORDER: &[&str] = &[
    "frequency_table",
    "term_document_table",
    "term_year_table",
    "cooccurrence_table",
    "similarity_table",
    "selected_feature_terms",
    "focus_term_summary",
    "keyword_result",
    "keyword_cluster_result",
    "topic_summary_table",
    "topic_term_table",
    "document_topic_table",
    "institution_keyword_cooccurrence",
    "institution_topic_cooccurrence",
    "clustering_result",
    "document_group_summary",
    "institution_group_summary",
    "graph_node_table",
    "graph_edge_table",
    "graph_metric_table",
    "community_table",
    "main_path_table",
    "link_prediction_table",
    "technology_indicator_table",
    "technology_classification_table",
    "audit_table",
    "metadata_audit_table",
];

/// A save carries only the edited graph and its original version. The editor
/// can borrow both, while the worker deserializes owned workflows.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowEdit<T> {
    Update { base: T, draft: T },
    Create { draft: T },
    Copy { draft: T },
}

impl WorkflowEdit<&Workflow> {
    pub fn patch(self, project_id: &str, prior_drafts: &[&Workflow]) -> Value {
        json!({"id":project_id, "workflow_edit":self, "prior_drafts":prior_drafts})
    }
}

impl Project {
    pub fn workflow(&self) -> Option<&Workflow> {
        self.workflow_definitions
            .iter()
            .find(|w| w.workflow_id == self.active_workflow_id)
    }
    pub fn latest(&self) -> Option<&Value> {
        self.run_history.last()
    }
    /// Use the project snapshot from which the draft was made.
    pub fn workflow_patch(&self, draft: &Workflow) -> Value {
        let edit = match self
            .workflow_definitions
            .iter()
            .find(|w| w.workflow_id == draft.workflow_id)
        {
            Some(base) => WorkflowEdit::Update { base, draft },
            None => WorkflowEdit::Create { draft },
        };
        edit.patch(&self.id, &[])
    }
    pub fn result_keys(&self) -> Vec<&str> {
        let mut keys = self
            .results
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys())
            .filter(|k| {
                k.as_str() != "report_files" && self.result_counts.get(*k).copied().unwrap_or(0) > 0
            })
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_by_key(|key| {
            RESULT_ORDER
                .iter()
                .position(|candidate| *candidate == textflow_compute::result_base(key))
                .unwrap_or(usize::MAX)
        });
        keys
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Progress {
    pub progress: f32,
    pub message: String,
    pub detail: Option<Value>,
}

impl Progress {
    pub(crate) fn admission(progress: f32, decision: &crate::resources::Decision) -> Self {
        Self {
            progress,
            message: format!(
                "{} · 预计 {}",
                decision.label(),
                crate::resources::bytes(decision.estimated_bytes)
            ),
            detail: Some(json!({"resources":decision})),
        }
    }
}

pub fn string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.to_owned(),
        _ => value.to_string(),
    }
}

pub fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

pub fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Old native tables stored a full precision share but no denominator. Do
/// not infer it from a (possibly thresholded, sorted or filtered) table.
pub fn retained_tokens(tf: u64, ratio: f64, recorded: Option<u64>) -> Option<u64> {
    if tf == 0 || !ratio.is_finite() || ratio <= 0. || ratio > 1. {
        return None;
    }
    let n = recorded.unwrap_or_else(|| (tf as f64 / ratio).round() as u64);
    (n >= tf && n <= (1 << 48) && (tf as f64 / n as f64 - ratio).abs() <= 4. * f64::EPSILON * ratio)
        .then_some(n)
}

pub fn split_terms(text: &str) -> Vec<String> {
    text.split([',', '，', ';', '；', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn timestamp(s: &str) -> String {
    if let Ok(when) = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        && let Ok(offset) = time::UtcOffset::local_offset_at(when)
    {
        let local = when.to_offset(offset);
        return format!("{} {:02}:{:02}", local.date(), local.hour(), local.minute());
    }
    s.chars().take(16).collect::<String>().replace('T', " ")
}

pub const DICTIONARIES: [&str; 8] = [
    "stopwords",
    "custom_lexicon",
    "phrase_lexicon",
    "synonym_map",
    "near_synonym_map",
    "standard_terms",
    "exclusion_terms",
    "regex_rules",
];

impl Workspace {
    /// Frozen column names from the selected source or historical artifact.
    pub fn artifact_columns(&self, artifact: &str) -> Vec<String> {
        self.artifact_schema(artifact).columns
    }
    pub fn artifact_schema(&self, artifact: &str) -> crate::views::Schema {
        self.current_project
            .iter()
            .flat_map(|p| {
                p.table_sources.iter().chain(
                    p.run_history
                        .iter()
                        .rev()
                        .flat_map(|r| rows(&r["artifacts"])),
                )
            })
            .find(|a| a["artifact_id"] == artifact || a["id"] == artifact)
            .map(crate::views::Schema::archive)
            .unwrap_or_default()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_phrases_without_losing_spaces_or_duplicates() {
        assert_eq!(
            split_terms("  信息 抽取，data mining； \n信息 抽取"),
            ["信息 抽取", "data mining", "信息 抽取"]
        );
    }
}
