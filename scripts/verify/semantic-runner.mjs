import fs from "node:fs";
import path from "node:path";
import { canonical, check, digest, load, parseJSON, run, sameFile, sameSet, utf8 } from "./acceptance.mjs";
import { validateExports } from "./semantic-exports.mjs";

export const BGE = "bge-small-zh-v1.5", E5 = "multilingual-e5-small", INT8 = BGE + "-int8";
const PACK = "ort-directml-x64";
export const MODELS = [BGE, INT8, E5, "bge-m3", "chinese-ner", "chinese-sentiment-bert", "mmarco-reranker", "minilm-xnli"];
export const OPERATIONS = [
  "embedding", "neighbors", "duplicates", "search", "rerank", "clusters", "projection", "topics", "keywords",
  "research", "sentiment", "ner", "zero_shot", "stance"
].map(name => "semantic_" + name);
export const RESEARCH = [
  "novelty", "transfer", "convergence", "disciplines", "institutions", "routes", "emerging", "gaps", "drift"
].map(name => "research_" + name);

function norm(vector) {
  check(Array.isArray(vector) && vector.every(Number.isFinite), "non-finite vector component");
  const length = Math.hypot(...vector);
  check(Number.isFinite(length), "non-finite vector norm");
  check(length > 0, "zero vector");
  return length;
}

export function cosine(left, right) {
  check(left.length === right.length, "cosine dimensions");
  const a = norm(left), b = norm(right);
  // Normalize before multiplying, even for nearly unit length f32 vectors.
  const score = left.reduce((dot, value, i) => dot + (value / a) * (right[i] / b), 0);
  check(Number.isFinite(score), "non-finite cosine");
  return Math.min(1, Math.max(-1, score));
}

export function verifyEmbeddings(rows, model, dimensions, docs) {
  check(sameSet(rows.map(row => row.doc_id), docs.map(doc => doc.doc_id)), "unmatched embeddings");
  for (const row of rows) {
    const vector = JSON.parse(row.vector);
    check(row.model === model && row.dimensions === dimensions && vector.length === dimensions, "embedding dimensions");
    check(Math.abs(norm(vector) - 1) < 1e-5, "non-unit vector");
  }
}

export class Release {
  catalog = new Map();
  runs = {};
  used = new Set();

  constructor(args, home) {
    this.args = args;
    this.home = home;
  }

  call(flags, {input, fail, store, cacheMiB} = {}) {
    const env = {TEXTFLOW_MODEL_DIR: store ?? this.args.modelDir};
    if (cacheMiB !== undefined) env.TEXTFLOW_VECTOR_CACHE_MIB = String(cacheMiB);
    return run(this.home, this.args.exe, flags, {input, fail, env});
  }

  models() {
    const inventory = parseJSON(this.call(["--models"]));
    check(sameFile(inventory.directory, this.args.modelDir), "model directory override ignored");
    this.catalog = new Map(inventory.models.map(item => [item.id, item]));
    const checked = {};
    for (const model of [...MODELS, ...(this.args.accelerated ? [PACK] : [])].sort()) {
      const item = this.catalog.get(model);
      check(item?.state === "ready", `install and verify ${model} before running this check`);
      const verified = parseJSON(this.call(["--model-verify", model]));
      check(verified.status.state === "ready" && verified.status.bytes === item.bytes &&
        verified.model_sha256 === item.model_sha256, "model verification failed: " + model);
      const {bytes, precision, revision, model_sha256, bundled} = item;
      checked[model] = {bytes, precision, revision, model_sha256, bundled};
    }
    check(checked["minilm-xnli"].precision === "fp32", "need the FP32 NLI model");
    this.call(["--model-verify", "not-a-textflow-model"], {fail: true});

    // A disposable empty store must be active before any import or removal.
    const store = path.join(this.home, "offline");
    fs.mkdirSync(store);
    const listing = parseJSON(this.call(["--models"], {store}));
    check(sameFile(listing.directory, store) && !sameFile(store, this.args.modelDir), "offline isolation failed");
    const key = "chinese-ner", source = this.catalog.get(key).path ?? path.join(this.args.modelDir, key);
    const bundled = listing.models.find(item => item.id === key)?.bundled === true;
    const checkFallback = () => {
      const output = this.call(["--model-verify", key], {store, fail: !bundled});
      if (bundled) {
        const {status} = parseJSON(output);
        check(status.bundled && status.state === "ready" &&
          sameFile(status.path, path.join(path.dirname(this.args.exe), "bundled-models", key)), "lost packaged model");
      }
    };
    checkFallback();
    this.call(["--embed", BGE], {store, fail: !listing.models.find(item => item.id === BGE)?.bundled,
      input: canonical({documents: [{doc_id: "demo", raw_text: "地铁通勤"}]})});
    check(!fs.existsSync(path.join(store, BGE)), "opening a request installed a model");
    this.call(["--model-import", key, source], {store});
    const test = parseJSON(this.call(["--model-verify", key], {store}));
    check(test.status.state === "ready" && !test.status.bundled && sameFile(test.status.path, path.join(store, key)) &&
      !sameFile(test.status.path, source) && !fs.lstatSync(path.join(store, key)).isSymbolicLink(), "unsafe model import");
    this.call(["--model-remove", key], {store});
    check(!fs.existsSync(path.join(store, key)), "user model was not removed");
    checkFallback();
    this.call(["--model-verify", key]);
    return checked;
  }

  stdio(query, command) {
    const frame = (id, semantic) => ({id, query: {options: {semantic}, documents: query.documents}});
    const frames = [
      frame(0, {embedding: {model: "unknown"}}),
      frame("stale", {embedding: {model: BGE}, model_versions: {[BGE]: "0".repeat(64)}}),
      {id: 1, query}
    ];
    const input = frames.map(item => canonical(item) + "\n").join("");
    const lines = utf8(this.call(["--stdio", ...command], {input})).trimEnd().split(/\r?\n/);
    check(lines.length === 3, "wrong number of stdio replies");
    const [first, stale, second] = lines.map(parseJSON);
    check(first.error && first.id === 0 && second.id === 1 && second.result, "stdio error recovery");
    check(stale.error && stale.id === "stale", "model fingerprint mismatch accepted");
    return second.result;
  }

  run(name, docs, plan, {flags = [], cache, reports, stdio} = {}) {
    console.log(`Checking ${name} (${docs.length} documents)`);
    const query = {documents: docs};
    if (plan) query.options = {semantic: plan};
    const request = path.join(this.home, name + ".json");
    fs.writeFileSync(request, canonical(query), {flag: "wx"});
    const command = ["--threads", String(this.args.threads)];
    if (cache) command.push("--vector-cache", path.join(this.home, cache));
    const start = performance.now();
    let result;
    if (stdio) result = this.stdio(query, command);
    else {
      command.push("--input", request, ...flags);
      if (reports) {
        const folder = path.join(this.home, name);
        const summary = parseJSON(this.call([...command, "--export", folder, "--reports"]));
        check(summary.document_count === docs.length, "--export count");
        result = load(path.join(folder, "report.json"));
      } else {
        const out = path.join(this.home, name + ".out.json");
        this.call([...command, "--output", out]);
        result = load(out);
      }
    }
    const elapsed = performance.now() - start;
    check(result.document_count === docs.length, "document count");
    if (reports) check(OPERATIONS.every(key => result.operations[key]), "incomplete semantic audit");
    const details = result.operations.semantic_embedding.details, opts = result.options.semantic;
    check(details.backend === opts.backend && opts.backend === (plan?.backend ?? "rten"), "backend");
    check(Number.isInteger(details.threads) && details.threads >= 1 && details.threads <= this.args.threads, "semantic thread budget");
    check(result.parallelism === details.threads, "report does not reflect model thread budget");
    if (cache) check(details.vector_cache_limit_bytes > 0 && details.vector_cache_limit_bytes <= 1024 ** 3, "missing vector cache budget");
    const models = opts.model_versions;
    for (const [model, fingerprint] of Object.entries(models)) {
      check(fingerprint === this.catalog.get(model)?.model_sha256, "bound model changed");
    }
    const totals = {inputs: 0, inferred: 0, repeated: 0, cache_hits: 0, truncated: 0};
    const engines = new Set();
    for (const batch of details.batches) {
      check(batch.model_sha256 && batch.model_sha256 === models[batch.model], "worker uses unexpected weights");
      check(batch.inputs === batch.cache_hits + batch.inferred + batch.repeated + batch.truncated, "batch accounting");
      if (batch.inferred) {
        check(batch.engine.split("/")[0] === opts.backend, "wrong inference engine");
        this.used.add(batch.model);
        engines.add(batch.engine);
      }
      for (const key of Object.keys(totals)) {
        check(Number.isInteger(batch[key]) && batch[key] >= 0, "invalid batch counter");
        totals[key] += batch[key];
      }
    }
    const entries = Object.entries(result.tables).filter(([key]) => /^(research|semantic)_/.test(key));
    const tables = Object.fromEntries(entries);
    this.runs[name] = {
      documents: docs.length, threads: details.threads, engine_version: result.version,
      wall_seconds: Math.round(elapsed) / 1000, compute_ms: Math.round(result.duration_ms * 100) / 100,
      backend: opts.backend, engines: [...engines].sort(), models: Object.keys(models).sort(), batches: totals,
      rows: Object.fromEntries(entries.map(([key, rows]) => [key, rows.length])),
      tables_sha256: digest(canonical(tables))
    };
    const model = opts.embedding.model;
    if (reports) this.runs[name].exports = validateExports(path.join(this.home, name), tables, model);
    verifyEmbeddings(tables.semantic_embedding, model, this.catalog.get(model).dimensions, docs);
    return {tables, details};
  }
}
