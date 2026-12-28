// Parameter acceptance on a bounded sample of a local Compute query.
// Only aggregate counts, timings, numeric settings and hashes leave scratch.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { canonical, check, digest, fileDigest, load, parseJSON, run, sameFile, saveReport, withScratch } from "./verify/acceptance.mjs";
import { BGE, verifyEmbeddings } from "./verify/semantic-runner.mjs";
import { checkEntityOffsets } from "./verify-semantic-release.mjs";
import { classificationFilters, cutoff, graphOracle, same, searchRows, verifyClassification, verifyClusters } from "./verify/node-semantic.mjs";

const usage = `bun scripts/verify-node-semantic.mjs --exe <textflow-compute> --model-dir <provisioned models>
  --corpus <query.json> --scratch <dir> --report <new.json> [--threads 4]
Use diverse texts including Chinese documents with named entities. No models are installed.`;
const models = [BGE, "mmarco-reranker", "chinese-sentiment-bert", "chinese-ner", "minilm-xnli"];

function sample(documents) {
  check(Array.isArray(documents), "expected a Compute query with documents");
  const zh = [], other = [], seen = new Set();
  for (const {raw_text, title} of documents) {
    if (typeof raw_text !== "string" || !raw_text.trim() || seen.has(raw_text)) continue;
    const target = /\p{Script=Han}/u.test(raw_text) ? zh : other;
    if (target.length === 16) continue;
    seen.add(raw_text);
    target.push({doc_id: "d" + seen.size, raw_text, title: typeof title === "string" ? title : ""});
    if (seen.size === 32) break;
  }
  check(zh.length >= 3 && seen.size >= 8, "need 8 distinct sample texts including at least 3 with Han characters");
  const query = Array.from(zh[0].title.trim() || zh[0].raw_text.trim()).slice(0, 40).join("");
  return {zh, query, docs: [...zh, ...other, {...zh[0], doc_id: "control"}]};
}

function retrieval(execute, {docs, query}) {
  const base = {neighbors: true, duplicates: true, search: true, hybrid: true, index: "exact",
    clusters: true, cluster_k: 4, projection: "umap", topics: true, min_topic_size: 2,
    top_k: docs.length, min_similarity: -1, duplicate_threshold: -1};
  const analyze = (name, analysis, extra) => execute(name, docs, {embedding: {model: BGE}, query, analysis, ...extra});
  const before = analyze("full", base);
  const defaults = analyze("defaults", {...base, cluster_iterations: 48, projection_iterations: 0, topic_terms: 0,
    neighbor_limit: 0, duplicate_limit: 0, search_limit: 0, search_min_similarity: -1}, {rerank_limit: 0});
  same(before.hashes, defaults.hashes, "omitted and explicit defaults");
  check(defaults.cacheHits > 0, "missing warm vector cache hits");
  const {semantic_neighbors: pairs, semantic_search: hits, semantic_embedding: embedding} = before.tables;
  const graph = graphOracle(embedding, pairs);
  graph.verify(before.tables.semantic_duplicates, docs.length, -1);
  check(hits.length === docs.length && new Set(hits.map(r => r.doc_id)).size === docs.length, "incomplete search");
  const threshold = k => cutoff(pairs.filter(r => Math.min(r.source_rank, r.target_rank) <= k)
    .map(r => r.similarity), "top-" + k + " pairs");
  const controls = {neighbor_limit: 1, min_similarity: threshold(1), duplicate_limit: 3, duplicate_threshold: threshold(3),
    search_limit: 5, search_min_similarity: cutoff(hits.slice(0, 8).map(r => r.similarity), "search"),
    cluster_iterations: 1, projection_iterations: 12, topic_terms: 2};
  const plan = {...base, ...controls};
  const narrowed = analyze("narrowed", plan, {rerank: true});
  const {tables, details: {analysis}} = narrowed;
  graph.verify(tables.semantic_neighbors, controls.neighbor_limit, controls.min_similarity);
  graph.verify(tables.semantic_duplicates, controls.duplicate_limit, controls.duplicate_threshold);
  same(tables.semantic_search, searchRows(hits, controls.search_limit, controls.search_min_similarity), "filtered search");
  const ranked = tables.semantic_rerank;
  check(ranked.length > 2 && ranked.length === tables.semantic_search.length &&
    new Set(ranked.map(r => r.doc_id)).size === ranked.length && ranked.every((r, i) =>
      r.rank === i + 1 && r.doc_id === tables.semantic_search[r.first_rank - 1]?.doc_id &&
      Number.isFinite(r.rerank_logit) && (!i || r.rerank_logit <= ranked[i - 1].rerank_logit)), "rerank order or candidates");
  // Keep the candidate pool fixed. Changing it can change dynamically quantized scores.
  const capped = analyze("capped", plan, {rerank: true, rerank_limit: 2});
  same(capped.tables, {...tables, semantic_rerank: ranked.slice(0, 2)}, "rerank cap after scoring");
  same(capped.details.analysis.rerank, {candidates: ranked.length, limit: 2, retained: 2}, "rerank audit");
  const repeat = analyze("repeat", plan, {rerank: true, rerank_limit: 2});
  same(capped.hashes, repeat.hashes, "repeated request");
  check(capped.hashes.input !== narrowed.hashes.input, "changed cap did not change the input fingerprint");

  const full = before.details.analysis;
  check(full.clusters.iterations > 1 && analysis.clusters.iterations === 1, "cluster iteration limit not exercised");
  verifyClusters(before.tables);
  verifyClusters(tables);
  check(analysis.projection.epochs === controls.projection_iterations && full.projection.epochs !== analysis.projection.epochs &&
    tables.semantic_projection.some((r, i) => r.x !== before.tables.semantic_projection[i].x ||
      r.y !== before.tables.semantic_projection[i].y), "UMAP iteration limit not exercised");
  const omitLabel = ({label, ...row}) => row;
  const terms = before.tables.semantic_topic_terms.filter(r => r.rank <= controls.topic_terms);
  check(terms.length > 0 && terms.length < before.tables.semantic_topic_terms.length, "need topics with more than two terms");
  same(tables.semantic_topic_terms.map(omitLabel), terms.map(omitLabel), "retained topic terms");
  same(tables.semantic_topics.map(omitLabel), before.tables.semantic_topics.map(omitLabel), "topic memberships");

  const bounded = analyze("upstream_limit", {neighbors: true, duplicates: true, index: "exact", search: true, hybrid: true,
    top_k: 2, neighbor_limit: 5, duplicate_limit: 6, search_limit: 7, min_similarity: -1, duplicate_threshold: 1});
  graph.verify(bounded.tables.semantic_neighbors, 2, -1);
  graph.verify(bounded.tables.semantic_duplicates, 2, 1);
  same(bounded.tables.semantic_search, hits.slice(0, 2), "upstream search limit");
  check(bounded.details.analysis.neighbors.k === 2 && bounded.tables.semantic_duplicates.some(r =>
    r.source_doc_id === docs[0].doc_id && r.target_doc_id === "control"), "effective graph width or duplicate control");
  const changed = tables.semantic_clusters.filter((r, i) => r.cluster_id !== before.tables.semantic_clusters[i].cluster_id);
  return {controls, max_cosine_error: graph.maxError, cluster_iterations: [full.clusters.iterations, analysis.clusters.iterations],
    changed_cluster_labels: changed.length, cluster_converged: [full.clusters.converged, analysis.clusters.converged],
    projection_epochs: [full.projection.epochs, analysis.projection.epochs], rerank_limit: 2};
}

function classification(execute, {zh, query}) {
  const plan = {sentiment: true, ner: true, labels: ["科技", "经济", "体育"], stance: query};
  const before = execute("classify", zh, plan).tables;
  for (const key of ["semantic_sentiment", "semantic_stance", "semantic_zero_shot"]) {
    same(before[key].map(r => r.doc_id), zh.map(d => d.doc_id), key + " coverage");
  }
  checkEntityOffsets(before.semantic_ner, zh);
  const filters = classificationFilters(before);
  return verifyClassification(before, execute("filtered", zh, {...plan, ...filters}), filters);
}

export function verify(args) {
  check(!fs.existsSync(args.report), "choose a new report path");
  check(fs.statSync(args.modelDir, {throwIfNoEntry: false})?.isDirectory(), "pass a provisioned model directory");
  const worker = path.join(path.dirname(args.exe), "textflow-infer" + path.extname(args.exe));
  const fingerprints = () => ({compute: fileDigest(args.exe), infer: fileDigest(worker), corpus: fileDigest(args.corpus)});
  const files = fingerprints(), data = sample(load(args.corpus).documents);
  return withScratch(args.scratch, "node-semantic-", home => {
    const env = {TEXTFLOW_MODEL_DIR: args.modelDir};
    const inventory = parseJSON(run(home, args.exe, ["--models"], {env}));
    check(sameFile(inventory.directory, args.modelDir), "unexpected model directory");
    const catalog = new Map(inventory.models.map(m => [m.id, m]));
    const versions = Object.fromEntries(models.map(id => {
      const entry = catalog.get(id);
      check(entry?.state === "ready" && entry.model_sha256, "provision model before testing: " + id);
      return [id, entry.model_sha256];
    }));
    const runs = {};
    function execute(name, documents, plan) {
      const input = canonical({documents, options: {semantic: {backend: "rten", batch_size: 8, ...plan}}});
      const flags = ["--threads", String(args.threads)];
      if (plan.embedding) flags.push("--vector-cache", path.join(home, "vectors"));
      const start = performance.now();
      const bytes = run(home, args.exe, flags, {env, input});
      const wall_ms = Math.round(performance.now() - start);
      const report = parseJSON(bytes);
      const tables = Object.fromEntries(Object.entries(report.tables).filter(([k]) => k.startsWith("semantic_")));
      const details = (report.operations.semantic_embedding ?? report.operations.semantic_sentiment).details;
      check(report.document_count === documents.length && details.backend === "rten" &&
        details.threads === report.parallelism && details.threads >= 1 && details.threads <= args.threads, "execution settings");
      if (plan.embedding) verifyEmbeddings(tables.semantic_embedding, BGE, catalog.get(BGE).dimensions, documents);
      let cacheHits = 0;
      for (const batch of details.batches) {
        check(batch.model_sha256 && batch.model_sha256 === versions[batch.model] &&
          batch.model_sha256 === report.options.semantic.model_versions[batch.model], "model binding changed");
        cacheHits += batch.cache_hits;
      }
      const hashes = {input: report.input_sha256, tables: digest(canonical(tables))};
      check(/^[a-f0-9]{64}$/.test(hashes.input), "missing input fingerprint");
      runs[name] = {hashes, wall_ms, compute_ms: Math.round(report.duration_ms), threads: details.threads,
        cache_hits: cacheHits, rows: Object.fromEntries(Object.entries(tables).map(([key, rows]) => [key, rows.length]))};
      return {tables, details, hashes, cacheHits};
    }
    const search = retrieval(execute, data), classifiers = classification(execute, data);
    same(fingerprints(), files, "build or corpus during acceptance");
    return {schema: 1, files, models: versions, backend: "rten", batch_size: 8, threads: args.threads,
      sample: {distinct: data.docs.length - 1, chinese: data.zh.length, duplicate_controls: 1}, search, classifiers, runs};
  });
}

function main() {
  const paths = ["exe", "model-dir", "corpus", "scratch", "report"];
  const {values} = parseArgs({options: {
    ...Object.fromEntries(paths.map(k => [k, {type: "string"}])),
    threads: {type: "string", default: "4"}, help: {type: "boolean", short: "h"}
  }});
  if (values.help) return console.log(usage);
  check(paths.every(k => values[k]), usage);
  const threads = Number(values.threads);
  check(/^\d+$/.test(values.threads) && Number.isSafeInteger(threads) && threads > 0, "expected positive --threads");
  const [exe, modelDir, corpus, scratch, report] = paths.map(k => path.resolve(values[k]));
  const result = verify({exe, modelDir, corpus, scratch, report, threads});
  saveReport(report, result);
  console.log(`Passed ${Object.keys(result.runs).length} semantic node checks. Report saved to ${report}`);
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
