// One row per benchmark run. Only enum values, digests and checked numbers
// leave the report. Never copy paths, host strings, input rows or extra keys.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { check, load, root } from "./verify/acceptance.mjs";
import { median } from "./verify/keyword-metrics.mjs";

const lexical = ["tfidf", "yake", "rake", "textrank", "positionrank", "topicrank",
  "multipartiterank", "c_value", "nc_value"];
const similarity = ["cosine", "jaccard", "dice"];
const semantic = /^(keybert|embedrank)_(cold|warm|control|mmr|mmr50|mmr85)$/;
const lambdas = {control: 1, mmr: 0.7, mmr50: 0.5, mmr85: 0.85};
const models = load(path.join(root, "crates/textflow-models/src/catalog.json"))
  .filter(m => m.task === "embedding");
const metrics = ["f1", "precision", "recall", "presentF1", "hitRate", "meanReturned",
  "lexicalOverlap", "meanMaxCosine"];
const columns = [
  "corpus", "language", "method", "run", "model", "cache", "lambda",
  "minLength", "candidates", "threads", "lexicalRepeats", "docs", "tokenCount",
  "labels", "presentLabels", "eligible", "coverage", "pairs",
  ...[5, 10].flatMap(k => metrics.map(name => name + "At" + k)),
  "pairedBaseline", "deltaF1At10", "normal95Low", "normal95High", "improved", "worsened",
  "singleEngineMedianMs", "singleWallMedianMs", "multiEngineMedianMs", "multiWallMedianMs",
  "engineMs", "wallMs", "singlePeakKiB", "peakKiB", "inferred", "hits", "uniqueCandidates",
  "comparisons", "gapCount", "partialUnits", "unmatchedTokens",
  "engine", "precision", "revision", "modelSha256", "sourceSha256", "exeSha256", "tableSha256",
];

function entries(obj) {
  check(obj && typeof obj === "object" && !Array.isArray(obj) && Object.keys(obj).length,
    "expected a nonempty report section");
  return Object.entries(obj);
}

function number(value, min = 0, max = 1) {
  check(Number.isFinite(value) && value >= min && value <= max, "invalid benchmark value");
  return value;
}

function integer(value, min = 0, max = Number.MAX_SAFE_INTEGER) {
  check(Number.isSafeInteger(value), "expected benchmark count");
  return number(value, min, max);
}

function sha(value) {
  check(typeof value === "string" && /^[a-f0-9]{64}$/.test(value), "invalid SHA-256");
  return value;
}

function quality(row, run, runs) {
  for (const k of [5, 10]) {
    const m = run["at" + k];
    check(m?.docs === row.docs, "inconsistent document count");
    for (const name of metrics) {
      if (name !== "f1" && m[name] == null) continue;
      const cosine = name === "meanMaxCosine";
      row[name + "At" + k] = number(m[name], cosine ? -1.00001 : 0,
        cosine ? 1.00001 : name === "meanReturned" ? k : 1);
    }
  }
  row.eligible = integer(run.at10.eligible, 0, row.docs);
  row.coverage = number(run.at10.coverage);
  const paired = run.pairedAt10;
  const baseline = row.model ? row.method + "_cold" : "tfidf";
  if (row.run === baseline) {
    check(paired == null, "unexpected comparison on paired baseline");
    return;
  }
  // Resolve within the same report and corpus. A different model, language
  // or candidate pool may have a run with exactly the same name.
  const reference = runs[baseline]?.at10;
  check(paired != null && reference?.docs === row.docs && reference.eligible === row.eligible,
    "missing or mismatched paired baseline");
  row.pairedBaseline = baseline;
  row.deltaF1At10 = number(paired.delta, -1, 1);
  // The report averages per-document deltas before rounding, whereas the
  // CSV stores two separate macro averages. Allow for summation error.
  check(Math.abs(row.f1At10 - number(reference.f1) - row.deltaF1At10) <= 1e-12,
    "F1 delta does not match paired baseline");
  if (paired.normal95 != null) {
    check(Array.isArray(paired.normal95) && paired.normal95.length === 2, "invalid interval");
    row.normal95Low = number(paired.normal95[0], -Infinity, paired.delta);
    row.normal95High = number(paired.normal95[1], paired.delta, Infinity);
  }
  row.improved = integer(paired.improved, 0, row.docs);
  row.worsened = integer(paired.worsened, 0, row.docs - row.improved);
}

function timings(row, run) {
  for (const [prefix, trials] of [["single", run.singles], ["multi", run.trials]]) {
    check(Array.isArray(trials) && trials.length === row.lexicalRepeats, "inconsistent timing samples");
    for (const field of ["engineMs", "wallMs"]) {
      const name = prefix + (field === "engineMs" ? "EngineMedianMs" : "WallMedianMs");
      row[name] = median(trials.map(t => number(t[field], 0, Number.MAX_SAFE_INTEGER)));
    }
    const peaks = trials.flatMap(t => t.computePeakKiB == null ? [] : [integer(t.computePeakKiB)]);
    if (peaks.length) row[prefix === "single" ? "singlePeakKiB" : "peakKiB"] = Math.max(...peaks);
  }
}

function embedding(row, run, model, [, method, variant]) {
  check(models.some(m => m.id === model?.model && m.precision === model.precision) &&
    typeof model.engine === "string" && /^rten\/\d+\.\d+\.\d+$/.test(model.engine) &&
    typeof model.revision === "string" && /^[0-9a-f]{40}$/.test(model.revision), "invalid embedding metadata");
  check(run.lambda === (lambdas[variant] ?? null), "incorrect MMR lambda");
  row.method = method;
  row.model = model.model;
  row.engine = model.engine;
  row.precision = model.precision;
  row.revision = model.revision;
  row.modelSha256 = sha(model.model_sha256);
  row.cache = variant === "cold" ? "cold" : "warm";
  row.lambda = run.lambda;
  row.engineMs = number(run.stats?.engineMs, 0, Number.MAX_SAFE_INTEGER);
  row.wallMs = number(run.stats?.wallMs, 0, Number.MAX_SAFE_INTEGER);
  if (run.stats.computePeakKiB != null) row.peakKiB = integer(run.stats.computePeakKiB);
  for (const name of ["inferred", "hits", "uniqueCandidates", "comparisons"]) {
    if (run[name] != null) row[name] = integer(run[name]);
  }
}

function* rows(report) {
  check(["all", "lexical", "semantic"].includes(report?.mode), "unknown benchmark mode");
  const params = {
    minLength: integer(report.minLength, 1, 16), threads: integer(report.threads, 1, 32),
    exeSha256: sha(report.exeSha256),
  };
  const candidates = integer(report.candidates, 10, 256);
  const lexicalRepeats = integer(report.lexicalRepeats, 1, 30);
  for (const [language, corpus] of entries(report.corpora)) {
    check(language === "en" || language === "zh", "unknown corpus");
    const common = {...params, language, corpus: language === "zh" ? "CSL" : "Inspec",
      docs: integer(corpus.docs, 1, 1000), tokenCount: integer(corpus.tokenCount), sourceSha256: sha(corpus.sha)};
    if (corpus.labels != null) {
      common.labels = integer(corpus.labels.all, common.docs);
      common.presentLabels = integer(corpus.labels.present, 0, common.labels);
    }
    for (const [name, run] of entries(corpus.runs)) {
      const match = semantic.exec(name);
      const pairs = similarity.includes(name);
      check(match ? report.mode !== "lexical" : report.mode !== "semantic" && (pairs || lexical.includes(name)),
        "unknown or misplaced benchmark run");
      const row = {...common, method: name, run: name, tableSha256: sha(run.hash)};
      // Keep inactive settings out of both the CSV and the duplicate key.
      if (match) {
        row.candidates = candidates;
        embedding(row, run, report.embedding, match);
      } else {
        row.lexicalRepeats = lexicalRepeats;
        timings(row, run);
      }
      if (pairs) {
        check(run.pairedAt10 == null, "unexpected keyword comparison for similarity");
        row.pairs = integer(run.pairs, 1, 200);
      } else quality(row, run, corpus.runs);
      const b = run.boundaries;
      if (b?.gap_count != null) row.gapCount = integer(b.gap_count);
      if (b?.partial_units != null) row.partialUnits = integer(b.partial_units);
      if (b?.unmatched_tokens != null) row.unmatchedTokens = integer(b.unmatched_tokens);
      yield row;
    }
  }
}

export function summarize(reports) {
  // A rerun with different timings or a different table hash is still the
  // same experiment. Reject overlaps instead of picking one arbitrarily.
  const byKey = new Map();
  for (const report of reports) for (const row of rows(report)) {
    const key = [row.minLength, row.candidates, row.language, row.model, row.method, row.run,
      row.docs, row.threads, row.lexicalRepeats, row.sourceSha256, row.exeSha256,
      row.engine, row.revision, row.modelSha256].join("|");
    check(!byKey.has(key), "duplicate benchmark row");
    byKey.set(key, columns.map(name => row[name] ?? "").join(","));
  }
  check(byKey.size, "expected at least one benchmark report");
  return [columns.join(","), ...Array.from(byKey.keys()).sort().map(k => byKey.get(k))].join("\n") + "\n";
}

function main() {
  const {values: {out}, positionals} = parseArgs({allowPositionals: true, options: {out: {type: "string"}}});
  check(out && path.extname(out).toLowerCase() === ".csv" && positionals.length,
    "usage: bun scripts/summarize-keywords.mjs --out NEW.csv REPORT.json [REPORT.json ...]");
  check(!fs.existsSync(out), "use a new CSV path");
  const csv = summarize(positionals.map(load));
  fs.mkdirSync(path.dirname(out), {recursive: true});
  fs.writeFileSync(out, csv, {flag: "wx", mode: 0o600});
  console.log("Saved", csv.split("\n").length - 2, "benchmark rows");
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
