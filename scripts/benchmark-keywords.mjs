// End-to-end benchmark of the shipping CLI. No network access, model installs,
// or copies of abstracts, predictions or vectors in the aggregate report.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {parseArgs} from "node:util";
import {check, digest, fileDigest, saveReport, withScratch} from "./verify/acceptance.mjs";
import {loadCorpus, measure, median, pairedF1} from "./verify/keyword-metrics.mjs";

const {values: flags} = parseArgs({options: Object.fromEntries([
  "exe", "data", "model-dir", "out", "scratch", "threads", "repeats", "mode", "limit", "candidates",
  "model", "language", "min-length",
].map(k => [k, {type: "string"}]))});
const mode = flags.mode ?? "all";
check(["all", "lexical", "semantic"].includes(mode), "mode: all | lexical | semantic");
for (const key of ["exe", "data", "out", "scratch", ...(mode === "lexical" ? [] : ["model-dir"])]) {
  check(flags[key], "missing --" + key);
}
check(!fs.existsSync(flags.out), "use a new report path");
const exe = path.resolve(flags.exe);
const threads = Number(flags.threads ?? 6), repeats = Number(flags.repeats ?? 3);
const limit = Number(flags.limit ?? 1000), candidates = Number(flags.candidates ?? 32);
const minLength = Number(flags["min-length"] ?? 1);
const language = flags.language ?? "both";
check(["zh","en","both"].includes(language), "language: zh | en | both");
for (const [n, min, max] of [[threads,1,32],[repeats,1,30],[limit,1,1000],[candidates,10,256],[minLength,1,16]]) {
  check(Number.isInteger(n) && n >= min && n <= max, "invalid benchmark parameter");
}
const datasets = {
  zh: ["csl.tsv", "5337bc382d7d96005a1cfec3d7370057f2470aba3ef72f9c1cd642865c1c4847"],
  en: ["inspec.jsonl", "61cdc164c41e27da57264626071e46a01a5c26041b37a1e11b9af0fe4691fb6c"],
};
const model = flags.model ?? "multilingual-e5-small";
const base = {frequency:false, term_document:false, term_year:false, cooccurrence:false};
const report = {
  mode, threads, lexicalRepeats:repeats, candidates, limit, minLength, exeSha256:fileDigest(exe),
  host:{cpu:os.cpus()[0]?.model.trim(), logicalCPUs:os.cpus().length, os:os.platform(), arch:os.arch(), bun:Bun.version},
  corpora:{},
};

function run(home, documents, options, n, cache, stage = "filtered") {
  const cmd = [exe, "--threads", String(n)];
  if (cache) cmd.push("--vector-cache", cache);
  const stdin = Buffer.from(JSON.stringify({stage, documents, options:{...base, ...options}}));
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.toUpperCase().startsWith("TEXTFLOW_")));
  Object.assign(env, {TEMP:home, TMP:home, TMPDIR:home, TEXTFLOW_WORKSPACE_ROOT:home});
  if (flags["model-dir"]) env.TEXTFLOW_MODEL_DIR = path.resolve(flags["model-dir"]);
  const start = performance.now();
  const proc = Bun.spawnSync({cmd, cwd:home, env, stdin, stdout:"pipe", stderr:"pipe", timeout:1_800_000, windowsHide:true});
  const wallMs = performance.now() - start;
  check(proc.success, "Compute failed " + proc.stderr.toString().slice(-800));
  const r = JSON.parse(proc.stdout.toString());
  check(r.document_count === documents.length && r.parallelism >= 1 && r.parallelism <= n, "document or thread count mismatch");
  const stats = {
    preparationMs:r.preparation_ms, analysisMs:r.vectors_ms, engineMs:r.duration_ms, wallMs, parallelism:r.parallelism,
    computePeakKiB:proc.resourceUsage?.maxRSS ?? null,
  };
  return {r, stats};
}

function quality(rows, refs, reference) {
  const current = new Map();
  const result = {at5:measure(rows, refs, 5), at10:measure(rows, refs, 10, current)};
  if (!reference.size) {
    for (const [key, value] of current) reference.set(key, value);
  } else {
    result.pairedAt10 = pairedF1(current, reference);
  }
  return result;
}

function lexical(home, docs, refs, out) {
  const tfidf = new Map();
  for (const name of ["tfidf", "yake", "rake", "textrank", "positionrank", "topicrank", "multipartiterank",
    "c_value", "nc_value", "cosine", "jaccard", "dice"]) {
    const pairs = ["cosine", "jaccard", "dice"].includes(name);
    const opts = pairs ? {similarity:true, similarity_method:name, min_similarity:0.01, similarity_top_k:200}
      : {keyword_method:name, keywords:true, top_k_per_doc:10, top_k_project:100};
    const once = n => {
      const {r, stats} = run(home, docs, opts, n);
      const rows = pairs ? r.tables.similarity_table : r.tables.keyword_result;
      check(rows.length && r.batches.includes(pairs ? "sparse_" + name + "_top_k" : name + "_keywords"), "unexpected algorithm");
      check(pairs || name === "tfidf" || !r.batches.includes("tfidf"), "unused matrix");
      const boundaries = r.operations?.keyword_extraction?.details?.boundaries;
      return {rows, stats, hash:digest(JSON.stringify(rows)), boundaries};
    };
    let baseline;
    const singles = [], stats = [];
    for (let i = 0; i < repeats; i++) {
      // Alternate order so the same thread count does not always run first.
      for (const single of [i % 2 === 0, i % 2 !== 0]) {
        const trial = once(single ? 1 : threads);
        baseline ??= trial;
        check(trial.hash === baseline.hash, "non-deterministic results: " + name);
        (single ? singles : stats).push(trial.stats);
      }
    }
    const result = pairs ? {pairs:baseline.rows.length} : quality(baseline.rows, refs, tfidf);
    if (pairs) {
      check(baseline.rows.every((p,i,a) => p.similarity_method === name && p.similarity >= 0.01 &&
        p.similarity <= 1 && (!i || a[i-1].similarity >= p.similarity)), "invalid pair ranking");
      if (name !== "cosine") {
        const sets = new Map(docs.map(d => [d.doc_id, new Set(d.filtered_tokens.flatMap(t => t.split(/\s+/u).filter(Boolean)))]));
        for (const p of baseline.rows) {
          const a = sets.get(p.doc_id_a), b = sets.get(p.doc_id_b);
          const common = [...a].filter(t => b.has(t)).length;
          const expected = name === "dice" ? 2 * common / (a.size + b.size) : common / (a.size + b.size - common);
          check(Math.abs(p.similarity - expected) <= 5.00001e-7, "wrong set similarity");
        }
      }
    }
    out[name] = {...result, singles, trials:stats, hash:baseline.hash, boundaries:baseline.boundaries,
      singleMedianMs:median(singles.map(t => t.engineMs)), medianMs:median(stats.map(t => t.engineMs)),
      peakKiB:Math.max(...stats.map(t => t.computePeakKiB))};
    console.log(name, "ms", out[name].medianMs, "F1@10", result.at10?.f1 ?? "n/a");
  }
}

function semantic(home, docs, refs, out) {
  for (const name of ["keybert", "embedrank"]) {
    const cache = path.join(home, "vectors-" + name);
    const noMmr = new Map();
    let first, reference;
    for (const [label, mmr, lambda] of [["cold",false,0.7], ["warm",false,0.7], ["control",true,1],
      ["mmr",true,0.7], ["mmr50",true,0.5], ["mmr85",true,0.85]]) {
      const opts = {semantic:{backend:"rten", embedding:{model, export_vectors:false},
        analysis:{keywords:true, keyword_method:name, keyword_k:10, candidate_limit:candidates, mmr, mmr_lambda:lambda}}};
      const {r, stats} = run(home, docs, opts, threads, cache);
      const rows = r.tables.semantic_keywords;
      const audit = r.operations.semantic_embedding.details;
      const info = audit.analysis.keywords;
      check(rows.length && (info.keyword_method ?? "keybert") === name && !!info.mmr === mmr &&
        (!mmr || info.mmr_lambda === lambda), "incorrect semantic method");
      const batches = audit.batches;
      const inferred = batches.reduce((s,b) => s+b.inferred, 0);
      const hits = batches.reduce((s,b) => s+b.cache_hits, 0);
      check(batches.every(b => b.model === model && (!b.inferred || b.engine?.startsWith("rten/")) &&
        !b.cache_warning), "model or cache mismatch");
      check(label === "cold" ? inferred > 0 && !hits : !inferred && hits > 0, "unexpected cache behavior");
      const {model_sha256, revision, engine, precision} = batches[0];
      if (label === "cold") report.embedding = {model, model_sha256, revision, engine, precision};
      const hash = digest(JSON.stringify(rows.map(r => [r.doc_id,r.term,r.rank,r.score])));
      const top = digest(JSON.stringify(rows.filter(r => r.rank === 1).map(r => [r.doc_id,r.term,r.score])));
      if (label === "cold") { first = top; reference = hash; }
      check(top === first && (label.startsWith("mmr") || hash === reference), "cache or lambda=1 changed selection");
      if (mmr) for (const row of rows) {
        check(Number.isFinite(row.max_similarity) && row.max_similarity >= -1.00001 && row.max_similarity <= 1.00001 &&
          Math.abs(row.mmr_score - (lambda * row.score - (1 - lambda) * row.max_similarity)) < 1e-6, "incorrect MMR score");
      }
      out[name + "_" + label] = {...quality(rows, refs, noMmr), stats, hash, inferred, hits, lambda:mmr ? lambda : null,
        uniqueCandidates:info.unique_candidates, comparisons:info.mmr_comparisons ?? 0,
        boundaries:info.content_embedding?.boundaries};
      console.log(name, label, "ms", stats.engineMs, "F1@10", out[name+"_"+label].at10.f1);
    }
  }
}

for (const [lang, [file, sha]] of Object.entries(datasets)) {
  if (language !== "both" && language !== lang) continue;
  withScratch(flags.scratch, "keyword-" + lang + "-", home => {
    const data = fs.readFileSync(path.join(flags.data, file));
    check(digest(data) === sha, "verify benchmark source bytes for " + file);
    const corpus = loadCorpus(lang, data.toString("utf8"));
    const input = corpus.documents.slice(0, limit);
    const refs = new Map(input.map(d => [d.doc_id, corpus.references.get(d.doc_id)]));
    // Prepare once via the native tokenizer. The raw text is used for gap
    // checks and embedding. Never provide answer keys, even as metadata.
    const {r, stats} = run(home, input, {include_tokens:true, min_token_length:minLength}, threads, null, "raw");
    const docs = r.tables.filtered_documents.map(({doc_id,filtered_tokens},i) => {
      check(doc_id === input[i].doc_id, "changed document order");
      return {doc_id, filtered_tokens, raw_text:input[i].raw_text};
    });
    check(docs.length === refs.size, "missing tokenized documents");
    const labels = [...refs.values()].reduce((counts, row) => {
      counts.all += row.all.size;
      counts.present += row.present.size;
      return counts;
    }, {all:0, present:0});
    const out = report.corpora[lang] = {file, sha, docs:docs.length, labels, tokenCount:r.token_count,
      tokenization:stats, runs:{}};
    console.log(lang, docs.length, r.token_count);
    if (mode !== "semantic") lexical(home, docs, refs, out.runs);
    if (mode !== "lexical") semantic(home, docs, refs, out.runs);
  });
}
saveReport(flags.out, report);
