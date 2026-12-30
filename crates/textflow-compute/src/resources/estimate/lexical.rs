use super::{Corpus, InputSize, MIB, Parts, Work, counts, neural, ratio, rows, sum};
use crate::{
    Algorithm, DocumentCluster, FeatureTerm, InstitutionKeyword, InstitutionTopic, Keyword,
    KeywordCluster, KeywordMethod, Options, Similarity,
};

fn method(c: Corpus, o: &Options) -> Option<KeywordMethod> {
    if !o.keywords && !o.institution_keywords {
        return None;
    }
    // Match Options::resolved_keywords without preparing the documents.
    Some(match o.keyword_method {
        KeywordMethod::Auto if c.tokens == 0 || (c.docs < 2000 && c.tokens < 150_000) => {
            KeywordMethod::Yake
        }
        KeywordMethod::Auto => KeywordMethod::Tfidf,
        m => m,
    })
}

fn term_tables(c: Corpus, nc: bool) -> u64 {
    // Retained phrases, their scores and optional context weights. This is
    // also the fallback when no token stream is available for inspection.
    let ranked = c.tokens.div_ceil(3).min(1_000_000) * if nc { 112 } else { 88 };
    let Some(pairs) = c.bigrams else {
        return ranked;
    };
    // terms/cvalue.rs counts *all* single words before pruning. Most pairs
    // require two supported words, but when no repeated phrase survives,
    // the fallback counts every adjacent pair. Near-unique adjacency warns
    // of the latter, even though we cannot inspect the actual candidates.
    let words = c.vocab.min(500_000);
    let candidates = if pairs == c.adjacent() {
        pairs
    } else {
        pairs.min(c.tokens.saturating_sub(words))
    }
    .min(1_000_000 - words);
    // Phrase (four IDs), Term (40 B), one control byte per bucket. Round
    // the current table to a power of two at 7/8 load and account for its
    // previous half-sized allocation while growing. The earlier table
    // stays live while extending phrases, but does not grow at that time.
    let table = |entries: u64| {
        if entries == 0 {
            0
        } else {
            ratio(entries, 8, 7).next_power_of_two() * 57
        }
    };
    let singles = table(words);
    let doubles = table(candidates);
    ranked.max(singles + (singles / 2).max(doubles + doubles / 2))
}

fn keywords(c: Corpus, o: &Options, threads: u64) -> Work {
    use KeywordMethod::*;
    let Some(method) = method(c, o) else {
        return Work::default();
    };
    let workers = if c.docs >= 4 { threads.min(c.docs) } else { 1 };
    let local = c.active(workers);
    let count = c
        .docs
        .saturating_mul(o.top_k_per_doc as u64)
        .min(c.tokens.saturating_mul(2));
    let project = count.min(o.top_k_project as u64);
    let mut kept = if o.keywords {
        rows::<Keyword>(sum([count, project]))
    } else {
        0
    };
    if o.institution_keywords {
        kept = sum([kept, rows::<InstitutionKeyword>(count)]);
    }
    // Most slots share strings, but the document output owns unique terms.
    kept = sum([kept, count.saturating_mul(40)]);
    let scratch = match method {
        Tfidf | Auto => sum([c.vocab.saturating_mul(48), c.longest.saturating_mul(16)]),
        Yake => local.saturating_mul(416),
        Rake => local.saturating_mul(192),
        CValue | NcValue => {
            // C/NC build one project-wide corpus after the document chunks.
            // Their candidate and stream caps apply before the output cutoff.
            let project = if o.keywords {
                sum([
                    c.tokens.min(8_000_000) * 8,
                    c.vocab.min(500_000) * 88,
                    term_tables(c, method == NcValue),
                ])
            } else {
                0
            };
            local.saturating_mul(192).max(project)
        }
        TextRank | PositionRank | TopicRank | MultipartiteRank => {
            let edges = match method {
                TextRank => local,
                PositionRank => local.saturating_mul(9),
                _ => counts::triangle(local.div_ceil(workers).min(128)) * workers,
            };
            sum([
                local.min(4096 * workers) * 144,
                local.saturating_mul(2).min(8192 * workers) * 120,
                edges.min(65_536 * workers) * 72,
            ])
        }
    };
    Work::new(
        Parts {
            keywords: kept,
            ..Default::default()
        },
        Parts {
            keywords: sum([scratch, count.saturating_mul(88)]),
            ..Default::default()
        },
    )
}

fn matrix(c: Corpus) -> u64 {
    // CSR offsets, indices and weights, with vocabulary, DF and ranking.
    sum([
        c.docs.saturating_mul(8),
        c.nonzero.saturating_mul(24),
        c.vocab.saturating_mul(72),
    ])
}

fn similarity(c: Corpus, o: &Options, threads: u64) -> (u64, u64) {
    if !o.similarity || c.vocab == 0 || c.docs < 2 {
        return (0, 0);
    }
    let limit = counts::triangle(c.docs).min(o.similarity_top_k as u64);
    let terms = c
        .vocab
        .min(o.similarity_feature_limit().unwrap_or(usize::MAX) as u64);
    let postings = c.nonzero.min(terms.saturating_mul(c.docs));
    // The triangle bounds the global heap only. Each worker has one row of
    // scores, touched indices and its heap, capped by the 64 MiB kernel pool.
    let each = sum([c.docs.saturating_mul(16), limit.saturating_mul(24)]);
    let work = if o.min_similarity <= 0. {
        counts::triangle(c.docs)
    } else {
        ratio(
            postings,
            postings.div_ceil(terms.max(1)).saturating_sub(1),
            2,
        )
    };
    let workers = if c.docs >= 512 && work >= 131_072 {
        threads
            .min((64 * MIB / each.max(1)).max(1))
            .min(work / 65_536)
    } else {
        1
    };
    let scratch = sum([
        each.saturating_mul(workers),
        c.docs.saturating_mul(24),
        c.vocab.saturating_mul(16),
        c.nonzero.saturating_mul(16),
        postings.saturating_mul(16),
    ]);
    (rows::<Similarity>(limit), scratch)
}

fn vectors(c: Corpus, o: &Options, threads: u64, shared: bool, concurrent: bool) -> Work {
    if !o.needs_matrix(method(c, o)) {
        return Work::default();
    }
    let (mut kept, mut scratch) = similarity(c, o, threads);
    if o.feature_terms {
        kept = sum([
            kept,
            rows::<FeatureTerm>(c.vocab),
            c.vocab.saturating_mul(16),
        ]);
    }
    // Sparse rows and centers, with one reusable dense axis for distances.
    let mut axis = |height: u64, width: u64, k: usize| {
        let centers = width.saturating_mul(k.min(32) as u64).min(c.nonzero);
        let space = sum([
            height.saturating_mul(88),
            width.saturating_mul(24),
            c.nonzero.saturating_mul(32),
            centers.saturating_mul(16),
        ]);
        scratch = if concurrent {
            sum([scratch, space])
        } else {
            scratch.max(space)
        };
    };
    if o.document_clusters
        || (o.institution_topics
            && !o.institution_keyword_members
            && o.institution_topic_k.is_none())
    {
        axis(c.docs, c.vocab, o.cluster_k);
        if o.document_clusters {
            kept = sum([kept, rows::<DocumentCluster>(c.docs)]);
        }
    }
    if o.keyword_clusters {
        let k = o
            .branches
            .as_ref()
            .map_or(o.cluster_k, |b| b.keyword_cluster_k);
        axis(c.vocab, c.docs, k);
        kept = sum([kept, rows::<KeywordCluster>(c.vocab)]);
    }
    if o.institution_topics {
        kept = sum([kept, rows::<InstitutionTopic>(c.docs)]);
    }
    if let Some(spec) = o.topic_model {
        // Both fits use CSR plus its transpose. LDA holds a second V * k
        // array of expected term probabilities.
        let k = spec.topic_model_k.clamp(1, 32) as u64;
        let cells = sum([c.docs, c.vocab]).saturating_mul(k).min(16_777_216);
        let extra = if spec.topic_algorithm == Algorithm::Lda {
            c.vocab.saturating_mul(k).min(cells) * 8
        } else {
            0
        };
        scratch = scratch.max(sum([c.nonzero.saturating_mul(36), cells * 8, extra]));
        let terms = c
            .vocab
            .min(spec.top_terms_per_topic as u64)
            .saturating_mul(k);
        kept = sum([kept, c.docs.saturating_mul(640), terms.saturating_mul(512)]);
    }
    if !shared {
        scratch = sum([scratch, matrix(c)]);
    }
    Work::new(
        Parts {
            vectors: kept,
            ..Default::default()
        },
        Parts {
            vectors: scratch,
            ..Default::default()
        },
    )
}

pub(super) fn analyze(
    input: InputSize,
    o: &Options,
    c: Corpus,
    threads: u64,
    overlap: bool,
) -> Work {
    let passes = std::iter::once(o).chain(o.analysis_passes.iter().map(|p| &p.options));
    let mut readers = passes.clone().filter(|p| p.needs_matrix(method(c, p)));
    let shared = readers.clone().take(2).count() == 2
        && readers.all(|p| p.branches.is_some() || p.feature_term_count.is_none());
    let mut all = Work::default();
    let fork = overlap && threads > 1 && c.tokens >= super::super::BRANCH_MIN as u64;
    let concurrent = overlap && threads > 1 && c.nonzero >= super::super::BRANCH_MIN as u64;
    for (index, pass) in passes.enumerate() {
        let parallel_keywords = concurrent && method(c, pass) == Some(KeywordMethod::Tfidf);
        let mut work = keywords(c, pass, threads)
            .combine(
                vectors(c, pass, threads, shared, concurrent),
                parallel_keywords,
            )
            .combine(
                counts::analyze(c, pass, threads, overlap),
                fork && pass.uses_vectors(),
            );
        if let Some(plan) = pass.semantic.as_deref() {
            work = work.combine(neural::analyze(input, c, plan, threads), false);
        }
        // At most the first two projections overlap. Neural passes and
        // later projections are sequential regardless of the CPU pool size.
        let parallel = index == 1 && fork && o.semantic.is_none() && pass.semantic.is_none();
        all = all.combine(work, parallel);
    }
    if shared {
        all.peak.vectors = sum([all.peak.vectors, matrix(c)]);
    }
    all
}
