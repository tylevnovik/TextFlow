//! Cache only document-local work. Frequency thresholds, metadata-dependent
//! projections, global rankings, graph analysis and exports always see the
//! current selected corpus. An expired or damaged row is an ordinary miss.
use crate::{
    Audit, Document, Options, Rule,
    prepare::{BeforeFilter, EarlyDrops, Prepared, Program},
};
use anyhow::Result;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use textflow_kernels::runtime;

/// Cache storage belongs to the caller. The library alone defines the cache
/// identity, validity checks, and exactly where reuse may occur.
pub trait RowCache {
    /// Optional session-local instruction cache. Row-only implementations
    /// remain independent of the lifetime of compiled dictionaries.
    fn programs(&mut self) -> Option<&mut crate::ProgramCache> {
        None
    }
    fn load(&mut self, id: &str, key: &[u8; 32]) -> Option<Vec<u8>>;
    fn put(&mut self, id: &str, key: &[u8; 32], record: &[u8]);
}

#[derive(Default, Debug, Serialize, Clone)]
pub struct Reuse {
    pub hits: usize,
    pub program_reused: bool,
    pub changed: Vec<String>,
    pub misses: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_from: Option<usize>,
}

#[derive(Serialize, Deserialize)]
struct Stored<T, P, A, V> {
    tokens: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    keyword_end: Option<usize>,
    phrases: P,
    audit: A,
    preview: V,
    #[serde(default, skip_serializing_if = "EarlyDrops::empty")]
    early: EarlyDrops,
}
type Materialized = Stored<Vec<String>, Vec<String>, Vec<Audit>, Option<Box<serde_json::Value>>>;

pub(crate) fn preparation_options(
    o: &Options,
    including_filter: bool,
) -> Result<serde_json::Value> {
    // New options affect identity by default. Exclude only the operations
    // explicitly known to run after per-document preparation.
    let mut normalized = serde_json::to_value(o)?;
    let map = normalized.as_object_mut().unwrap();
    map.shift_remove("analysis_passes");
    map.shift_remove("text_routes");
    for k in [
        "corpus_stages",
        "corpus_graph",
        "table_steps",
        "group_compare",
        "keyness",
        "cluster_evaluation",
        "min_token_length",
        "max_token_length",
        "min_term_frequency",
        "min_document_frequency",
        "filter_numeric_tokens",
        "filter_by_pos",
        "keep_single_char_important_terms",
        "frequency",
        "term_document",
        "term_year",
        "cooccurrence",
        "min_cooccurrence",
        "cooccurrence_window",
        "tuning",
        "keywords",
        "top_k_per_doc",
        "keyword_method",
        "semantic",
        "top_k_project",
        "similarity",
        "similarity_method",
        "min_similarity",
        "similarity_top_k",
        "feature_terms",
        "feature_term_count",
        "document_clusters",
        "keyword_clusters",
        "institution_keywords",
        "institution_topics",
        "cluster_k",
        "branches",
        "focus",
        "topic_model",
        "institution_topic_k",
        "institution_keyword_members",
        "network",
        "technology",
        "include_tokens",
    ] {
        if !including_filter
            || !matches!(
                k,
                "min_token_length"
                    | "max_token_length"
                    | "min_term_frequency"
                    | "min_document_frequency"
                    | "filter_numeric_tokens"
                    | "filter_by_pos"
                    | "keep_single_char_important_terms"
            )
        {
            // preserve_order makes remove() swap in the final field. A
            // conditional field like filter_by_pos must not reorder the
            // remaining keys of this serialized cache identity.
            map.shift_remove(k);
        }
    }
    Ok(normalized)
}
/// Use only alongside a digest of this path's selected rules. Offsets into a
/// shared snapshot can change when an unrelated branch edits its own rules.
pub(crate) fn scoped_options(o: &Options, including_filter: bool) -> Result<serde_json::Value> {
    let mut normalized = preparation_options(o, including_filter)?;
    normalized
        .as_object_mut()
        .unwrap()
        .shift_remove("dictionary_spans");
    Ok(normalized)
}
pub(crate) fn prefix(o: &Options, dictionary_digest: &str, cjk: bool) -> Result<Sha256> {
    let normalized = scoped_options(o, false)?;
    // Keep the dictionary's canonical hash, never the mutable DB version or
    // the table count. Every edit and priority change invalidates old entries.
    let normalized = serde_json::to_vec(&(
        // v6 carries Unicode segmentation, phrase identities and drop counts.
        "text-preparation-v6",
        env!("CARGO_PKG_VERSION"),
        normalized,
        cjk,
        dictionary_digest,
    ))?;
    let mut hash = Sha256::new();
    hash.update(normalized);
    Ok(hash)
}
fn row_key(seed: &Sha256, row: &Document) -> [u8; 32] {
    let mut h = seed.clone();
    h.update((row.doc_id.len() as u64).to_le_bytes());
    h.update(row.doc_id.as_bytes());
    h.update(row.raw_text.as_deref().unwrap_or("").as_bytes());
    h.finalize().into()
}

fn checksum(key: &[u8; 32], bytes: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(key);
    hash.update(bytes);
    hash.finalize().into()
}

fn restore(
    payload: &[u8],
    key: &[u8; 32],
    doc: &Document,
    preview: bool,
    needs_prefix: bool,
) -> Option<Prepared> {
    let (tag, bytes) = payload.split_at_checked(32)?;
    if tag != checksum(key, bytes) {
        return None;
    }
    let stored: Materialized = serde_json::from_slice(bytes).ok()?;
    // Older rows lack the split. Only ordered n-gram streams need to be
    // regenerated. Never infer provenance from a token's underscores.
    if stored.keyword_end.is_some() != needs_prefix
        || stored
            .keyword_end
            .is_some_and(|end| end > stored.tokens.len())
    {
        return None;
    }
    if stored.audit.iter().any(|a| a.doc_id.as_ref() != doc.doc_id) {
        return None;
    }
    let mut sample = if preview { Some(stored.preview?) } else { None };
    if let Some(value) = &mut sample {
        if !value.is_object() || value["doc_id"] != doc.doc_id {
            return None;
        }
        value["title"] = doc.title.clone().unwrap_or_default().into();
    }
    Some(Prepared {
        synthetic_title: doc.synthetic_title(),
        id: Arc::from(doc.doc_id.as_str()),
        title: doc.title.as_deref().unwrap_or_default().into(),
        keyword_field: doc.metadata["keyword_field"].as_str().map(Arc::from),
        source: doc.source.as_deref().unwrap_or_default().into(),
        institution: doc.institution.as_deref().map(Arc::from),
        year: doc.year,
        tokens: stored.tokens,
        keyword_end: stored.keyword_end,
        keyword_gaps: Vec::new(),
        phrases: stored.phrases,
        audit: stored.audit,
        preview: sample,
        early: stored.early,
    })
}

pub(crate) fn prepare(
    (documents, normalized): (Vec<Document>, Option<&crate::prepare::Prefix>),
    options: &Options,
    rules: &Arc<[Rule]>,
    cjk: bool,
    cache: &mut dyn RowCache,
    digest: Option<&str>,
    control: &crate::RunControl,
) -> Result<(BeforeFilter, Reuse)> {
    let computed;
    let dictionary = if let Some(d) = digest {
        d
    } else {
        computed = crate::snapshot::record(rules, std::io::sink())?;
        &computed
    };
    let seed = prefix(options, dictionary, cjk)?;
    let mut reuse = Reuse::default();
    let mut prepared = Vec::with_capacity(documents.len());
    let mut missing = Vec::new();
    // A single owner reads the SQLite snapshot. Decode and validate the
    // immutable payloads in bounded batches, then gather in corpus order.
    let decode = |(i, doc, key, bytes): (usize, Document, [u8; 32], Option<Vec<u8>>)| {
        let cached = bytes.and_then(|bytes| {
            restore(
                &bytes,
                &key,
                &doc,
                options.preview_stages && i < 5,
                options.enable_ngrams && options.keep_original_order,
            )
        });
        (i, doc, key, cached)
    };
    let mut input = documents.into_iter().enumerate().peekable();
    while input.peek().is_some() {
        let mut batch = Vec::with_capacity(input.len().min(256));
        let mut size = 0;
        for (i, doc) in input.by_ref().take(256) {
            control.check()?;
            let key = row_key(&seed, &doc);
            let bytes = cache.load(&doc.doc_id, &key);
            size += bytes.as_ref().map_or(0, Vec::len);
            batch.push((i, doc, key, bytes));
            if size >= 4 * 1024 * 1024 {
                break;
            }
        }
        let decoded = if size >= 65536 && batch.len() >= 16 && runtime::threads() > 1 {
            runtime::install(|| batch.into_par_iter().map(decode).collect::<Vec<_>>())
        } else {
            batch.into_iter().map(decode).collect::<Vec<_>>()
        };
        for (i, doc, key, cached) in decoded {
            if cached.is_some() {
                reuse.hits += 1
            } else {
                reuse.misses += 1;
                reuse.changed.push(doc.doc_id.clone());
                missing.push((i, doc, key))
            }
            prepared.push(cached);
        }
    }
    let (program, hit) = Program::incremental(
        options,
        rules,
        cjk,
        missing.is_empty(),
        seed.clone().finalize().into(),
        cache.programs(),
    )?;
    reuse.program_reused = hit;
    let process = |(i, doc, key)| -> Result<_> {
        control.check()?;
        let result = program.prepare((i, doc), normalized)?;
        let mut payload = vec![0u8; 32];
        serde_json::to_writer(
            &mut payload,
            &Stored {
                tokens: &result.tokens,
                keyword_end: result.keyword_end,
                phrases: &result.phrases,
                audit: &result.audit,
                preview: &result.preview,
                early: result.early,
            },
        )?;
        let digest = checksum(&key, &payload[32..]);
        payload[..32].copy_from_slice(&digest);
        Ok((i, result, key, payload))
    };
    // Bound outstanding serialized payloads, preserving encounter order at
    // the serial storage boundary even on multi-threaded preparation.
    let mut iter = missing.into_iter();
    loop {
        let batch = iter.by_ref().take(256).collect::<Vec<_>>();
        if batch.is_empty() {
            break;
        }
        let done = if batch.len() >= 16 && runtime::threads() > 1 {
            runtime::install(|| {
                batch
                    .into_par_iter()
                    .map(process)
                    .collect::<Result<Vec<_>>>()
            })
        } else {
            batch.into_iter().map(process).collect::<Result<Vec<_>>>()
        }?;
        for (i, result, key, payload) in done {
            cache.put(&result.id, &key, &payload);
            prepared[i] = Some(result)
        }
    }
    let docs = prepared.into_iter().map(Option::unwrap).collect::<Vec<_>>();
    Ok((program.before_filter(docs), reuse))
}
