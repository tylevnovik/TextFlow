// Exercise an installed Compute build with local, provisioned models. Only
// aggregate validation metrics are retained. No corpus text, paths or vectors.
import fs from "node:fs";
import path from "node:path";
import { parseArgs, isDeepStrictEqual } from "node:util";
import { canonical, check, fileDigest, load, parseJSON, root, sameSet, saveReport, withScratch } from "./verify/acceptance.mjs";
import { BGE, E5, INT8, MODELS, OPERATIONS, RESEARCH, Release, cosine } from "./verify/semantic-runner.mjs";

const usage = `bun scripts/verify-semantic-release.mjs --exe <textflow-compute.exe> --model-dir <provisioned models>
  --corpus <query.json> --scratch <dir> --report <new.json> [--threads 6] [--accelerated]
Pass a real paper/patent query with unique document IDs, titles, years, English and Chinese texts.
Add --accelerated to test the preinstalled ORT and DirectML pack.`;

function sourceCounts(docs) {
  const counts = new Map();
  for (const {source} of docs) {
    check(typeof source === "string" && source, "missing source");
    counts.set(source, (counts.get(source) ?? 0) + 1);
  }
  return Object.fromEntries(counts);
}

function cacheSuite(app, docs) {
  const titles = docs.slice(0, 32).map(doc => ({...doc, raw_text: doc.title}));
  const changed = titles.slice();
  changed[0] = {...changed[0], raw_text: Array.from(docs[0].raw_text).slice(0, 220).join("")};
  const options = {flags: ["--embed", BGE, "--search", "battery materials"], cache: "zh"};
  const before = app.run("fp32", titles, null, options).tables;
  const warm = app.run("fp32_warm", titles, null, options).tables;
  const after = app.run("fp32_one_edit", changed, null, options).tables;
  check(isDeepStrictEqual(before, warm) && before.semantic_search.length, "FP32 repeat or search");
  const count = app.runs.fp32.batches.inferred;
  check(count > 0 && count === app.runs.fp32_warm.batches.cache_hits, "FP32 warm cache");
  const edit = app.runs.fp32_one_edit.batches;
  check(edit.inferred === 1 && edit.cache_hits === count - 1, "one changed FP32 title");
  const prev = before.semantic_embedding, next = after.semantic_embedding;
  check(prev[0].vector !== next[0].vector && isDeepStrictEqual(prev.slice(1), next.slice(1)), "stale or unstable cache");
  const flags = ["--embed", INT8];
  app.run("int8", titles, null, {flags, cache: "zh"});
  const edited = app.run("int8_one_edit", changed, null, {flags, cache: "zh"}).tables;
  const uncached = app.run("int8_fresh", changed, null, {flags}).tables;
  check(isDeepStrictEqual(edited, uncached), "INT8 batch cache after one edit differs from clean recomputation");
  check(app.runs.int8.batches.cache_hits === 0 && app.runs.int8_one_edit.batches.inferred > 0, "cross-model reuse or stale INT8 results");
}

export function checkEntityOffsets(table, docs) {
  const raw = new Map(docs.map(doc => [doc.doc_id, Buffer.from(doc.raw_text)]));
  for (const {doc_id, start_byte: start, end_byte: end, entity, score} of table) {
    const text = raw.get(doc_id);
    check(text && Number.isSafeInteger(start) && Number.isSafeInteger(end) && start >= 0 && start < end &&
      end <= text.length && text.subarray(start, end).equals(Buffer.from(entity)) &&
      Number.isFinite(score) && score >= 0 && score <= 1, "invalid entity offsets or score");
  }
}

function probability(values, label) {
  check(values.every(v => Number.isFinite(v) && v >= 0 && v <= 1) &&
    Math.abs(values.reduce((a, b) => a + b, 0) - 1) < 1e-5, label + " distribution");
}

function chineseSuite(app, docs) {
  const zh = docs.filter(d => /[\u4e00-\u9fff]/u.test(d.raw_text));
  check(zh.length >= 5, "need at least five Chinese texts");
  const plan = {
    embedding: {model: BGE},
    analysis: {
      search: true, hybrid: true, neighbors: true, duplicates: true, clusters: true, projection: "umap", topics: true,
      keywords: true, top_k: 5, keyword_k: 3, candidate_limit: 6, index: "hnsw", min_similarity: 0
    },
    query: "机器学习", rerank: true, research: {}, sentiment: true, ner: true, labels: ["能源", "人工智能"], stance: "人工智能可以提高效率"
  };
  const {tables, details} = app.run("zh_all", zh, plan, {reports: true});
  check(OPERATIONS.every(key => key === "semantic_research" || Object.hasOwn(tables, key)), "missing semantic tables");
  const ids = zh.map(d => d.doc_id);
  for (const name of ["embedding", "sentiment", "stance", "zero_shot", "projection", "clusters", "topics"]) {
    const rows = tables["semantic_" + name];
    check(rows.length === zh.length && sameSet(rows.map(r => r.doc_id), ids), "incomplete " + name);
  }
  check(tables.semantic_ner.length && tables.semantic_keywords.length, "empty Chinese extraction");
  checkEntityOffsets(tables.semantic_ner, zh);
  for (const row of tables.semantic_sentiment) probability([row.positive_score, row.negative_score], "sentiment");
  for (const row of tables.semantic_stance) probability([row.entailment, row.neutral, row.contradiction], "stance");
  for (const row of tables.semantic_zero_shot) {
    const pairs = JSON.parse(row.label_scores);
    check(pairs.length === plan.labels.length && sameSet(pairs.map(([label]) => label), plan.labels) &&
      pairs.every(([, score]) => Number.isFinite(score)) &&
      pairs.reduce((best, next) => best[1] >= next[1] ? best : next)[0] === row.label, "NLI labels");
  }
  const ranked = tables.semantic_rerank;
  check(ranked.length === 5 && sameSet(ranked.map(r => r.doc_id), tables.semantic_search.map(r => r.doc_id)), "rerank candidates");
  check(ranked.every((row, i) => Number.isFinite(row.rerank_logit) &&
    (i === 0 || ranked[i - 1].rerank_logit >= row.rerank_logit)), "rerank ordering");
  const methods = details.analysis;
  check(methods.neighbors.method === "hnsw" && methods.projection.method === "umap", "HNSW/UMAP");
  check(methods.search.method === "bm25_rrf", "hybrid retrieval");
  const pairs = zh.slice(0, 2);
  app.run("m3_sentences", pairs, {embedding: {model: "bge-m3", unit: "sentence"}}, {stdio: true});
  app.run("paragraphs", pairs, {embedding: {model: INT8, unit: "paragraph", source: "title_body"}});
  app.run("terms", pairs, {embedding: {model: BGE, source: "terms"}});
  if (app.args.accelerated) {
    const reference = tables.semantic_embedding.slice(0, 2);
    for (const backend of ["ort", "directml"]) {
      const run = app.run(backend, pairs, {embedding: {model: BGE}, backend}, {cache: "accelerated"});
      check(app.runs[backend].batches.cache_hits === 0, "cross-backend cache reuse");
      const rows = run.tables.semantic_embedding;
      check(rows.length === reference.length, "accelerated embedding count");
      const cosines = rows.map((row, i) => {
        check(row.doc_id === reference[i].doc_id, "accelerated embedding order");
        return cosine(JSON.parse(row.vector), JSON.parse(reference[i].vector));
      });
      const minimum = Math.min(...cosines);
      check(minimum > 0.9999, backend + " CPU/GPU disagreement");
      app.runs[backend].min_cosine_rten = Number(minimum.toFixed(7));
    }
  }
}

function fixtureSuite(app) {
  // Hand-written known answers are deliberately reported separately from corpus metrics.
  const texts = {
    positive: "服务热情，房间宽敞明亮，干净舒适，非常满意！",
    negative: "房间非常脏，服务太差，糟糕的体验，下次不会再来了。",
    agree: "一只猫坐在沙发上。", disagree: "没有任何一只猫在沙发上。", unknown: "天气晴朗。",
    sports: "本场足球比赛中，中国队以三比零战胜对手，夺得冠军。",
    cooking: "将西红柿切块，与打好的鸡蛋一起下锅翻炒，最后撒上葱花。",
    unicode: "背景数据记录。".repeat(56) + "🚆 李明从北京出发，到达上海。",
    duo: "上海的 Apple 公司和微软公司达成协议。", short_negation: "沙发上没有猫。"
  };
  const plan = {
    embedding: {model: BGE}, ner: true, sentiment: true, stance: texts.agree, labels: ["足球比赛", "美食烹饪"]
  };
  const docs = Object.entries(texts).map(([doc_id, raw_text]) => ({doc_id, raw_text}));
  const {tables} = app.run("synthetic_contracts", docs, plan);
  for (const [field, expected] of [
    ["sentiment", {positive: "正向", negative: "负向"}],
    ["stance", {agree: "支持", disagree: "反对", unknown: "未表明"}],
    ["label", {sports: "足球比赛", cooking: "美食烹饪"}]
  ]) {
    const rows = tables[field === "label" ? "semantic_zero_shot" : "semantic_" + field];
    for (const row of rows) if (Object.hasOwn(expected, row.doc_id)) check(row[field] === expected[row.doc_id], field + " class order");
    check(sameSet(rows.map(r => r.doc_id), Object.keys(texts)), "missing predictions");
  }
  checkEntityOffsets(tables.semantic_ner, docs);
  for (const [id, entity, type] of [["unicode", "李明", "PER"], ["unicode", "上海", "LOC"], ["duo", "Apple 公司", "ORG"]]) {
    const start = Buffer.from(texts[id]).indexOf(Buffer.from(entity));
    check(tables.semantic_ner.some(row => row.doc_id === id && row.entity === entity && row.entity_type === type &&
      row.start_byte === start && row.end_byte === start + Buffer.byteLength(entity)), "NER UTF-8 offsets or class");
  }
  // Retain this counterexample without hard-coding an incorrect expected answer.
  const negation = tables.semantic_stance.find(row => row.doc_id === "short_negation");
  app.runs.synthetic_contracts.short_negation_correct = negation.stance === "反对";
}

function researchSuite(app, docs) {
  const plan = {
    embedding: {model: E5, window_chars: 448},
    analysis: {
      neighbors: true, duplicates: true, clusters: true, projection: "pca", topics: true,
      search: true, hybrid: true, index: "exact", top_k: 10
    },
    query: "lithium battery materials", research: {}
  };
  const options = {cache: "multilingual"};
  const {tables, details} = app.run("e5", docs, plan, options);
  check(RESEARCH.every(key => Object.hasOwn(tables, key)), "research tables");
  for (const key of ["drift", "novelty", "transfer", "disciplines", "institutions", "routes"]) {
    check(tables["research_" + key].length, "missing research rows: " + key);
  }
  const counts = sourceCounts(docs), metrics = details.research;
  check(metrics.papers === counts.paper && metrics.patents === counts.patent, "paper/patent mapping");
  check(details.analysis.projection.method === "pca" && details.analysis.neighbors.method === "exact", "PCA or exact neighbors");
  for (const row of tables.research_novelty) {
    if (row.matched_year !== null) check(row.matched_year < row.year, "future novelty match");
  }
  for (const row of tables.research_drift) {
    check(row.source_year < row.target_year && Number.isFinite(row.drift), "drift direction");
  }
  const warm = app.run("e5_warm", docs, plan, options).tables;
  check(isDeepStrictEqual(warm, tables), "cached E5 analysis changed");
  const hits = app.runs.e5_warm.batches;
  check(hits.cache_hits > 0 && app.runs.e5.batches.inferred === hits.cache_hits && !hits.inferred, "E5 warm cache");
  // Preserve length/sort order and leave the original corpus on disk unchanged.
  const edited = docs.slice();
  const original = docs[0].raw_text;
  check(/[a-z]/i.test(original), "first scholarly document must contain an ASCII letter");
  edited[0] = {...docs[0], raw_text: original.replace(/[a-z]/i, c => c.toLowerCase() === "x" ? "q" : "x")};
  const updated = app.run("e5_one_edit", edited, plan, options).tables;
  check(updated.semantic_embedding[0].vector !== tables.semantic_embedding[0].vector, "stale E5 row");
  const audit = app.runs.e5_one_edit.batches;
  check(audit.cache_hits > 0 && audit.inferred > 0 && audit.inferred <= 16, "unexpected E5 batch invalidation");
}

function diskAndExampleSuite(app) {
  const input = canonical({
    documents: Array.from({length: 640}, (_, i) => ({doc_id: String(i), raw_text: `研究编号 ${i} 城市交通`})),
    options: {semantic: {embedding: {model: INT8, export_vectors: true}}}
  });
  const folder = path.join(app.home, "tiny-cache"), database = path.join(folder, "textflow-vectors-v1.sqlite");
  const flags = ["--threads", String(app.args.threads), "--vector-cache", folder];
  const [first, warm, disabled] = [1, 1, 0].map(cacheMiB => {
    const report = parseJSON(app.call(flags, {input, cacheMiB}));
    const detail = report.operations.semantic_embedding.details;
    check(detail.cache_warning, "missing storage warning");
    check(fs.statSync(database).size <= 1024 ** 2, "vector cache grew beyond its limit");
    return {rows: report.tables.semantic_embedding, hits: detail.batches[0].cache_hits};
  });
  check(first.rows.length === 640 && isDeepStrictEqual(first.rows, warm.rows) && isDeepStrictEqual(first.rows, disabled.rows),
    "cache limits changed embedding results");
  check(first.hits === 0 && disabled.hits === 0 && warm.hits > 0 && warm.hits < 640, "partial cache reuse");
  app.runs.bounded_cache = {
    documents: first.rows.length, database_bytes: fs.statSync(database).size, partial_hits: warm.hits, identical_to_disabled: true
  };
  // Keep the known duplicate and paper/patent contracts in development data.
  // Do not inject duplicates or invented disciplines into the shipped articles.
  const file = path.join(root, "fixtures", "semantic-query.json");
  const sample = parseJSON(app.call(["--input", file, "--threads", String(app.args.threads)]));
  check(sample.document_count === 12, "example count");
  const ids = sample.tables.semantic_search.slice(0, 2).map(row => row.doc_id);
  check(sameSet(ids, ["A1", "A2"]), "example retrieval top two");
  const pairs = sample.tables.semantic_duplicates;
  check(pairs.length === 1 && sameSet([pairs[0].source_doc_id, pairs[0].target_doc_id], ["C3", "C4"]), "example duplicate pair");
  check(RESEARCH.every(key => sample.tables[key]?.length), "missing research output in example");
  app.runs.semantic_fixture = {documents: 12, example_sha256: fileDigest(file), first_results: ids, duplicate_pairs: 1, research_tables: RESEARCH.length};

  const bundled = path.join(path.dirname(app.args.exe), "example-semantic.json");
  if (!fs.existsSync(bundled)) return; // A bare developer build has no examples.
  const result = parseJSON(app.call(["--input", bundled, "--threads", String(app.args.threads)]));
  const rows = result.tables.semantic_search;
  const top = rows.slice(0, 2).map(row => row.doc_id);
  const term = result.tables.frequency_table.find(row => row.term === "退货");
  check(result.document_count === 63 && result.operations.semantic_embedding.details.embedding.model === INT8,
    "bundled article count or model");
  check(rows.length === 5 && sameSet(top, ["A24", "A25"]) && rows.some(row => row.doc_id === "A54")
    && rows.every(row => row.query === "哪些条文提到七日内退货？" && row.search_method === "bm25_rrf"),
    "bundled article retrieval");
  check(term?.tf === 13 && term.df === 6, "bundled article counts");
  app.runs.example = {documents: result.document_count, example_sha256: fileDigest(bundled), first_results: top,
    term_count: term.tf, article_count: term.df};
}

export function verify(args) {
  check(!fs.existsSync(args.report), "choose a new report path");
  check(fs.statSync(args.modelDir).isDirectory(), "pass a provisioned model directory");
  const {documents: docs} = load(args.corpus);
  check(Array.isArray(docs) && docs.length >= 32 && docs.every(d => d.doc_id && typeof d.raw_text === "string") &&
    new Set(docs.map(d => d.doc_id)).size === docs.length, "use a scholarly query with 32+ unique documents");
  const worker = path.join(path.dirname(args.exe), "textflow-infer" + path.extname(args.exe));
  return withScratch(args.scratch, "semantic-", home => {
    const app = new Release(args, home);
    const metrics = {
      schema: 1, threads: args.threads, compute_sha256: fileDigest(args.exe), infer_sha256: fileDigest(worker),
      corpus: {rows: docs.length, sha256: fileDigest(args.corpus), sources: sourceCounts(docs)},
      models: app.models(), offline_import_verify_remove: true
    };
    cacheSuite(app, docs);
    chineseSuite(app, docs);
    fixtureSuite(app);
    researchSuite(app, docs);
    diskAndExampleSuite(app);
    check(sameSet(app.used, MODELS), "unexpected model coverage");
    check(metrics.compute_sha256 === fileDigest(args.exe) && metrics.infer_sha256 === fileDigest(worker) &&
      metrics.corpus.sha256 === fileDigest(args.corpus), "build or corpus changed during test");
    return {...metrics, runs: app.runs};
  });
}

function main() {
  const paths = ["exe", "model-dir", "corpus", "scratch", "report"];
  const {values} = parseArgs({options: {
    ...Object.fromEntries(paths.map(k => [k, {type: "string"}])),
    threads: {type: "string", default: "6"}, accelerated: {type: "boolean"}, help: {type: "boolean", short: "h"}
  }});
  if (values.help) return console.log(usage);
  check(paths.every(key => values[key]), usage);
  const threads = Number(values.threads);
  check(/^\d+$/.test(values.threads) && Number.isSafeInteger(threads) && threads > 0, "expected a positive --threads integer");
  const [exe, modelDir, corpus, scratch, report] = paths.map(key => path.resolve(values[key]));
  const metrics = verify({exe, modelDir, corpus, scratch, report, threads, accelerated: values.accelerated});
  saveReport(report, metrics);
  console.log(`Passed ${Object.keys(metrics.runs).length} scenarios across ${MODELS.length} models. Metrics saved to ${report}`);
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
