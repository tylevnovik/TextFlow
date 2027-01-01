//! A request-local common subexpression. Equal corpus operations and equal
//! text rules produce the same pre-filter tokens. This never crosses requests,
//! and consumes the saved buffer when its final reader starts.
use crate::{Document, Options, incremental::preparation_options, prepare::BeforeFilter};
use anyhow::Result;
use std::collections::HashMap;

const MAX_BYTES: usize = 48 * 1024 * 1024;

#[derive(Default)]
struct Slot {
    remaining: usize,
    buffer: Option<Buffer>,
}
struct Buffer {
    producer: usize,
    before: BeforeFilter,
    bytes: usize,
}

pub(crate) struct Shared {
    order: Vec<usize>,
    slots: Vec<Slot>,
    current: usize,
    free: usize,
    prefixes: Vec<Option<crate::prepare::Prefix>>,
    prefix_order: Vec<usize>,
}

impl Shared {
    pub(super) fn new(options: &Options) -> Result<Self> {
        let mut groups = HashMap::new();
        let mut order = Vec::new();
        let mut normalized = HashMap::new();
        let mut prefix_order = Vec::new();
        let mut slots = Vec::new();
        for o in std::iter::once(options).chain(options.text_routes.iter().map(|r| &r.options)) {
            // Within one request every path starts from the exact same raw
            // input and Arc<[Rule]>. Membership, order, normalization, audit
            // and preview settings must also agree. Use exact key equality.
            let key = serde_json::to_vec(&(
                &o.corpus_stages,
                &o.corpus_graph,
                preparation_options(o, false)?,
            ))?;
            let id = *groups.entry(key).or_insert_with(|| {
                slots.push(Slot::default());
                slots.len() - 1
            });
            slots[id].remaining += 1;
            order.push(id);
            // Ignore only controls known to act strictly after normalization.
            // In particular keep regex rule spans, date order and legacy mode.
            let mut settings = preparation_options(o, false)?;
            for key in [
                "tokenizer_backend",
                "english_lemma",
                "lemma_exceptions_text",
                "split_hyphenated_terms",
                "split_slash_terms",
                "normalize_camel_case",
                "min_token_length_before_filter",
                "enable_ngrams",
                "ngram_min",
                "ngram_max",
                "use_custom_lexicon",
                "use_phrase_lexicon",
                "apply_synonym_map",
                "apply_stopwords",
                "apply_exclusion_terms",
            ] {
                settings.as_object_mut().unwrap().shift_remove(key);
            }
            let key = serde_json::to_vec(&(&o.corpus_stages, &o.corpus_graph, settings))?;
            let next = normalized.len();
            let (index, ids) = normalized
                .entry(key)
                .or_insert_with(|| (next, std::collections::HashSet::new()));
            ids.insert(id);
            prefix_order.push(*index);
        }
        let count = normalized.values().filter(|(_, ids)| ids.len() > 1).count();
        let mut prefixes = (0..normalized.len()).map(|_| None).collect::<Vec<_>>();
        let reserve = if count == 0 { 0 } else { MAX_BYTES / 4 };
        for (index, ids) in normalized.into_values() {
            if ids.len() > 1 {
                prefixes[index] = Some(crate::prepare::Prefix::new(reserve / count));
            }
        }
        Ok(Self {
            prefixes,
            prefix_order,
            order,
            slots,
            current: 0,
            free: MAX_BYTES - reserve,
        })
    }

    pub(crate) fn prefix(&self) -> Option<&crate::prepare::Prefix> {
        self.prefixes[self.prefix_order[self.current - 1]].as_ref()
    }
    pub(crate) fn used_prefix(&self) -> bool {
        self.prefixes
            .iter()
            .flatten()
            .any(crate::prepare::Prefix::used)
    }
    pub(crate) fn load(&mut self, documents: &[Document]) -> Option<(usize, BeforeFilter)> {
        let slot = &mut self.slots[self.order[self.current]];
        if let Some(prefix) = &mut self.prefixes[self.prefix_order[self.current]] {
            prefix.allocate(documents.len());
        }
        self.current += 1;
        slot.remaining -= 1;
        let data = slot.buffer.as_ref()?;
        // Do not let a future change in selection order reuse stale labels.
        if data.before.docs.len() != documents.len()
            || !data.before.docs.iter().zip(documents).all(|(prior, now)| {
                prior.id.as_ref() == now.doc_id
                    && prior.year == now.year
                    && prior.title.as_ref() == now.title.as_deref().unwrap_or_default()
                    && prior.synthetic_title == now.synthetic_title()
                    && prior.keyword_field.as_deref() == now.metadata["keyword_field"].as_str()
                    && prior.source.as_ref() == now.source.as_deref().unwrap_or_default()
                    && prior.institution.as_deref() == now.institution.as_deref()
            })
        {
            self.free += slot.buffer.take()?.bytes;
            return None;
        }
        if slot.remaining == 0 {
            let owned = slot.buffer.take()?;
            self.free += owned.bytes;
            Some((owned.producer, owned.before))
        } else {
            Some((data.producer, data.before.clone()))
        }
    }

    pub(crate) fn retain(&mut self, before: &BeforeFilter) {
        let slot = &mut self.slots[self.order[self.current - 1]];
        if slot.remaining == 0 || slot.buffer.is_some() {
            return;
        }
        let Some(bytes) = weight(before, self.free) else {
            return;
        };
        self.free -= bytes;
        slot.buffer = Some(Buffer {
            producer: self.current,
            before: before.clone(),
            bytes,
        });
    }
}

// Bound the total estimated weight across all simultaneously live
// intermediates. Above budget, use the caller's row cache or recompute.
fn weight(before: &BeforeFilter, free: usize) -> Option<usize> {
    let mut left = free.checked_sub(before.single_weight())?;
    for row in &before.docs {
        left = left.checked_sub(
            size_of_val(row)
                + row.id.len()
                + row.title.len()
                + row.keyword_field.as_deref().map_or(0, str::len)
                + row.source.len()
                + row.institution.as_deref().map_or(0, str::len),
        )?;
        for term in row.tokens.iter().chain(&row.phrases) {
            left = left.checked_sub(size_of_val(term) + term.len() + 16)?;
        }
        for audit in &row.audit {
            left = left.checked_sub(
                size_of_val(audit)
                    + audit.source_term.len()
                    + audit.target_term.as_deref().map_or(0, str::len)
                    + audit.rule_key.len()
                    + audit.rule_entry_id.len()
                    + audit.rule_type.len()
                    + audit.action.len()
                    + 96,
            )?;
        }
        if let Some(preview) = &row.preview {
            left = left.checked_sub(serde_json::to_vec(preview).ok()?.len() + 8192)?;
        }
    }
    Some(free - left)
}
