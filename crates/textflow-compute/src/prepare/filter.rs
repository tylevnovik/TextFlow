//! Global filters always run over the current collection, including cache hits.
use super::*;
use rayon::prelude::*;
use textflow_kernels::runtime;

type Counts<'a> = HashMap<&'a str, usize>;
type TfDf<'a> = HashMap<&'a str, (usize, usize)>;
fn add<'a>(
    mut counts: Counts<'a>,
    doc: &'a Prepared,
    distinct: bool,
    seen: &mut HashSet<&'a str>,
) -> Counts<'a> {
    if distinct {
        seen.clear();
        for t in &doc.tokens {
            if seen.insert(t.as_str()) {
                *counts.entry(t.as_str()).or_default() += 1;
            }
        }
    } else {
        for t in &doc.tokens {
            *counts.entry(t.as_str()).or_default() += 1;
        }
    }
    counts
}
fn add_both<'a>(mut counts: TfDf<'a>, doc: &'a Prepared, seen: &mut HashSet<&'a str>) -> TfDf<'a> {
    seen.clear();
    for t in &doc.tokens {
        let entry = counts.entry(t.as_str()).or_default();
        entry.0 += 1;
        if seen.insert(t.as_str()) {
            entry.1 += 1;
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
fn merge_both<'a>(mut a: TfDf<'a>, mut b: TfDf<'a>) -> TfDf<'a> {
    if b.len() > a.len() {
        std::mem::swap(&mut a, &mut b)
    }
    for (t, (tf, df)) in b {
        let e = a.entry(t).or_default();
        e.0 += tf;
        e.1 += df;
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
        self.filter_observed(o, |_, _, _| {})
    }
    pub(super) fn filter_observed(
        &mut self,
        o: &Options,
        event: impl Fn(&str, usize, &'static str) + Sync,
    ) -> Preparation {
        let docs = &mut self.docs;
        let protected =
            |term: &str| o.keep_single_char_important_terms && self.single.contains(term);
        let parallel = docs.len() >= 32
            && runtime::threads() > 1
            && docs.iter().map(|d| d.tokens.len()).sum::<usize>() >= 32768;
        let mut excluded = HashMap::<String, Rejection>::new();
        let need_tf = o.min_term_frequency > 1 || o.filter_by_pos;
        let need_df = o.min_document_frequency > 1;
        let mut pos_candidates = Vec::<&str>::new();
        if need_tf && need_df {
            let combined = if parallel {
                runtime::install(|| {
                    docs.par_iter()
                        .with_min_len(16)
                        .fold(
                            || (HashMap::new(), HashSet::new()),
                            |(counts, mut seen), d| {
                                let counts = add_both(counts, d, &mut seen);
                                (counts, seen)
                            },
                        )
                        .map(|(counts, _)| counts)
                        .reduce(HashMap::new, merge_both)
                })
            } else {
                let mut seen = HashSet::new();
                docs.iter()
                    .fold(HashMap::new(), |counts, d| add_both(counts, d, &mut seen))
            };
            for (term, (tf, df)) in combined {
                if tf < o.min_term_frequency {
                    excluded.insert(term.to_owned(), Rejection::TermFrequency);
                    continue;
                }
                if df < o.min_document_frequency {
                    excluded.insert(term.to_owned(), Rejection::DocumentFrequency);
                    continue;
                }
                if o.filter_by_pos && !protected(term) {
                    pos_candidates.push(term);
                }
            }
        } else {
            let counts = |distinct: bool| {
                if parallel {
                    runtime::install(|| {
                        docs.par_iter()
                            .with_min_len(16)
                            .fold(
                                || (HashMap::new(), HashSet::new()),
                                |(counts, mut seen), d| {
                                    let counts = add(counts, d, distinct, &mut seen);
                                    (counts, seen)
                                },
                            )
                            .map(|(counts, _)| counts)
                            .reduce(HashMap::new, merge)
                    })
                } else {
                    let mut seen = HashSet::new();
                    docs.iter().fold(HashMap::new(), |counts, d| {
                        add(counts, d, distinct, &mut seen)
                    })
                }
            };
            if need_tf {
                for (term, tf) in counts(false) {
                    if tf < o.min_term_frequency {
                        excluded.insert(term.to_owned(), Rejection::TermFrequency);
                        continue;
                    }
                    if o.filter_by_pos && !protected(term) {
                        pos_candidates.push(term);
                    }
                }
            }
            if need_df {
                for (term, df) in counts(true) {
                    if df < o.min_document_frequency {
                        excluded
                            .entry(term.to_owned())
                            .or_insert(Rejection::DocumentFrequency);
                    }
                }
            }
        }
        if o.filter_by_pos && !pos_candidates.is_empty() {
            let tagged: Vec<_> = if parallel && pos_candidates.len() >= 256 {
                runtime::install(|| {
                    pos_candidates
                        .par_iter()
                        .filter_map(|&term| function_word(term).map(|kind| (term, kind)))
                        .collect()
                })
            } else {
                pos_candidates
                    .into_iter()
                    .filter_map(|term| function_word(term).map(|kind| (term, kind)))
                    .collect()
            };
            for (term, kind) in tagged {
                excluded.insert(term.to_owned(), Rejection::PartOfSpeech(kind));
            }
        }
        let filter = |doc: &mut Prepared| {
            let mut summary = doc.early.summary(doc.tokens.len());
            let mut examples = Vec::new();
            let mut removed = |t: &str, reason: &'static str, pos: usize| {
                event(&doc.id, pos, reason);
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
                let too_short = if t.is_ascii() {
                    t.len() < o.min_token_length
                } else {
                    t.chars().take(o.min_token_length).count() < o.min_token_length
                };
                if too_short && !protected(t) {
                    summary.min_length += 1;
                    return removed(t, "min_length", pos);
                }
                let too_long = o.max_token_length > 0
                    && if t.is_ascii() {
                        t.len() > o.max_token_length
                    } else {
                        t.chars().nth(o.max_token_length).is_some()
                    };
                if too_long {
                    summary.max_length += 1;
                    return removed(t, "max_length", pos);
                }
                let is_numeric = o.filter_numeric_tokens
                    && if t.is_ascii() {
                        !t.is_empty() && t.as_bytes().iter().all(u8::is_ascii_digit)
                    } else {
                        DIGITS.is_match(t)
                    };
                if is_numeric {
                    summary.numeric += 1;
                    return removed(t, "numeric", pos);
                }
                if !excluded.is_empty()
                    && let Some(rejection) = excluded.get(t)
                {
                    let kind = match rejection {
                        Rejection::TermFrequency => {
                            summary.min_tf += 1;
                            return removed(t, "min_tf", pos);
                        }
                        Rejection::DocumentFrequency => {
                            summary.min_df += 1;
                            return removed(t, "min_df", pos);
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
                    return removed(t, "pos", pos);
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
