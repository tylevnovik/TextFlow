//! Global filters always run over the current collection, including cache hits.
use super::*;
use rayon::prelude::*;
use textflow_kernels::runtime;

type Counts<'a> = HashMap<&'a str, usize>;
fn add<'a>(mut counts: Counts<'a>, doc: &'a Prepared) -> Counts<'a> {
    for t in &doc.tokens {
        *counts.entry(t).or_default() += 1;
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

impl BeforeFilter {
    pub(crate) fn filter(&mut self, o: &Options) {
        let docs = &mut self.docs;
        let protected =
            |term: &str| o.keep_single_char_important_terms && self.single.contains(term);
        let parallel = docs.len() >= 32
            && runtime::threads() > 1
            && docs.iter().map(|d| d.tokens.len()).sum::<usize>() >= 32768;
        let mut excluded = HashMap::<String, String>::new();
        if o.min_term_frequency > 1 || o.filter_by_pos {
            // Thread-local keys borrow tokens. Only rejected types require
            // owned keys while the document vectors are being edited.
            let counts = if parallel {
                runtime::install(|| {
                    docs.par_iter()
                        .with_min_len(16)
                        .fold(HashMap::new, add)
                        .reduce(HashMap::new, merge)
                })
            } else {
                docs.iter().fold(HashMap::new(), add)
            };
            for (term, tf) in counts {
                if tf < o.min_term_frequency {
                    excluded.insert(term.to_owned(), String::new());
                    continue;
                }
                if o.filter_by_pos
                    && !protected(term)
                    && let Some(kind) = function_word(term)
                {
                    excluded.insert(term.to_owned(), kind);
                }
            }
        }
        let filter = |doc: &mut Prepared| {
            let mut index = 0;
            doc.tokens.retain(|t| {
                let pos = index;
                index += 1;
                if (t.chars().take(o.min_token_length).count() < o.min_token_length
                    && !protected(t))
                    || (o.filter_numeric_tokens && DIGITS.is_match(t))
                {
                    return false;
                }
                if excluded.is_empty() {
                    return true;
                }
                let Some(kind) = excluded.get(t) else {
                    return true;
                };
                if !kind.is_empty() && o.audit {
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
                false
            });
        };
        if parallel {
            runtime::install(|| docs.par_iter_mut().for_each(filter))
        } else {
            docs.iter_mut().for_each(filter)
        }
    }
}
