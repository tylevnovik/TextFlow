use serde::{Deserialize, Serialize, Serializer};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Use the raw_text field and all preparation steps.
    #[default]
    Raw,
    /// Skip text cleaning and segmentation, still apply mapping and filters.
    Tokens,
    /// The audited input of the statistical nodes, already prepared.
    Filtered,
}

#[derive(Default, Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Document {
    pub doc_id: String,
    pub title: Option<String>,
    pub year: Option<i64>,
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub institution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filtered_tokens: Option<Vec<String>>,
    /// Optional additional fields used by corpus filters, aliases and deduplication.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Stopwords,
    ExclusionTerms,
    SynonymMap,
    NearSynonymMap,
    StandardTerms,
    PhraseLexicon,
    CustomLexicon,
    RegexRules,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stopwords => "stopwords",
            Self::ExclusionTerms => "exclusion_terms",
            Self::SynonymMap => "synonym_map",
            Self::NearSynonymMap => "near_synonym_map",
            Self::StandardTerms => "standard_terms",
            Self::PhraseLexicon => "phrase_lexicon",
            Self::CustomLexicon => "custom_lexicon",
            Self::RegexRules => "regex_rules",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Rule {
    pub kind: Kind,
    #[serde(default)]
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LanguageMode {
    #[default]
    Mixed,
    Auto,
    Zh,
    En,
}
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TokenizerBackend {
    #[default]
    Default,
    JiebaExact,
    Character,
}
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NormalizationOrder {
    #[default]
    NumbersFirst,
    DatesFirst,
}
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    #[default]
    Priority,
    FirstMatch,
}

/// The legacy Rust wire format has implicit TF-IDF. Keep that default out
/// of serialization so existing requests retain their input digest.
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeywordMethod {
    #[default]
    Tfidf,
    Yake,
    Auto,
    #[serde(rename = "textrank", alias = "text_rank")]
    TextRank,
    #[serde(rename = "positionrank", alias = "position_rank")]
    PositionRank,
    #[serde(rename = "topicrank", alias = "topic_rank")]
    TopicRank,
    #[serde(rename = "multipartiterank", alias = "multipartite_rank")]
    MultipartiteRank,
    Rake,
    #[serde(alias = "cvalue")]
    CValue,
    #[serde(alias = "ncvalue")]
    NcValue,
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SimilarityMethod {
    #[default]
    Cosine,
    Jaccard,
    Dice,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}
fn unchanged_order(v: &bool) -> bool {
    *v
}
fn one(value: &usize) -> bool {
    *value == 1
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub strip_html: bool,
    pub strip_urls: bool,
    pub strip_email: bool,
    pub strip_phone: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub strip_control_chars: bool,
    pub lowercase_english: bool,
    pub full_half_width_normalize: bool,
    pub remove_emoji: bool,
    pub normalize_punctuation: bool,
    pub normalize_whitespace: bool,
    pub remove_special_chars: bool,
    pub convert_traditional_to_simplified: bool,
    pub normalize_numbers: bool,
    pub normalize_time_expr: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub normalization_order: NormalizationOrder,
    pub apply_regex_rules: bool,
    pub first_match: bool,
    // Omit new defaults to preserve the canonical digest of older requests.
    #[serde(skip_serializing_if = "is_default")]
    pub language_mode: LanguageMode,
    #[serde(skip_serializing_if = "is_default")]
    pub tokenizer_backend: TokenizerBackend,
    #[serde(skip_serializing_if = "is_default")]
    pub preserve_english_case: bool,
    #[serde(skip_serializing_if = "unchanged_order")]
    pub keep_original_order: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub conflict_resolution: ConflictResolution,
    #[serde(skip_serializing_if = "is_default")]
    pub filter_by_pos: bool,
    pub use_custom_lexicon: bool,
    pub use_phrase_lexicon: bool,
    pub preserve_domain_phrases: bool,
    pub split_hyphenated_terms: bool,
    pub split_slash_terms: bool,
    pub normalize_camel_case: bool,
    pub min_token_length_before_filter: usize,
    pub enable_ngrams: bool,
    pub ngram_min: usize,
    pub ngram_max: usize,
    pub apply_standard_terms: bool,
    pub apply_synonym_map: bool,
    pub apply_near_synonym_map: bool,
    pub apply_stopwords: bool,
    pub apply_exclusion_terms: bool,
    pub min_token_length: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub max_token_length: usize,
    pub min_term_frequency: usize,
    #[serde(skip_serializing_if = "one")]
    pub min_document_frequency: usize,
    pub filter_numeric_tokens: bool,
    pub keep_single_char_important_terms: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub tuning: crate::AnalysisTuning,
    pub cooccurrence_window: usize,
    pub min_cooccurrence: usize,
    pub frequency: bool,
    pub term_document: bool,
    pub term_year: bool,
    pub cooccurrence: bool,
    pub similarity: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub similarity_method: SimilarityMethod,
    pub min_similarity: f64,
    pub similarity_top_k: usize,
    pub feature_terms: bool,
    pub feature_term_count: Option<usize>,
    pub keywords: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub keyword_method: KeywordMethod,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic: Option<Box<crate::semantic::Plan>>,
    pub top_k_per_doc: usize,
    pub top_k_project: usize,
    pub institution_keywords: bool,
    pub document_clusters: bool,
    pub keyword_clusters: bool,
    pub institution_topics: bool,
    pub cluster_k: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches: Option<VectorBranches>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<crate::Focus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_compare: Option<crate::Comparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyness: Option<crate::Comparison>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cluster_evaluation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_model: Option<crate::TopicModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<crate::Network>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technology: Option<crate::Technology>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub institution_topic_k: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub corpus_stages: Vec<crate::CorpusStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corpus_graph: Option<crate::CorpusProgram>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub table_steps: Vec<crate::TableStep>,
    /// Additional independent sets of analyses over the same filtered corpus.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub analysis_passes: Vec<crate::AnalysisPass>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub text_routes: Vec<crate::TextRoute>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview_stages: bool,
    pub audit: bool,
    pub include_tokens: bool,
}

/// Independent inputs in a saved workflow. The feature selector only
/// constrains its own downstream term clusters, never unrelated branches.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorBranches {
    pub keyword_cluster_k: usize,
    pub similarity_feature_count: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strip_html: true,
            strip_urls: true,
            strip_email: false,
            strip_phone: false,
            strip_control_chars: false,
            lowercase_english: true,
            full_half_width_normalize: true,
            remove_emoji: false,
            normalize_punctuation: true,
            normalize_whitespace: true,
            remove_special_chars: false,
            convert_traditional_to_simplified: false,
            normalize_numbers: false,
            normalize_time_expr: false,
            normalization_order: NormalizationOrder::NumbersFirst,
            apply_regex_rules: true,
            first_match: false,
            language_mode: LanguageMode::Mixed,
            tokenizer_backend: TokenizerBackend::Default,
            preserve_english_case: false,
            keep_original_order: true,
            conflict_resolution: ConflictResolution::Priority,
            filter_by_pos: false,
            use_custom_lexicon: true,
            use_phrase_lexicon: true,
            preserve_domain_phrases: true,
            split_hyphenated_terms: true,
            split_slash_terms: false,
            normalize_camel_case: true,
            min_token_length_before_filter: 1,
            enable_ngrams: false,
            ngram_min: 2,
            ngram_max: 2,
            apply_standard_terms: true,
            apply_synonym_map: true,
            apply_near_synonym_map: true,
            apply_stopwords: true,
            apply_exclusion_terms: true,
            min_token_length: 2,
            max_token_length: 0,
            min_term_frequency: 1,
            min_document_frequency: 1,
            filter_numeric_tokens: false,
            keep_single_char_important_terms: true,
            tuning: Default::default(),
            cooccurrence_window: 5,
            min_cooccurrence: 2,
            frequency: true,
            term_document: true,
            term_year: true,
            cooccurrence: true,
            similarity: false,
            similarity_method: SimilarityMethod::default(),
            min_similarity: 0.2,
            similarity_top_k: 200,
            feature_terms: false,
            feature_term_count: None,
            keywords: false,
            keyword_method: KeywordMethod::default(),
            semantic: None,
            top_k_per_doc: 10,
            top_k_project: 100,
            institution_keywords: false,
            document_clusters: false,
            keyword_clusters: false,
            institution_topics: false,
            cluster_k: 4,
            branches: None,
            focus: None,
            group_compare: None,
            keyness: None,
            cluster_evaluation: false,
            topic_model: None,
            network: None,
            technology: None,
            institution_topic_k: None,
            corpus_stages: Vec::new(),
            corpus_graph: None,
            table_steps: Vec::new(),
            analysis_passes: Vec::new(),
            text_routes: Vec::new(),
            preview_stages: false,
            audit: true,
            include_tokens: false,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    #[serde(default)]
    pub stage: Stage,
    pub documents: Vec<Document>,
    #[serde(default)]
    /// Immutable and shareable across matrix variants, identical JSON shape.
    pub rules: Arc<[Rule]>,
    #[serde(default)]
    pub options: Options,
}

impl Query {
    /// One wire layout for normal serialization and for a bound dictionary.
    /// A new input field requires an explicit update to the destructuring.
    pub(crate) fn wire<'a, R: Serialize + ?Sized>(
        &'a self,
        dictionary: &'a R,
    ) -> impl Serialize + 'a {
        #[derive(Serialize)]
        #[serde(rename = "Query")]
        struct Wire<'a, R: ?Sized> {
            stage: Stage,
            documents: &'a [Document],
            rules: &'a R,
            options: &'a Options,
        }
        let Self {
            stage,
            documents,
            rules: _,
            options,
        } = self;
        Wire {
            stage: *stage,
            documents,
            rules: dictionary,
            options,
        }
    }
}
impl Serialize for Query {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.wire(&self.rules).serialize(serializer)
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    /// Host-only admission record, excluded from the canonical query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<crate::resources::Decision>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<crate::RouteSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<crate::Reuse>,
    pub engine: &'static str,
    pub version: &'static str,
    pub input_sha256: String,
    pub stage: Stage,
    pub options: Options,
    pub document_count: usize,
    pub token_count: usize,
    pub enabled_rules: usize,
    pub batches: Vec<&'static str>,
    pub clusters: Clusters,
    /// Worker budget. Small partitions still use sequential kernels.
    pub parallelism: usize,
    pub parallel_branches: bool,
    pub statistics_ms: f64,
    pub preparation_ms: f64,
    pub vectors_ms: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stage_previews: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub operations: std::collections::BTreeMap<String, StageRun>,
    /// Original token counts in each retained stream's row order. Only present
    /// when a keyword operation actually excluded appended n-grams. Keep this
    /// next to the audit, outside the user-facing token table and its exports.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keyword_prefixes: std::collections::BTreeMap<String, Vec<usize>>,
    pub duration_ms: f64,
    pub tables: Tables,
}

/// Pass the owning operation's details, resolving shared semantic runs first.
/// A sibling using the same token stream may still consume the whole table.
pub fn excludes_appended_ngrams(details: &serde_json::Value) -> bool {
    [
        &details["boundaries"],
        &details["analysis"]["keywords"]["content_embedding"]["boundaries"],
    ]
    .into_iter()
    .any(|bounds| {
        bounds["excluded_appended_ngrams"]
            .as_u64()
            .is_some_and(|n| n > 0)
    })
}

#[derive(Debug, Default, Serialize)]
pub struct Tables {
    pub frequency_table: Vec<Frequency>,
    pub term_document_table: Vec<TermDoc>,
    pub term_year_table: Vec<TermYear>,
    pub cooccurrence_table: Vec<Cooccurrence>,
    pub similarity_table: Vec<Similarity>,
    pub selected_feature_terms: Vec<FeatureTerm>,
    pub keyword_result: Vec<Keyword>,
    pub institution_keyword_cooccurrence: Vec<InstitutionKeyword>,
    pub clustering_result: Vec<DocumentCluster>,
    pub keyword_cluster_result: Vec<KeywordCluster>,
    pub topic_summary_table: Vec<Topic>,
    pub institution_topic_cooccurrence: Vec<InstitutionTopic>,
    pub audit_table: Vec<Audit>,
    pub filtered_documents: Vec<TokenRow>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<&'static str, Vec<serde_json::Value>>,
    #[serde(flatten)]
    pub instances: std::collections::BTreeMap<String, crate::Instance>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Audit {
    pub doc_id: Arc<str>,
    pub position: Option<usize>,
    pub source_term: String,
    pub target_term: Option<String>,
    pub rule_type: std::borrow::Cow<'static, str>,
    pub rule_key: String,
    pub rule_entry_id: String,
    pub occurrences: usize,
    pub action: std::borrow::Cow<'static, str>,
}

#[derive(Debug, Serialize)]
pub struct TokenRow {
    pub doc_id: Arc<str>,
    pub filtered_tokens: Vec<String>,
    pub phrase_hits: Vec<String>,
}

fn year_cell<S: Serializer>(value: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(y) => s.serialize_i64(*y),
        None => s.serialize_str(""),
    }
}

#[derive(Debug, Serialize)]
pub struct Frequency {
    pub term: String,
    pub tf: usize,
    pub df: usize,
    #[serde(serialize_with = "year_cell")]
    pub first_year: Option<i64>,
    #[serde(serialize_with = "year_cell")]
    pub last_year: Option<i64>,
    pub ratio: f64,
    pub word_length: usize,
    pub avg_per_doc: f64,
}
#[derive(Debug, Serialize)]
pub struct TermDoc {
    pub term: Arc<str>,
    pub doc_id: Arc<str>,
    pub title: Arc<str>,
    #[serde(serialize_with = "year_cell")]
    pub year: Option<i64>,
    pub source: Arc<str>,
    pub term_count_in_doc: usize,
}
#[derive(Debug, Serialize)]
pub struct TermYear {
    pub term: Arc<str>,
    pub year: i64,
    pub tf_in_year: usize,
    pub df_in_year: usize,
    pub ratio_in_year: f64,
}
#[derive(Debug, Serialize)]
pub struct Cooccurrence {
    pub term_a: Arc<str>,
    pub term_b: Arc<str>,
    pub cooccurrence_count: usize,
    pub score: f64,
}
#[derive(Debug, Serialize)]
pub struct Similarity {
    pub doc_id_a: Arc<str>,
    pub doc_id_b: Arc<str>,
    pub title_a: Arc<str>,
    pub title_b: Arc<str>,
    pub year_a: Option<i64>,
    pub year_b: Option<i64>,
    pub institution_a: Option<Arc<str>>,
    pub institution_b: Option<Arc<str>>,
    pub similarity: f64,
    pub similarity_method: &'static str,
}

#[derive(Debug, Serialize)]
pub struct FeatureTerm {
    pub term: String,
    pub score: f64,
    pub selected: bool,
    pub source: &'static str,
    pub rank: usize,
}

#[derive(Debug, Serialize)]
pub struct Keyword {
    pub scope: &'static str,
    pub doc_id: Option<Arc<str>>,
    pub keyword: Arc<str>,
    pub score: f64,
    pub rank: usize,
}

#[derive(Debug, Serialize)]
pub struct InstitutionKeyword {
    pub institution: Arc<str>,
    pub keyword: Arc<str>,
    pub cooccurrence_count: usize,
    pub year: Option<i64>,
    pub score: f64,
}
#[derive(Debug, Default, Serialize)]
pub struct Clusters {
    pub documents: Option<ClusterInfo>,
    pub terms: Option<ClusterInfo>,
}
#[derive(Debug, Serialize)]
pub struct ClusterInfo {
    pub method: &'static str,
    pub requested: usize,
    pub groups: usize,
    pub zero_rows: usize,
    pub iterations: usize,
    pub converged: bool,
}

#[derive(Debug, Serialize)]
pub struct DocumentCluster {
    pub doc_id: Arc<str>,
    pub cluster_id: usize,
    pub x: f64,
    pub y: f64,
    pub title: Arc<str>,
    pub year: Option<i64>,
    pub source: Arc<str>,
    pub institution: Option<Arc<str>>,
    pub topic_label: Arc<str>,
    pub distance_to_centroid: f64,
}

#[derive(Debug, Serialize)]
pub struct KeywordCluster {
    pub term: String,
    pub cluster_id: usize,
    pub distance_to_centroid: f64,
    pub is_label_term: bool,
    pub topic_label: Arc<str>,
}

#[derive(Debug, Serialize)]
pub struct Topic {
    pub topic_id: usize,
    pub topic_label: Arc<str>,
    pub topic_algorithm: &'static str,
    pub document_count: usize,
    pub average_topic_score: f64,
    pub top_terms: String,
}

#[derive(Debug, Serialize)]
pub struct InstitutionTopic {
    pub institution: Arc<str>,
    pub topic_id: usize,
    pub topic_label: Arc<str>,
    pub cooccurrence_count: usize,
    pub representative_terms: Vec<Arc<str>>,
    pub year: Option<i64>,
}
impl Options {
    /// All text paths read from the same immutable rule snapshot. Individual
    /// tokenizers still decide independently whether to apply these rules.
    pub fn uses_regex_rules(&self) -> bool {
        self.apply_regex_rules || self.text_routes.iter().any(|r| r.options.apply_regex_rules)
    }

    pub fn enable_all(&mut self) {
        self.frequency = true;
        self.term_document = true;
        self.term_year = true;
        self.cooccurrence = true;
        self.similarity = true;
        self.feature_terms = true;
        self.keywords = true;
        self.institution_keywords = true;
        self.document_clusters = true;
        self.keyword_clusters = true;
        self.institution_topics = true;
        self.audit = true;
        self.include_tokens = true;
    }
}
#[derive(Debug, Serialize, Clone)]
pub struct StageRun {
    pub method: &'static str,
    pub duration_ms: f64,
    pub input_count: usize,
    pub output_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub details: serde_json::Value,
}
impl StageRun {
    pub(crate) fn elapsed(
        clock: std::time::Instant,
        method: &'static str,
        input_count: usize,
        output_count: usize,
    ) -> Self {
        Self {
            method,
            duration_ms: clock.elapsed().as_secs_f64() * 1000.,
            input_count,
            output_count,
            samples: vec![],
            details: serde_json::Value::Null,
        }
    }
}
