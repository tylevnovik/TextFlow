//! Global filters always run over the current collection, including cache hits.
use super::*;
use rayon::prelude::*;
use textflow_kernels::runtime;

type Counts<'a> = HashMap<&'a str, usize>;
fn add<'a>(mut counts: Counts<'a>, doc: &'a Prepared, distinct: bool) -> Counts<'a> {
    if distinct {
        let seen = doc
            .tokens
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        for t in seen {
            *counts.entry(t).or_default() += 1;
        }
    } else {
        for t in &doc.tokens {
            *counts.entry(t).or_default() += 1;
        }
    }
    counts
}
fn merge<'a>(mut a: Counts<'a>, mut b: Counts<'a>) -> Counts<'a> {
    if b.len() > a.len() {
        std::mem::swap(&mut a, &mut b)
    }
    for (t, n) in b {
        *a.entry(t).or_default() += n
    }
    a
}

// Use the built-in unmodified lexicon, both for a fresh run and a full
// cache hit. Do not split user phrases or guess a tag for Latin text.
fn function_word(term: &str) -> Option<String> {
    static TAGGER: LazyLock<Jieba> = LazyLock::new(Jieba::new);
    if term.is_ascii() || !CJK.is_match(term) {
        return None;
    }
    let tags = TAGGER.tag(term, true);
    let [tag] = tags.as_slice() else { return None };
    let kind = tag.tag;
    matches!(
        kind.as_bytes().first(),
        Some(b'p' | b'c' | b'u' | b'y' | b'e' | b'r' | b'o')
    )
    .then(|| kind.to_owned())
}

enum Rejection {
    TermFrequency,
    DocumentFrequency,
    PartOfSpeech(String),
}

impl BeforeFilter {
    pub(crate) fn filter(&mut self, o: &Options) -> Preparation {
        let docs = &mut self.docs;
        let protected =
            |term: &str| o.keep_single_char_important_terms && self.single.contains(term);
        let parallel = docs.len() >= 32
            && runtime::threads() > 1
            && docs.iter().map(|d| d.tokens.len()).sum::<usize>() >= 32768;
        let mut excluded = HashMap::<String, Rejection>::new();
        let counts = |distinct: bool| {
            // Thread-local keys borrow tokens. Only rejected types require
            // owned keys while the document vectors are being edited.
            if parallel {
                runtime::install(|| {
                    docs.par_iter()
                        .with_min_len(16)
                        .fold(HashMap::new, |counts, d| add(counts, d, distinct))
                        .reduce(HashMap::new, merge)
                })
            } else {
                docs.iter()
                    .fold(HashMap::new(), |counts, d| add(counts, d, distinct))
            }
        };
        if o.min_term_frequency > 1 || o.filter_by_pos {
            for (term, tf) in counts(false) {
                if tf < o.min_term_frequency {
                    excluded.insert(term.to_owned(), Rejection::TermFrequency);
                    continue;
                }
                if o.filter_by_pos
                    && !protected(term)
                    && let Some(kind) = function_word(term)
                {
                    excluded.insert(term.to_owned(), Rejection::PartOfSpeech(kind));
                }
            }
        }
        if o.min_document_frequency > 1 {
            for (term, df) in counts(true) {
                if df < o.min_document_frequency {
                    excluded
                        .entry(term.to_owned())
                        .or_insert(Rejection::DocumentFrequency);
                }
            }
        }
        let filter = |doc: &mut Prepared| {
            let mut summary = doc.early.summary(doc.tokens.len());
            let mut examples = Vec::new();
            let mut removed = |t: &str, reason: &'static str| {
                if doc.preview.is_some() && examples.len() < 10 {
                    examples.push((t.chars().take(80).collect::<String>(), reason));
                }
                false
            };
            let mut index = 0;
            let original_end = doc.keyword_end.unwrap_or_default();
            let mut kept = 0;
            doc.tokens.retain(|t| {
                let pos = index;
                index += 1;
                if t.chars().take(o.min_token_length).count() < o.min_token_length && !protected(t)
                {
                    summary.min_length += 1;
                    return removed(t, "min_length");
                }
                if o.max_token_length > 0 && t.chars().nth(o.max_token_length).is_some() {
                    summary.max_length += 1;
                    return removed(t, "max_length");
                }
                if o.filter_numeric_tokens && DIGITS.is_match(t) {
                    summary.numeric += 1;
                    return removed(t, "numeric");
                }
                if !excluded.is_empty()
                    && let Some(rejection) = excluded.get(t)
                {
                    let kind = match rejection {
                        Rejection::TermFrequency => {
                            summary.min_tf += 1;
                            return removed(t, "min_tf");
                        }
                        Rejection::DocumentFrequency => {
                            summary.min_df += 1;
                            return removed(t, "min_df");
                        }
                        Rejection::PartOfSpeech(kind) => kind,
                    };
                    summary.pos += 1;
                    if o.audit {
                        doc.audit.push(Audit {
                            doc_id: doc.id.clone(),
                            position: Some(pos),
                            source_term: t.clone(),
                            target_term: None,
                            rule_type: "pos_filter".into(),
                            rule_key: kind.clone(),
                            rule_entry_id: String::new(),
                            occurrences: 1,
                            action: "drop".into(),
                        });
                    }
                    return removed(t, "pos");
                }
                kept += usize::from(pos < original_end);
                true
            });
            doc.keyword_end = doc.keyword_end.map(|_| kept);
            summary.empty_documents = usize::from(doc.tokens.is_empty());
            if let Some(preview) = &mut doc.preview {
                preview["preparation"] = serde_json::json!(summary);
                preview["drop_examples"] = serde_json::json!(examples);
            }
            summary
        };
        let sum = |mut a: Preparation, b: Preparation| {
            a += b;
            a
        };
        if parallel {
            runtime::install(|| {
                docs.par_iter_mut()
                    .map(filter)
                    .reduce(Preparation::default, sum)
            })
        } else {
            docs.iter_mut()
                .map(filter)
                .fold(Preparation::default(), sum)
        }
    }
}
