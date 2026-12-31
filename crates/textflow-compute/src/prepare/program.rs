//! A single immutable instruction set retained by the workflow session.
//! Holding a Weak pointer prevents allocator reuse from turning stale row
//! offsets into hits. No documents, queries or model parameters are retained.
use super::*;
use std::sync::Weak;

/// Optional acceleration for repeated raw-text jobs. Share the same rules
/// allocation across calls; drop this cache when closing the project.
#[derive(Default)]
pub struct ProgramCache(Option<Entry>);

struct Entry {
    rules: Weak<[Rule]>,
    fingerprint: [u8; 32],
    compiled: Arc<Compiled>,
}

// The same dictionary can back several routes. Gate each rule before building
// *any* index, including Jieba's vocabulary and the protected singletons used
// after a full row-cache hit. Token replacement alone would be too late.
fn enabled(rule: &Rule, options: &Options) -> bool {
    rule.enabled
        && match rule.kind {
            Kind::CustomLexicon => options.use_custom_lexicon,
            Kind::PhraseLexicon => options.use_phrase_lexicon,
            Kind::StandardTerms => options.apply_standard_terms,
            Kind::SynonymMap => options.apply_synonym_map,
            Kind::NearSynonymMap => options.apply_near_synonym_map,
            Kind::Stopwords => options.apply_stopwords,
            Kind::ExclusionTerms => options.apply_exclusion_terms,
            Kind::RegexRules => options.apply_regex_rules,
        }
}

// Keep a small working set of compiled literal matchers. Arbitrary regular
// expressions and large phrase lists can grow while matching; run those
// normally and release them at the end of this request.
fn eligible(rules: &Arc<[Rule]>, options: &Options) -> bool {
    // Compiled row indices refer to absolute offsets, while the persistent
    // digest of a scoped selection deliberately ignores the offsets.
    if options.dictionary_spans.is_some()
        || Arc::strong_count(rules) < 2
        || !(1024..=140_000).contains(&rules.len())
    {
        return false;
    }
    let mut bytes = 0;
    let mut phrases = 0;
    let mut literal_bytes = 0;
    for r in rules.iter().filter(|r| enabled(r, options)) {
        if r.kind == Kind::RegexRules {
            return false;
        }
        if r.kind == Kind::PhraseLexicon {
            phrases += 1;
            literal_bytes += r.source.len();
            if phrases > 128 || literal_bytes > 8192 {
                return false;
            }
        }
        bytes += r.source.len() + r.target.as_ref().map_or(0, String::len);
        if bytes > 2 * 1024 * 1024 {
            return false;
        }
    }
    true
}

impl<'a> Program<'a> {
    pub(crate) fn incremental(
        options: &'a Options,
        rules: &'a Arc<[Rule]>,
        cjk: bool,
        filter_only: bool,
        fingerprint: [u8; 32],
        cache: Option<&mut ProgramCache>,
    ) -> Result<(Self, bool)> {
        if let Some(Entry {
            rules: old,
            fingerprint: key,
            compiled,
        }) = cache.as_ref().and_then(|s| s.0.as_ref())
            && options.dictionary_spans.is_none()
            && *key == fingerprint
            && old.upgrade().is_some_and(|r| Arc::ptr_eq(&r, rules))
        {
            return Ok((
                Self {
                    options,
                    stage: Stage::Raw,
                    rules,
                    compiled: compiled.clone(),
                },
                true,
            ));
        }
        // On a complete row hit only the single-character set and the
        // enabled rule count are needed. Never save a partial program.
        let stage = if filter_only {
            Stage::Tokens
        } else {
            Stage::Raw
        };
        // Drop the old index before rebuilding a large dictionary.
        let mut cache = cache;
        if !filter_only && let Some(slot) = cache.as_mut() {
            slot.0 = None;
        }
        let compiled = Arc::new(Compiled::build(stage, options, rules, cjk, filter_only)?);
        if !filter_only
            && let Some(slot) = cache
            && eligible(rules, options)
        {
            slot.0 = Some(Entry {
                rules: Arc::downgrade(rules),
                fingerprint,
                compiled: compiled.clone(),
            });
        }
        Ok((
            Self {
                options,
                stage,
                rules,
                compiled,
            },
            false,
        ))
    }
}

impl Compiled {
    pub(super) fn build(
        stage: Stage,
        options: &Options,
        rules: &[Rule],
        has_cjk: bool,
        filter_only: bool,
    ) -> Result<Self> {
        options.validate_dictionary(rules.len())?;
        let raw = stage == Stage::Raw;
        let use_chinese = raw
            && options.language_mode != LanguageMode::En
            && options.tokenizer_backend != TokenizerBackend::Character;
        let mut substitutions = Vec::new();
        let mut phrases = Vec::new();
        let mut entries = HashMap::<Kind, HashMap<Box<str>, usize>>::new();
        let mut single = HashSet::new();
        let mut vocab = HashSet::new();
        let mut phrase_aliases = HashMap::new();
        if !filter_only
            && stage != Stage::Filtered
            && options.phrase_matching != PhraseMatching::Legacy
            && options.preserve_domain_phrases
        {
            for (_, rule) in options
                .selected_rules(rules)
                .filter(|(_, r)| r.kind == Kind::PhraseLexicon && enabled(r, options))
            {
                let target = phrase_key(&rule.source, rule.target.as_deref());
                for spelling in [rule.source.as_str(), &target] {
                    if spelling.contains([' ', '_', '\t', '\r', '\n']) {
                        phrase_aliases
                            .entry(phrase_key(spelling, None).to_lowercase())
                            .or_insert_with(|| target.clone());
                    }
                }
            }
        }
        let lemma_exceptions = if raw && options.english_lemma {
            options
                .lemma_exceptions_text
                .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；' | '、'))
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect()
        } else {
            HashSet::new()
        };
        let mut seen = HashSet::with_capacity(if stage == Stage::Filtered {
            0
        } else {
            rules.len()
        });
        for (row, rule) in options
            .selected_rules(rules)
            .filter(|(_, r)| stage != Stage::Filtered && enabled(r, options))
        {
            let target = rule.target.as_deref().unwrap_or("");
            ensure!(
                !rule.source.trim().is_empty(),
                "词条不能为空，编号 {}",
                rule.id
            );
            // Regex escapes and replacement text are case-sensitive: \D
            // must not be discarded as a duplicate of \d.
            let (key, replacement) = if rule.kind == Kind::RegexRules {
                (Cow::Borrowed(rule.source.as_str()), Cow::Borrowed(target))
            } else if let Some(canonical) = words::alias(&phrase_aliases, &rule.source)
                && matches!(
                    rule.kind,
                    Kind::Stopwords
                        | Kind::ExclusionTerms
                        | Kind::StandardTerms
                        | Kind::SynonymMap
                        | Kind::NearSynonymMap
                )
            {
                (lower(canonical), lower(target))
            } else {
                (lower(&rule.source), lower(target))
            };
            if !seen.insert((rule.kind, key.clone(), replacement)) {
                continue;
            }
            match rule.kind {
                Kind::RegexRules if raw => {
                    substitutions.push((pattern(&rule.source, target)?, row));
                }
                Kind::PhraseLexicon if raw && options.preserve_domain_phrases => {
                    phrases.push(Phrase {
                        row,
                        target: if target.is_empty()
                            && options.phrase_matching == PhraseMatching::Legacy
                        {
                            rule.source.replace(' ', "_")
                        } else {
                            phrase_key(&rule.source, rule.target.as_deref())
                        },
                        pattern: OnceLock::new(),
                    });
                }
                Kind::CustomLexicon if rule.source.chars().count() == 1 => {
                    single.insert(rule.source.clone());
                }
                Kind::Stopwords
                | Kind::ExclusionTerms
                | Kind::StandardTerms
                | Kind::SynonymMap
                | Kind::NearSynonymMap
                    if !filter_only =>
                {
                    let table = entries.entry(rule.kind).or_default();
                    let key = key.into_owned().into_boxed_str();
                    match options.conflict_resolution {
                        ConflictResolution::Priority => {
                            table.insert(key, row);
                        }
                        ConflictResolution::FirstMatch => {
                            table.entry(key).or_insert(row);
                        }
                    }
                }
                _ => (),
            }
            if use_chinese
                && has_cjk
                && matches!(
                    rule.kind,
                    Kind::StandardTerms
                        | Kind::SynonymMap
                        | Kind::NearSynonymMap
                        | Kind::CustomLexicon
                        | Kind::PhraseLexicon
                )
            {
                for word in [rule.source.as_str(), target] {
                    if CJK.is_match(word) {
                        vocab.insert(if word.contains(' ') {
                            Cow::Owned(word.replace(' ', ""))
                        } else {
                            Cow::Borrowed(word)
                        });
                    }
                }
            }
        }
        phrases.sort_by_cached_key(|v| std::cmp::Reverse(rules[v.row].source.chars().count()));
        let index = textflow_kernels::phrases::PhraseIndex::new(
            &phrases
                .iter()
                .map(|p| rules[p.row].source.as_str())
                .collect::<Vec<_>>(),
        )
        .map_err(anyhow::Error::msg)
        .context("无法建立短语索引")?;
        let jieba = (use_chinese && (has_cjk || !substitutions.is_empty())).then(|| {
            static DEFAULT_JIEBA: LazyLock<Arc<Jieba>> = LazyLock::new(|| Arc::new(Jieba::new()));
            if vocab.is_empty() {
                return Arc::clone(&DEFAULT_JIEBA);
            }
            let mut engine = Jieba::new();
            let mut words = vocab
                .into_iter()
                .map(|s| (std::cmp::Reverse(s.chars().count()), s))
                .collect::<Vec<_>>();
            words.sort_unstable();
            for (_, word) in words {
                engine.add_word(&word, None, None);
            }
            Arc::new(engine)
        });
        Ok(Self {
            substitutions,
            entries,
            enabled_rules: seen.len(),
            phrase_aliases,
            lemma_exceptions,
            single: Arc::new(single),
            jieba,
            phrases,
            index,
        })
    }
}
