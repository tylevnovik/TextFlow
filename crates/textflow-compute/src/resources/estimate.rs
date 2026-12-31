//! Incremental working-set estimate at admission, including the request.
//! This is a cold-run forecast, not a bound: source lengths cannot determine
//! vocabulary, rule hits, segments, graph density or vector-cache hits.
mod counts;
mod lexical;
mod neural;
mod sample;
#[cfg(test)]
mod tests;

use super::{Cost, Estimate, InputSize, MIB};
use crate::{Document, LanguageMode, Options, Query, Rule, Stage};
use std::ops::Add;

/// Same range that activates the raw tokenizer in crate::validate.
pub fn has_cjk(text: &str) -> bool {
    crate::prepare::has_han(text)
}

fn selected(stage: Stage, doc: &Document) -> &[String] {
    match stage {
        Stage::Raw => None,
        Stage::Tokens => doc.tokens.as_deref(),
        Stage::Filtered => doc.filtered_tokens.as_deref(),
    }
    .unwrap_or_default()
}

/// Count the selected stream, never both the original and filtered tokens.
/// An explicitly empty pre-tokenized row must not be tokenized again here.
pub fn measure(query: &Query) -> InputSize {
    let mut input = InputSize {
        stage: query.stage,
        rules: query.rules.iter().filter(|rule| rule.enabled).count() as u64,
        tokens: (query.stage != Stage::Raw).then_some(0),
        ..Default::default()
    };
    for doc in &query.documents {
        let words = selected(query.stage, doc);
        if let Some(total) = &mut input.tokens {
            *total = total.saturating_add(words.len() as u64);
        }
        input.metadata_bytes = input
            .metadata_bytes
            .saturating_add(metadata_bytes(&doc.metadata));
        if let Some(raw) = &doc.raw_text {
            input.push(raw);
        } else {
            let mut bytes = 0_u64;
            for word in words {
                bytes = bytes.saturating_add(word.len() as u64);
                input.cjk = input.cjk || has_cjk(word);
            }
            input.documents = input.documents.saturating_add(1);
            input.text_bytes = input.text_bytes.saturating_add(bytes);
            input.max_text_bytes = input.max_text_bytes.max(bytes);
        }
    }
    sample::inspect(query, &mut input);
    input
}

/// Heap cost of a metadata tree once it is owned by the request. Inline
/// `Value` slots live inside `Document` and are counted by its size; map
/// nodes, key strings and string/array payloads are additional allocations.
pub fn metadata_bytes(value: &serde_json::Value) -> u64 {
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => 0,
        serde_json::Value::String(s) => s.len() as u64,
        serde_json::Value::Array(items) => items.iter().fold(32 * items.len() as u64, |n, v| {
            n.saturating_add(metadata_bytes(v))
        }),
        serde_json::Value::Object(map) => map.iter().fold(0u64, |n, (k, v)| {
            n.saturating_add(64)
                .saturating_add(k.len() as u64)
                .saturating_add(metadata_bytes(v))
        }),
    }
}

fn sum(values: impl IntoIterator<Item = u64>) -> u64 {
    values.into_iter().fold(0, u64::saturating_add)
}

fn ratio(n: u64, numerator: u64, denominator: u64) -> u64 {
    let scaled = (u128::from(n) * u128::from(numerator)).div_ceil(u128::from(denominator.max(1)));
    scaled.min(u128::from(u64::MAX)) as u64
}

fn rows<T>(n: u64) -> u64 {
    n.saturating_mul(size_of::<T>() as u64)
}

#[derive(Clone, Copy, Default)]
struct Parts {
    tokens: u64,
    counts: u64,
    vectors: u64,
    keywords: u64,
    semantic: u64,
    models: u64,
}

impl Add for Parts {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            tokens: self.tokens.saturating_add(other.tokens),
            counts: self.counts.saturating_add(other.counts),
            vectors: self.vectors.saturating_add(other.vectors),
            keywords: self.keywords.saturating_add(other.keywords),
            semantic: self.semantic.saturating_add(other.semantic),
            models: self.models.saturating_add(other.models),
        }
    }
}

impl Parts {
    fn peak(self, other: Self) -> Self {
        let total = |v: Self| {
            sum([
                v.tokens, v.counts, v.vectors, v.keywords, v.semantic, v.models,
            ])
        };
        if total(self) > total(other) {
            self
        } else {
            other
        }
    }
}

/// Later phases keep earlier result tables but can recycle their scratch.
#[derive(Clone, Copy, Default)]
struct Work {
    kept: Parts,
    peak: Parts,
}

impl Work {
    fn new(kept: Parts, scratch: Parts) -> Self {
        Self {
            kept,
            peak: kept + scratch,
        }
    }

    fn combine(self, next: Self, parallel: bool) -> Self {
        Self {
            kept: self.kept + next.kept,
            peak: if parallel {
                self.peak + next.peak
            } else {
                self.peak.peak(self.kept + next.peak)
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Corpus {
    docs: u64,
    before_filter: u64,
    grams: u64,
    tokens: u64,
    longest: u64,
    vocab: u64,
    bigrams: Option<u64>,
    nonzero: u64,
}

impl Corpus {
    fn new(input: InputSize, options: &Options) -> Self {
        let docs = input.documents.max(1);
        // Typical UTF-8 bytes per token including delimiters. A known count
        // always wins, including zero for a text-only semantic workflow.
        let raw = input.stage == Stage::Raw;
        let base = input
            .tokens
            .unwrap_or_else(|| input.text_bytes.div_ceil(if input.cjk { 5 } else { 6 }));
        let longest = ratio(base, input.max_text_bytes, input.text_bytes)
            .max(base.div_ceil(docs))
            .min(base);
        let mut grams = 0;
        if raw && options.enable_ngrams {
            for n in options.ngram_min.max(2)..=options.ngram_max.min(5) {
                let lost = n as u64 - 1;
                let windows = base
                    .saturating_sub(docs.saturating_mul(lost))
                    .max(longest.saturating_sub(lost));
                // Automatic n-grams are deduplicated within each document.
                grams = sum([grams, ratio(windows, 9, 10)]);
            }
        }
        let retained = if input.stage != Stage::Filtered && options.min_token_length > 1 {
            ratio(base, if input.cjk { 78 } else { 96 }, 100)
        } else {
            base
        };
        let tokens = sum([retained, grams]);
        let frequency = if input.stage == Stage::Filtered {
            1
        } else {
            options.min_term_frequency.max(1) as u64
        };
        // Heaps-style approximation. Generated combinations introduce many
        // more one-off terms than ordinary words. Keep CSR nonzeros <= D * V.
        let supplied = !raw && base > 0;
        let vocab = input
            .sampled_vocabulary
            .filter(|v| supplied && *v > 0)
            .unwrap_or_else(|| sum([retained.isqrt() * 18, ratio(grams, 2, 3)]))
            .min(tokens / frequency);
        let bigrams = input
            .sampled_bigrams
            .filter(|_| supplied)
            .map(|n| ratio(n.min(base), retained, base).min(tokens.saturating_sub(1)));
        let nonzero = ratio(tokens, 82, 100)
            .max(vocab)
            .min(docs.saturating_mul(vocab));
        Self {
            docs,
            before_filter: sum([base, grams]),
            grams,
            tokens,
            longest: ratio(tokens, longest, base).min(tokens),
            vocab,
            bigrams,
            nonzero,
        }
    }

    /// The adjacent positions available in an average-length corpus, with
    /// a lower bound from its longest document when many rows are empty.
    fn adjacent(&self) -> u64 {
        self.tokens
            .saturating_sub(self.docs)
            .max(self.longest.saturating_sub(1))
            .max(self.bigrams.unwrap_or_default())
    }

    /// One largest document and average-sized peers, never a separate
    /// maximum-size document for every worker.
    fn active(&self, workers: u64) -> u64 {
        sum([
            self.longest,
            self.tokens
                .div_ceil(self.docs)
                .saturating_mul(workers.saturating_sub(1)),
        ])
        .min(self.tokens)
    }
}

fn route(input: InputSize, o: &Options, threads: u64, overlap: bool) -> Work {
    let c = Corpus::new(input, o);
    let raw = input.stage == Stage::Raw;
    let filter = input.stage != Stage::Filtered;
    let chinese = input.cjk
        && o.language_mode != LanguageMode::En
        && o.tokenizer_backend != crate::TokenizerBackend::Character;
    let workers = if filter && c.docs >= 16 { threads } else { 1 };
    let active = sum([
        input.max_text_bytes,
        input
            .text_bytes
            .div_ceil(c.docs)
            .saturating_mul(workers - 1),
    ])
    .min(input.text_bytes);
    // String headers, short allocated payloads and spare Vec capacity.
    // Supplied tokens already live in the input allocation and are moved.
    let token_bytes = if raw {
        sum([
            c.before_filter.saturating_mul(44),
            c.grams.saturating_mul(16),
        ])
    } else {
        0
    };
    let hits = if o.audit && filter {
        let rules = input.rules > 0
            || (input.cjk && o.filter_by_pos)
            || (raw && (o.english_lemma || (input.cjk && o.protect_negations)));
        let builtins = raw
            && (o.convert_traditional_to_simplified
                || o.normalize_numbers
                || o.normalize_time_expr);
        sum([
            if rules {
                c.before_filter.div_ceil(12)
            } else {
                0
            },
            if builtins { c.docs } else { 0 },
        ])
    } else {
        0
    };
    let audit = sum([rows::<crate::Audit>(hits), hits.saturating_mul(56)]);
    let preview = if o.preview_stages && raw {
        c.docs.min(5) * 12_288
    } else {
        0
    };
    let saved = sum([
        audit,
        preview,
        if o.include_tokens {
            sum([token_bytes, rows::<crate::TokenRow>(c.docs)])
        } else {
            0
        },
    ]);
    let source = if o.uses_models() || o.uses_rankers() {
        input.text_bytes
    } else {
        0
    };
    let working = sum([
        token_bytes,
        audit,
        preview,
        source,
        rows::<crate::prepare::Prepared>(c.docs),
    ]);
    let compile = if filter {
        input.rules.saturating_mul(160)
    } else {
        0
    };
    let tokenize = if raw {
        // One cold dictionary for the tokenizer, shared across all workers.
        sum([
            if chinese { 32 * MIB } else { 0 },
            active.saturating_mul(if chinese { 26 } else { 5 }),
            if o.enable_ngrams {
                c.active(workers).saturating_mul(64)
            } else {
                0
            },
        ])
    } else {
        0
    };
    let filter_space = if filter
        && (o.min_term_frequency > 1 || o.min_document_frequency > 1 || o.filter_by_pos)
    {
        let copies = if c.docs >= 32 && c.before_filter >= 32_768 {
            threads
        } else {
            1
        };
        sum([
            c.vocab
                .saturating_mul(copies)
                .min(c.before_filter)
                .saturating_mul(48),
            if o.min_document_frequency > 1 {
                c.active(copies).saturating_mul(24)
            } else {
                0
            },
            if input.cjk && o.filter_by_pos {
                28 * MIB
            } else {
                0
            },
        ])
    } else {
        0
    };
    let prepare = Parts {
        tokens: sum([working, sum([compile, tokenize]).max(filter_space)]),
        ..Default::default()
    };
    let analysis = lexical::analyze(input, o, c, threads, overlap);
    let live = Parts {
        tokens: sum([working, if o.uses_rankers() { c.tokens } else { 0 }]).max(saved),
        ..Default::default()
    };
    Work {
        kept: analysis.kept
            + Parts {
                tokens: saved,
                ..Default::default()
            },
        peak: prepare.peak(live + analysis.peak),
    }
}

/// Forecast the largest simultaneous set of allocations, not the sum of
/// independent peaks. Additional text paths execute in publication order.
pub fn estimate(input: InputSize, options: &Options, threads: usize) -> Estimate {
    scheduled(input, options, threads, false)
}

pub(super) fn scheduled(
    input: InputSize,
    options: &Options,
    threads: usize,
    sequential_branches: bool,
) -> Estimate {
    let threads = threads.clamp(1, 32);
    let mut result = Estimate {
        input,
        threads,
        sequential_branches,
        reissue: false,
        request_bytes: 0,
        parts: Vec::new(),
    };
    if input.documents == 0 {
        return result;
    }
    let corpus = sum([
        input.text_bytes,
        input.metadata_bytes,
        rows::<Document>(input.documents),
        input.documents.saturating_mul(80),
        input.tokens.unwrap_or_default().saturating_mul(40),
    ]);
    let request = sum([
        corpus,
        rows::<Rule>(input.rules),
        input.rules.saturating_mul(48),
    ]);
    result.request_bytes = request;
    let mut all = Work::default();
    let paths = std::iter::once(options).chain(options.text_routes.iter().map(|r| &r.options));
    for (index, path) in paths.enumerate() {
        let mut stage = route(input, path, threads as u64, !sequential_branches);
        if index < options.text_routes.len() {
            // The last path takes ownership. Earlier paths clone the corpus,
            // and identical preparations can share at most 48 MiB of rows.
            let shared = stage.kept.tokens.min(48 * MIB);
            stage.peak.tokens = sum([stage.peak.tokens, corpus, shared]);
        }
        all = all.combine(stage, false);
    }
    let mut part = |label: &str, bytes, advice: &str| {
        if bytes > 0 {
            result.parts.push(Cost {
                label: label.into(),
                bytes,
                advice: advice.into(),
            });
        }
    };
    let peak = all.peak;
    part(
        "输入语料与词典",
        request,
        "可先缩小文档范围，或只启用本次需要的词表。",
    );
    part(
        "分词、过滤与审计",
        peak.tokens,
        "可缩短超长正文，减少自动组合词或分词路径。",
    );
    part(
        "词频、共现与网络",
        peak.counts,
        "可缩小共现窗口，聚焦指定词项，或只生成需要的关系表。",
    );
    part(
        "稀疏特征与聚类",
        peak.vectors,
        "可减少保留的文档对、聚类数或主题数。",
    );
    part(
        "关键词与术语",
        peak.keywords,
        "可减少每篇关键词数，或将不同提取方法分开运行。",
    );
    part(
        "语义向量与结果",
        peak.semantic,
        "可关闭完整向量导出，减少近邻数或候选短语数。",
    );
    part(
        "模型与推理批次",
        peak.models,
        "可缩短推理窗口，减小批次，或选择占用较小的模型。",
    );
    result
}
