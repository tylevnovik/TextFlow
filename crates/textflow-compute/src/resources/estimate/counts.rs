//! Match the dense, partitioned and sparse window paths in textflow-kernels.
use super::{Corpus, Parts, Work, ratio, rows, sum};
use crate::{Candidates, Cooccurrence, Frequency, Options, Projection, TermDoc, TermYear};

pub(super) fn triangle(n: u64) -> u64 {
    ratio(n, n.saturating_sub(1), 2)
}

fn focused(o: &Options, projection: Projection, vocab: u64) -> u64 {
    let Some(f) = &o.focus else { return vocab };
    if f.max_terms == 0 || !f.consumers.contains(&projection) {
        return vocab;
    }
    // Phrase candidates permit the component words as well.
    let width = if matches!(f.from, Candidates::Keywords) {
        4
    } else {
        1
    };
    vocab.min((f.max_terms as u64).saturating_mul(width))
}

/// Distinct pairs surviving the threshold, and transient bytes for counting.
fn pairs(c: Corpus, o: &Options, threads: u64) -> (u64, u64) {
    let vocab = focused(o, Projection::CooccurrenceAnalysis, c.vocab);
    let width = o.cooccurrence_window.min(128) as u64;
    let min = o.min_cooccurrence.max(1) as u64;
    if !o.cooccurrence || width < 2 || vocab < 2 || min > c.tokens {
        return (0, 0);
    }
    // A pair at distance j is visited once, even if it contributes to
    // several windows. No update crosses the end of a document.
    let updates = sum((1..width).map(|j| {
        c.tokens
            .saturating_sub(c.docs.saturating_mul(j))
            .max(c.longest.saturating_sub(j))
    }));
    if updates == 0 {
        return (0, 0);
    }
    let cells = triangle(vocab);
    // Adjacent pairs are a bounded proxy for the repetition of other
    // distances. Raw text has no such evidence before tokenization.
    let distinct = c
        .bigrams
        .map_or_else(|| ratio(updates, 3, 5), |n| ratio(updates, n, c.adjacent()))
        .min(cells);
    // Keep single encounters close enough to cover 'min' windows, plus a
    // fraction of more distant pairs likely to repeat elsewhere.
    let retained = ratio(
        distinct,
        width.saturating_sub(min).max(1),
        width.saturating_sub(1).max(min),
    );
    let dense_limit = if threads > 1 { 262_144 } else { 2_097_152 };
    let index = if cells <= dense_limit && cells <= updates / 2 {
        let copies = if c.tokens >= 16_384 {
            threads
                .min(c.docs)
                .min(c.tokens / 8192)
                .min(2_097_152 / cells)
        } else {
            1
        };
        // Dense counters plus the first-occurrence list.
        sum([cells * 8 * copies, updates.min(distinct * copies) * 16])
    } else if vocab <= 65_536 && (131_072..=6_291_456).contains(&updates) && threads > 1 {
        // 12-byte changes and 128 bins with one temporary map per worker.
        let workers = threads.min(c.docs).min(updates / 65_536);
        sum([updates * 24, updates.div_ceil(128) * workers * 24])
    } else {
        let reserved = updates
            .min(cells)
            .min(2_097_152)
            .min(vocab.saturating_mul(96));
        // The sparse IndexMap stores one hash, a pair of IDs, the count
        // and a slot in the separate index. For supplied streams the entry
        // reservation is known more closely than for unsplit text.
        reserved
            .max(distinct)
            .saturating_mul(if c.bigrams.is_some() { 40 } else { 48 })
    };
    (
        retained,
        sum([c.tokens.saturating_mul(8), c.docs.saturating_mul(8), index]),
    )
}

fn graph(o: &Options, pairs: u64, c: Corpus, threads: u64, overlap: bool) -> Work {
    let mut kept = 0;
    let mut scratch = 0;
    if let Some(cfg) = &o.network {
        let edges = pairs.min(cfg.max_edges as u64);
        let nodes = c.vocab.min(edges.saturating_mul(2));
        let node_width = 320
            + u64::from(cfg.graph_metrics) * 800
            + u64::from(cfg.community_method.is_some()) * 400;
        let links = triangle(nodes).min(cfg.link_prediction_top_n.unwrap_or(0) as u64);
        kept = sum([
            nodes.saturating_mul(node_width),
            edges.saturating_mul(448),
            links.saturating_mul(384),
        ]);
        // Brandes keeps one summed vector per fixed range for deterministic
        // reduction. Its queues, paths and distances only exist per worker.
        let centrality = if cfg.graph_metrics {
            let chunks = nodes.div_ceil(nodes.div_ceil(16).max(32));
            let active = threads.min(chunks);
            sum([
                nodes.saturating_mul(8 * chunks),
                nodes.saturating_mul(48 * active),
                edges.min(nodes).saturating_mul(16 * active),
            ])
        } else {
            0
        };
        let search = if links > 0 {
            let active = if nodes >= 256 && cfg.link_prediction_top_n.is_some_and(|n| n <= 8192) {
                threads.min(16)
            } else {
                1
            };
            sum([
                nodes.saturating_mul(16 * active),
                links.saturating_mul(24 * active),
            ])
        } else {
            0
        };
        let community = match cfg.community_method {
            Some(crate::Community::GreedyModularity) => {
                sum([edges.saturating_mul(192), nodes.saturating_mul(72)])
            }
            Some(crate::Community::LabelPropagation) => nodes.saturating_mul(48),
            None => 0,
        };
        let operators = [centrality, search, community];
        let scratch_operators = if overlap && edges >= 256 && threads > 1 {
            sum(operators)
        } else {
            operators.into_iter().max().unwrap_or(0)
        };
        scratch = sum([
            edges.saturating_mul(144),
            nodes.saturating_mul(160),
            scratch_operators,
        ]);
    }
    if o.technology.is_some() {
        kept = sum([kept, c.vocab.saturating_mul(1152)]);
    }
    for comparison in [&o.group_compare, &o.keyness].into_iter().flatten() {
        // The input summary lacks metadata cardinalities. Use configured
        // groups where present; otherwise assume a small number of groups.
        let groups = (comparison.comparison_groups.len() as u64)
            .max(2)
            .min(c.docs);
        let entries = c.nonzero.min(c.vocab.saturating_mul(groups));
        kept = sum([kept, entries.saturating_mul(800)]);
        scratch = scratch.max(entries.saturating_mul(80));
    }
    Work::new(
        Parts {
            counts: kept,
            ..Default::default()
        },
        Parts {
            counts: scratch,
            ..Default::default()
        },
    )
}

pub(super) fn analyze(c: Corpus, o: &Options, threads: u64, overlap: bool) -> Work {
    let (pair_count, space) = pairs(c, o, threads);
    let later = graph(o, pair_count, c, threads, overlap);
    if !o.uses_counts() || c.tokens == 0 {
        return later;
    }
    let vocab = |projection| focused(o, projection, c.vocab);
    let freq = if o.frequency {
        vocab(Projection::FrequencyStatistics)
    } else {
        0
    };
    let documents = if o.term_document {
        c.nonzero
            .min(vocab(Projection::TermDocumentAnalysis).saturating_mul(c.docs))
    } else {
        0
    };
    let years = if o.term_year {
        // Estimate up to ten distinct year buckets per term when metadata
        // cardinalities are unknown, never more than document-term rows.
        c.nonzero
            .min(vocab(Projection::TermYearAnalysis).saturating_mul(c.docs.min(10)))
    } else {
        0
    };
    let kept = sum([
        rows::<Frequency>(freq),
        freq.saturating_mul(16),
        rows::<TermDoc>(documents),
        rows::<TermYear>(years),
        rows::<Cooccurrence>(pair_count),
        if documents > 0 || years > 0 || pair_count > 0 {
            c.vocab.saturating_mul(32)
        } else {
            0
        },
    ]);
    // The kernel's compact tuples are converted into typed output after
    // counting. Do not overlap the complete hash tables with the final rows.
    let indexing = sum([
        c.vocab.saturating_mul(80),
        documents.saturating_mul(32),
        years.saturating_mul(72),
        space,
        pair_count.saturating_mul(24),
    ]);
    let conversion = documents
        .saturating_mul(32)
        .max(pair_count.saturating_mul(40));
    let scratch = conversion.max(indexing.saturating_sub(kept));
    Work::new(
        Parts {
            counts: kept,
            ..Default::default()
        },
        Parts {
            counts: scratch,
            ..Default::default()
        },
    )
    .combine(later, false)
}
