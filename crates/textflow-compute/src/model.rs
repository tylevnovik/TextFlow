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
    pub raw_text: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_filtered_tokens"
    )]
    pub filtered_tokens: Option<Vec<String>>,
    /// Optional additional fields used by corpus filters, aliases and deduplication.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
}

// Filtered input is immutable during analysis. Discard geometric growth
// slack before materializing the next document, keeping the public Vec API.
fn read_filtered_tokens<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Ok(Option::<Box<[String]>>::deserialize(input)?.map(Vec::from))
}

/// A display label generated at import is never an analytical title. Older
/// projects have no explicit origin. In that case only an exact match with
/// the recorded source stem is treated as a generated title.
pub fn title_from_filename(title: &str, extra: &serde_json::Value) -> bool {
    match extra["_title_origin"].as_str() {
        Some("filename") => true,
        Some("field" | "edited") => false,
        _ => extra["_source_file_name"]
            .as_str()
            .and_then(|name| std::path::Path::new(name).file_stem())
            .is_some_and(|stem| stem == title),
    }
}

/// Recover hard field boundaries for source alignment without changing the
/// saved original, the token stream, or the text seen by semantic models.
pub fn keyword_context<'a>(text: &'a str, breaks: &serde_json::Value) -> std::borrow::Cow<'a, str> {
    let Some(offsets) = breaks.as_array().filter(|v| !v.is_empty()) else {
        return text.into();
    };
    let mut context = String::with_capacity(text.len().saturating_add(offsets.len()));
    let mut start = 0;
    for pos in offsets
        .iter()
        .filter_map(|v| usize::try_from(v.as_u64()?).ok())
    {
        if pos > start && pos < text.len() && text.is_char_boundary(pos) {
            context.push_str(&text[start..pos]);
            context.push('\n');
            start = pos;
        }
    }
    context.push_str(&text[start..]);
    context.into()
}

impl Document {
    pub(crate) fn synthetic_title(&self) -> bool {
        title_from_filename(
            self.title.as_deref().unwrap_or_default(),
            &self.metadata["extra_metadata"],
        )
    }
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
/// Explicit compatibility profile for saved tokenizers from Studio 0.4.4.
/// New substring users can still use Unicode words and canonical phrase keys.
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhraseMatching {
    #[default]
    Word,
    Substring,
    Legacy,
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
    /// Ordered, non-overlapping source slices for this text path. None means
    /// the complete snapshot, Some([]) is an explicit empty selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictionary_spans: Option<Vec<std::ops::Range<usize>>>,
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
    /// An explicit choice is independent of how duplicate mappings are ranked.
    /// A request without this field retains its recorded two-mode behaviour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_rewritten_stopwords: Option<bool>,
    #[serde(skip_serializing_if = "is_default")]
    pub filter_by_pos: bool,
    pub use_custom_lexicon: bool,
    pub use_phrase_lexicon: bool,
    pub preserve_domain_phrases: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub phrase_matching: PhraseMatching,
    #[serde(skip_serializing_if = "is_default")]
    pub english_lemma: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lemma_exceptions_text: String,
    #[serde(skip_serializing_if = "is_default")]
    pub protect_negations: bool,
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
    /// Count document membership in the already fitted keyword groups.
    /// One document may contribute to several groups, once to each.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub institution_keyword_members: bool,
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
    /// Explicit document projection. Omitted from analysis-only workflows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_output: Option<DocumentOutput>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentOutput {
    Corpus,
    Clean,
    Normalized,
    Focus,
}

/// Independent inputs in a saved workflow. The feature selector only
/// constrains its own downstream term clusters, never unrelated branches.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorBranches {
    pub keyword_cluster_k: usize,
    pub similarity_feature_count: Option<usize>,
    /// First-generation v2 workflows linked institution topics directly
    /// to their token stream, independently of keyword clustering.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub institution_topic_from_tokens: bool,
}

impl Options {
    pub(crate) fn institution_topic_from_tokens(&self) -> bool {
        self.branches
            .as_ref()
            .is_some_and(|b| b.institution_topic_from_tokens)
    }
}

impl Options {
    pub fn checks_after_rewrite(&self) -> bool {
        self.check_rewritten_stopwords
            .unwrap_or(self.conflict_resolution != ConflictResolution::FirstMatch)
    }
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
            dictionary_spans: None,
            first_match: false,
            language_mode: LanguageMode::Mixed,
            tokenizer_backend: TokenizerBackend::Default,
            preserve_english_case: false,
            keep_original_order: true,
            conflict_resolution: ConflictResolution::Priority,
            check_rewritten_stopwords: None,
            filter_by_pos: false,
            use_custom_lexicon: true,
            use_phrase_lexicon: true,
            preserve_domain_phrases: true,
            phrase_matching: PhraseMatching::Word,
            english_lemma: false,
            lemma_exceptions_text: String::new(),
            protect_negations: false,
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
            institution_keyword_members: false,
            corpus_stages: Vec::new(),
            corpus_graph: None,
            table_steps: Vec::new(),
            analysis_passes: Vec::new(),
            text_routes: Vec::new(),
            preview_stages: false,
            audit: true,
            include_tokens: false,
            document_output: None,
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

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// Operator (or @node for a published instance) to source attempt.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub checkpoints: std::collections::BTreeMap<String, String>,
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
    pub preparation: Preparation,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub phrase_labels: std::collections::BTreeMap<String, String>,
    pub enabled_rules: usize,
    /// Digest of the selected rules on this route. The request still has
    /// its own complete dictionary digest for exact snapshot validation.
    #[serde(skip)]
    pub(crate) scoped_dictionary: Option<String>,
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

/// First rejecting step wins. Language exclusions count unmatched runs,
/// unrecognized counts individual symbols, all other drops count tokens.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Preparation {
    pub empty_documents: usize,
    pub input_documents: usize,
    pub clean_documents: usize,
    pub normalized_documents: usize,
    pub tokenized_documents: usize,
    pub tokenized_terms: usize,
    pub dictionary_documents: usize,
    pub dictionary_terms: usize,
    pub unrecognized: usize,
    pub language: usize,
    pub before_filter_length: usize,
    pub exclusion: usize,
    pub stopwords: usize,
    pub min_length: usize,
    pub max_length: usize,
    pub numeric: usize,
    pub min_tf: usize,
    pub min_df: usize,
    pub pos: usize,
}

impl std::ops::AddAssign for Preparation {
    fn add_assign(&mut self, rhs: Self) {
        self.empty_documents += rhs.empty_documents;
        self.input_documents += rhs.input_documents;
        self.clean_documents += rhs.clean_documents;
        self.normalized_documents += rhs.normalized_documents;
        self.tokenized_documents += rhs.tokenized_documents;
        self.tokenized_terms += rhs.tokenized_terms;
        self.dictionary_documents += rhs.dictionary_documents;
        self.dictionary_terms += rhs.dictionary_terms;
        self.unrecognized += rhs.unrecognized;
        self.language += rhs.language;
        self.before_filter_length += rhs.before_filter_length;
        self.exclusion += rhs.exclusion;
        self.stopwords += rhs.stopwords;
        self.min_length += rhs.min_length;
        self.max_length += rhs.max_length;
        self.numeric += rhs.numeric;
        self.min_tf += rhs.min_tf;
        self.min_df += rhs.min_df;
        self.pos += rhs.pos;
    }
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

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tables {
    /// Project-only auxiliary artifacts. A generic data export must not disclose
    /// the identifiers of excluded documents by default.
    #[serde(skip)]
    pub document_changes: Vec<crate::DocumentChanges>,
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
    /// Bits are group IDs (maximum 32), in this exact prepared document
    /// stream's order. Private to archive creation, not a new public table.
    #[serde(skip)]
    #[doc(hidden)]
    pub group_membership: Arc<[u32]>,
    pub audit_table: Vec<Audit>,
    pub filtered_documents: Vec<TokenRow>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<&'static str, Vec<serde_json::Value>>,
    #[serde(flatten)]
    pub instances: std::collections::BTreeMap<String, crate::Instance>,
    /// Kept apart from user rows. Stage details retain the complete declaration.
    #[serde(skip)]
    pub declared_columns: std::collections::BTreeMap<String, Vec<String>>,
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

#[derive(Debug, Clone, Serialize)]
pub struct TokenRow {
    pub doc_id: Arc<str>,
    pub year: Option<i64>,
    pub filtered_tokens: Vec<String>,
    pub phrase_hits: Vec<String>,
}

fn year_cell<S: Serializer>(value: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(y) => s.serialize_i64(*y),
        None => s.serialize_str(""),
    }
}

#[derive(Debug, Clone, Serialize)]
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
    /// After upstream filtering and focus, before frequency-table thresholds.
    pub retained_tokens: usize,
    pub documents_in_scope: usize,
    pub coverage_ratio: f64,
}
#[derive(Debug, Clone, Serialize)]
pub struct TermDoc {
    pub term: Arc<str>,
    pub doc_id: Arc<str>,
    pub title: Arc<str>,
    #[serde(serialize_with = "year_cell")]
    pub year: Option<i64>,
    pub source: Arc<str>,
    pub term_count_in_doc: usize,
    /// One-based position within the branch before the relation is sorted.
    /// A document may produce many rows or none. Never use this as an ID.
    pub document_order: usize,
}
#[derive(Debug, Clone, Serialize)]
pub struct TermYear {
    pub term: Arc<str>,
    pub year: i64,
    pub tf_in_year: usize,
    pub df_in_year: usize,
    pub ratio_in_year: f64,
}
#[derive(Debug, Clone, Serialize, Default)]
pub struct Cooccurrence {
    pub term_a: Arc<str>,
    pub term_b: Arc<str>,
    pub cooccurrence_count: usize,
    pub document_support: usize,
    pub count_unit: &'static str,
    pub score: f64,
    pub score_method: &'static str,
    pub unit_support_a: usize,
    pub unit_support_b: usize,
    pub total_units: usize,
}
#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct FeatureTerm {
    pub term: String,
    pub score: f64,
    pub selected: bool,
    pub source: &'static str,
    pub rank: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Keyword {
    pub scope: &'static str,
    pub doc_id: Option<Arc<str>>,
    pub keyword: Arc<str>,
    pub score: f64,
    pub rank: usize,
    /// Actual candidate fields, unioned over contributing documents for a
    /// project result. This never includes a generated display title.
    pub source_fields: &'static str,
    /// Number of document top-k lists supporting this aggregate. A corpus
    /// ranker does not use this aggregation and leaves the value empty.
    pub document_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstitutionKeyword {
    pub institution: Arc<str>,
    pub keyword: Arc<str>,
    pub cooccurrence_count: usize,
    pub contribution: f64,
    pub counting: crate::tuning::InstitutionCounting,
    pub year: Option<i64>,
    pub score: f64,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct Clusters {
    pub documents: Option<ClusterInfo>,
    pub terms: Option<ClusterInfo>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ClusterInfo {
    pub method: &'static str,
    pub requested: usize,
    pub groups: usize,
    pub zero_rows: usize,
    pub iterations: usize,
    pub converged: bool,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct KeywordCluster {
    pub term: String,
    pub cluster_id: usize,
    pub distance_to_centroid: f64,
    pub is_label_term: bool,
    pub topic_label: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Topic {
    pub topic_id: usize,
    pub topic_label: Arc<str>,
    pub topic_algorithm: &'static str,
    pub document_count: usize,
    pub average_topic_score: f64,
    pub top_terms: String,
    /// Quality diagnostics apply to the published topic model only.
    #[serde(flatten)]
    pub diagnostics: Option<TopicDiagnostics>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TopicDiagnostics {
    pub topic_coherence_npmi: Option<f64>,
    pub topic_pair_count: usize,
    pub topic_term_count: usize,
    pub topic_exclusivity: Option<f64>,
    pub topic_diversity: Option<f64>,
    pub topic_stability: Option<f64>,
    pub topic_stability_runs: usize,
    pub topic_matched_runs: usize,
    pub label_locked: bool,
    pub label_source: &'static str,
    pub label_similarity: Option<f64>,
    pub original_topic_label: Arc<str>,
    pub topic_year_counts: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstitutionTopic {
    pub institution: Arc<str>,
    pub topic_id: usize,
    pub topic_label: Arc<str>,
    pub cooccurrence_count: usize,
    pub contribution: f64,
    pub counting: crate::tuning::InstitutionCounting,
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
    pub fn reuse(&mut self) {
        use serde_json::{Value, json};
        self.duration_ms = 0.;
        if let Some(fields) = self.details.as_object_mut() {
            if let Some(batches) = fields.get_mut("batches").and_then(Value::as_array_mut) {
                for batch in batches.iter_mut().filter(|b| b["inferred"].is_number()) {
                    let inputs = batch["inputs"].as_u64().unwrap_or_default();
                    batch["checkpoint_inputs"] = inputs.into();
                    for key in [
                        "cache_hits",
                        "inferred",
                        "batches",
                        "repeated",
                        "duration_ms",
                        "truncated",
                    ] {
                        batch[key] = 0.into();
                    }
                    batch["cache_policy"] = "checkpoint".into();
                    batch["engine"] = Value::Null;
                    batch["groups"] = json!([]);
                }
            }
            for key in ["scan_ms", "shared_group_index", "shared_model"] {
                fields.remove(key);
            }
        }
    }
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
