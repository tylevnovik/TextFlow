//! The worker loads one catalog model at a time. Its file bytes, tokenizer,
//! precision and logical batch size do not shrink on CPU serial fallback.
use super::{Corpus, InputSize, MIB, Parts, Work, ratio, sum};
use crate::semantic::{
    Backend, Embedding, Local, Plan, Runtime, TextSource, Unit,
    models::{Model, Task, model},
    semantic::{IndexKind, KeywordMethod, Projection},
};

fn worker(plan: &Plan, spec: &Model, items: u64, chars: u64, cjk: bool, lanes: u64) -> u64 {
    let file = |name: &str| {
        spec.files
            .iter()
            .find(|f| f.name == name)
            .map_or(0, |f| f.size)
    };
    let weights = file("model.onnx");
    let tokenizer = file("tokenizer.json");
    // ONNX buffer plus parsed / prepacked tensors, and tokenizer tables.
    // These are cold-start ratios, not GPU memory or archive download sizes.
    // Sanity-checked against docs/benchmark-inference.md and cpu-inference.md.
    let (load, resident, base) = match plan.backend {
        Backend::Rten => (200, 120, 12),
        Backend::RtenParallel => (250, 175, 16),
        Backend::Specialized | Backend::SpecializedQ8 => (150, 115, 16),
        Backend::SpecializedGpu => (210, 40, 24),
        Backend::Ort => (200, 130, 76),
        Backend::Directml => (200, 130, 104),
    };
    let fixed = sum([base * MIB, tokenizer.saturating_mul(6)]);
    // batch_end limits the estimated character square per batch; the
    // worker then limits actual padded tokens and attention cells per wave.
    let limit = (spec.max_tokens as u64).clamp(1, 2048);
    let length = sum([chars, 16]).min(limit);
    let batch = (plan.batch_size.clamp(1, 64) as u64).min((2_097_152 / (length * length)).max(1));
    // The row cap applies to the whole group. Reducing the width changes
    // how many logical batches coexist, never a batch's inputs or cache key.
    let rows = (batch * lanes).min(128);
    let width = if cjk {
        length
    } else {
        sum([chars.div_ceil(4), 16]).min(limit)
    };
    let padded = (items.min(rows) * width).min(8192);
    let cells = (padded * width).min(2048 * 2048);
    let hidden = match spec.task {
        Task::Embedding => spec.dimensions as u64,
        Task::Sentiment => 768,
        _ => 384,
    };
    // Hidden-state, QKV and feed-forward scratch plus two attention maps.
    let activations = sum([padded * hidden * 32, cells * hidden.div_ceil(64) * 8]);
    let forward = sum([ratio(weights, resident, 100), activations]);
    sum([fixed, ratio(weights, load, 100).max(forward)])
}

fn phase(results: u64, working: u64, model: u64) -> Work {
    Work::new(
        Parts {
            semantic: results,
            ..Default::default()
        },
        Parts {
            semantic: working,
            models: model,
            ..Default::default()
        },
    )
}

fn graph(plan: &Plan, units: u64, dim: u64, threads: u64) -> Work {
    let a = &plan.analysis;
    let graph_k = a.neighbor_k().max(a.duplicate_k()).min(256) as u64;
    let umap = a.projection == Projection::Umap;
    let k = graph_k
        .max(if a.topics || umap { 15 } else { 0 })
        .min(units.saturating_sub(1));
    let edges = units.saturating_mul(k);
    let approximate = match a.index {
        IndexKind::Exact => false,
        IndexKind::Auto => units > 4096.max(k * 32),
        IndexKind::Hnsw => true,
    };
    let mut working = if k > 0 {
        if approximate {
            sum([edges.saturating_mul(16), units.saturating_mul(512)])
        } else if units <= 16_384 && units > 64 {
            let pair_count = units.div_ceil(64).div_ceil(2);
            let workers = threads.clamp(1, 32).min(pair_count).max(1);
            workers.saturating_mul(sum([edges.saturating_mul(16), units.saturating_mul(40)]))
        } else {
            sum([edges.saturating_mul(16), units.saturating_mul(24)])
        }
    } else {
        0
    };
    if umap || a.topics {
        working = sum([working, edges.saturating_mul(40)]);
    }
    if a.clusters {
        working = sum([
            working,
            units.saturating_mul(48),
            dim * a.cluster_k.min(128) as u64 * 4,
        ]);
    }
    // Only retained neighbors become JSON rows. Thresholds and duplicates
    // are data-dependent. Search is a single top-k scan, not an all-pairs graph.
    let possible =
        |limit: usize| units.saturating_mul((limit.min(256) as u64).min(units.saturating_sub(1)));
    let neighbors = if a.min_similarity <= 0. {
        possible(a.neighbor_k())
    } else {
        possible(a.neighbor_k()).div_ceil(2)
    };
    let duplicates = if a.duplicate_threshold <= 0. {
        possible(a.duplicate_k())
    } else {
        possible(a.duplicate_k()).div_ceil(10)
    };
    let search = units.min(a.search_k() as u64);
    let extra =
        u64::from(a.clusters) + u64::from(a.projection != Projection::None) + u64::from(a.topics);
    let research = plan.research.as_ref().map_or(0, |r| {
        let degree = (r.options.top_k as u64)
            .min(128)
            .min(units.saturating_sub(1));
        units.saturating_mul(1536 + degree * 512)
    });
    phase(
        sum([
            sum([neighbors, duplicates]).saturating_mul(1088),
            search.saturating_mul(1408),
            units.saturating_mul(extra * 1024),
            research,
        ]),
        working,
        0,
    )
}

fn embedding(
    input: InputSize,
    c: Corpus,
    plan: &Plan,
    e: &Embedding,
    spec: &Model,
    lanes: u64,
    threads: u64,
) -> Work {
    let dim = spec.dimensions as u64;
    let text = match e.source {
        TextSource::Terms => c.tokens.saturating_mul(7),
        TextSource::TitleBody => sum([input.text_bytes, c.docs.saturating_mul(72)]),
        TextSource::Original => input.text_bytes,
    };
    // Without sentence boundaries assume ~100 B per sentence or ~600 B per
    // paragraph. Document vectors remain one per document even with windows.
    let units = match e.unit {
        Unit::Document => c.docs,
        Unit::Paragraph => c.docs.max(text.div_ceil(600)),
        Unit::Sentence => c.docs.max(text.div_ceil(100)),
    };
    let window = e
        .window_chars
        .clamp(32, 2048)
        .min(spec.max_tokens.saturating_sub(12))
        .max(1) as u64;
    let chars = text.div_ceil(if input.cjk { 3 } else { 1 });
    let longest = input.max_text_bytes.div_ceil(if input.cjk { 3 } else { 1 });
    let length = chars
        .div_ceil(units)
        .saturating_mul(2)
        .min(longest.max(chars.div_ceil(units)))
        .min(window);
    let windows = units.max(chars.div_ceil(window));
    let vectors = units.saturating_mul(dim * 4);
    let terms = if e.unit == Unit::Document {
        c.tokens
    } else {
        text.div_ceil(5)
    };
    let a = &plan.analysis;
    let rerun = a.keywords && a.keyword_method == KeywordMethod::EmbedRank;
    let tagger = input.cjk && (e.unit != Unit::Document || (rerun && terms > 0));
    let workspace = sum([
        vectors,
        text,
        units.saturating_mul(320),
        if e.unit != Unit::Document {
            terms.saturating_mul(44)
        } else {
            0
        },
        if tagger { 28 * MIB } else { 0 },
    ]);
    // The table stores serialized float strings when export_vectors is on.
    let output = units.saturating_mul(2880 + if e.export_vectors { dim * 12 } else { 0 });
    let mut candidates = 0;
    let mut selected = 0;
    if a.keywords {
        let possible = units
            .saturating_mul(a.candidate_limit.min(256) as u64)
            .min(terms.saturating_mul(if rerun { 4 } else { 3 }));
        // Across-document deduplication is unknown until candidate extraction.
        candidates = ratio(possible, 2, 3);
        selected = units
            .saturating_mul(a.keyword_k.min(64) as u64)
            .min(possible);
    }
    let phrases = sum([
        candidates.saturating_mul(dim * 4 + 176),
        if rerun {
            sum([vectors, terms.saturating_mul(2)])
        } else {
            0
        },
    ]);
    let pending = windows
        .max(candidates)
        .min(2048)
        .saturating_mul(dim * 4 + 256);
    let process = worker(
        plan,
        spec,
        windows.max(candidates),
        length,
        input.cjk,
        lanes,
    );
    let infer = phase(
        output,
        sum([workspace, phrases, pending, windows.saturating_mul(32)]),
        process,
    );
    // embeddings::run stops the process before graph construction and MMR.
    let mut analysis = graph(plan, units, dim, threads);
    let keyword_rows = selected.saturating_mul(1088);
    analysis.kept.semantic = sum([analysis.kept.semantic, keyword_rows]);
    analysis.peak.semantic = sum([analysis.peak.semantic, workspace, phrases, keyword_rows]);
    let mut work = infer.combine(analysis, false);
    if plan.rerank
        && let Ok(spec) = model("mmarco-reranker")
    {
        // Reranking scores every search candidate before truncating results.
        let n = units.min(a.search_k() as u64);
        // The cross-encoder sees (query, window) pairs. Its own window
        // depends on the query, not the embedding's window_chars setting.
        // Use only the selected units' share of the text and keep short
        // inputs at their estimated length instead of padding to the limit.
        let query = plan.query.trim().chars().count() as u64;
        let window = (spec.max_tokens as u64)
            .saturating_sub(query + 12)
            .clamp(32, 320);
        let pairs = n.max(ratio(chars, n, units).div_ceil(window));
        let pair_length = query + chars.div_ceil(units).min(window);
        work = work.combine(
            phase(
                n.saturating_mul(1408),
                sum([workspace, phrases]),
                worker(plan, spec, pairs, pair_length, input.cjk, lanes),
            ),
            false,
        );
    }
    work
}

pub(super) fn analyze(input: InputSize, c: Corpus, plan: &Plan, threads: u64) -> Work {
    // Local only starts its worker on demand. Ask the same runtime as
    // language::Sources::project for each proposed thread count.
    let lanes = Local::new(threads as usize, plan.backend).group_size() as u64;
    let mut work = Work::default();
    if let Some(e) = &plan.embedding
        && let Ok(spec) = model(&e.model)
    {
        work = embedding(input, c, plan, e, spec, lanes, threads);
    }
    for id in plan.required() {
        let Ok(spec) = model(id) else { continue };
        let width = match spec.task {
            Task::Sentiment => 1024,
            Task::Ner => 3072,
            Task::ZeroShot => 1152 + plan.labels.len().min(64) as u64 * 96,
            // Acceleration files are not a second model.
            Task::Embedding | Task::Rerank | Task::Acceleration => continue,
        };
        let window = (spec.max_tokens as u64).saturating_sub(16).clamp(32, 320);
        let chars = input.text_bytes.div_ceil(if input.cjk { 3 } else { 1 });
        let windows = c.docs.max(chars.div_ceil(window));
        let length = chars.div_ceil(c.docs).min(window);
        let process = worker(plan, spec, windows, length, input.cjk, lanes);
        let items = if spec.task == Task::Ner {
            windows
        } else {
            c.docs
        };
        let mut results = items.saturating_mul(width);
        if spec.task == Task::ZeroShot && !plan.labels.is_empty() && !plan.stance.is_empty() {
            results = sum([results, c.docs.saturating_mul(1152)]);
        }
        work = work.combine(phase(results, windows.min(1024) * 2048, process), false);
    }
    work
}
