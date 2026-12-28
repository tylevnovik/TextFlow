// Repeat the Rust worker benchmark on the same ordered inputs as main.mjs.
// The corpus and predictions never appear in the report or a temporary file.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { check, digest, fileDigest, load, root, saveReport, utf8 } from "../../../scripts/verify/acceptance.mjs";
import { prepare } from "./corpus.mjs";
import { selectedBackends } from "./main.mjs";

const usage = `bun tools/inference-bench/compare-cpu/throughput.mjs --bench <worker-bench> --worker <infer>
  --model-dir <directory> --model <catalog ID> --corpus <jsonl or json> [--output <new.json>]
  [--order length|source] [--threads 6] [--batch 16] [--group 6] [--plain] [--rounds 3] [--repeats 5]
  [--backends rten,rten_parallel,specialized,specialized_q8,specialized_gpu]`;

export function lines(plan) {
  const data = plan.indices.map(i => {
    const {text, pair, query} = plan.items[i];
    check(!query, "the timing harness accepts documents only");
    if (pair != null) return JSON.stringify({text, pair});
    check(!/[\r\n]/.test(text), "expected one document per line");
    return text;
  }).join("\n") + "\n";
  // The Rust reader strips one file BOM. Preserve a literal U+FEFF at
  // the beginning of the first document, even after length sorting.
  return Buffer.from(data.startsWith("\uFEFF") ? "\uFEFF" + data : data);
}

function median(values) {
  const sorted = values.toSorted((a, b) => a - b);
  const i = sorted.length >> 1;
  return sorted.length % 2 ? sorted[i] : (sorted[i - 1] + sorted[i]) / 2;
}

export function summarize(runs) {
  const first = runs[0];
  const same = ["worker_sha256", "corpus_sha256", "model", "fingerprint", "threads", "batch",
    "repeats", "texts", "tokens", "protocol", "source_precision"];
  const perEngine = ["engine", "precision", "activation_quantization", "group", "reply_format", "frames_per_pass"];
  const results = [];
  for (const [backend, group] of Object.entries(Object.groupBy(runs, run => run.backend))) {
    const row = group[0];
    check(group.every(run => same.every(k => run[k] === first[k]) && perEngine.every(k => run[k] === row[k]) &&
      run.passes_seconds.length === first.repeats && run.passes_seconds.every(t => t > 0 && Number.isFinite(t)) &&
      run.truncated === 0 && run.skipped_blank_lines === 0), "inconsistent timing results");
    const passes = group.map(r => r.passes_seconds);
    const seconds = median(passes.flat());
    const startup = group.map(r => r.startup_ms);
    results.push({backend, ...Object.fromEntries(perEngine.map(k => [k, row[k]])),
      startup_ms: startup, warmup_seconds: group.map(r => r.warmup_seconds),
      passes_seconds: passes, median_startup_ms: median(startup), median_seconds: seconds,
      texts_per_second: first.texts / seconds, tokens_per_second: first.tokens / seconds});
  }
  const baseline = results.find(r => r.backend === "rten");
  check(baseline && results.every(r => r.passes_seconds.length === baseline.passes_seconds.length),
    "missing baseline or incomplete round");
  for (const result of results) result.speedup = baseline.median_seconds / result.median_seconds;
  return {...Object.fromEntries(same.map(k => [k, first[k]])), results};
}

// Mirror the host for fixed-width batches. An explicit width still lets a
// benchmark compare different choices with the same logical batches.
export function groupWidth(backend, threads, batch, override) {
  if (backend === "rten") return 1;
  if (override !== undefined) return override;
  const lanes = Math.min(8, threads);
  const fit = Math.floor(128 / batch);
  const half = Math.floor(lanes / 2);
  if (backend === "rten_parallel" && fit < lanes && fit > half) return half;
  return Math.min(lanes, fit);
}

function main() {
  const args = Object.fromEntries(["bench", "worker", "model-dir", "model", "corpus", "output", "order",
    "threads", "batch", "group", "rounds", "repeats", "backends"].map(k => [k, {type: "string"}]));
  const {values: o} = parseArgs({options: {...args, plain: {type: "boolean"}, help: {type: "boolean", short: "h"}}});
  if (o.help) return console.log(usage);
  check(o.bench && o.worker && o["model-dir"] && o.model && o.corpus, usage);
  check(!o.output || !fs.existsSync(o.output), "output file already exists");
  const model = load(path.join(root, "crates/textflow-models/src/catalog.json")).find(m => m.id === o.model);
  check(model && model.task !== "acceleration", "expected a supported model");
  const count = (key, fallback, max) => {
    const n = Number(o[key] ?? fallback);
    check(Number.isInteger(n) && n > 0 && n <= max, "invalid --" + key);
    return n;
  };
  const threads = count("threads", 6, 256), batch = count("batch", 16, 64);
  const limit = Math.min(8, Math.floor(128 / batch));
  const group = o.group == null ? undefined : count("group", 1, limit);
  const rounds = count("rounds", 3, 100), repeats = count("repeats", 5, 1000);
  const bench = path.resolve(o.bench), worker = path.resolve(o.worker);
  const benchHash = fileDigest(bench), workerHash = fileDigest(worker);
  check(fs.statSync(o.corpus).size <= 32 << 20, "corpus exceeds 32 MiB");
  const plan = prepare(fs.readFileSync(o.corpus), model, batch, o.order ?? "length");
  const input = lines(plan), corpusHash = digest(input);
  const backends = [...selectedBackends(model.id, o.backends)];
  const runs = [], orders = [];
  for (let r = 0; r < rounds; r++) {
    // Rotate first place between fresh processes. Never time competing workers.
    const start = r % backends.length;
    const order = backends.slice(start).concat(backends.slice(0, start));
    orders.push(order);
    for (const backend of order) {
      const g = groupWidth(backend, threads, batch, group);
      const proc = Bun.spawnSync({
        cmd: [bench, "--worker", worker, "--model-dir", path.resolve(o["model-dir"]), "--corpus", "-",
          "--model", model.id, "--backend", backend, "--threads", String(threads), "--batch", String(batch),
          "--group", String(g), "--repeats", String(repeats), ...o.plain ? ["--plain"] : []],
        stdin: input, stdout: "pipe", stderr: "inherit", windowsHide: true
      });
      check(proc.success, "worker benchmark failed for " + backend);
      const run = JSON.parse(utf8(proc.stdout));
      check(run.backend === backend && run.model === model.id && run.group === g && run.batch === batch &&
        run.threads === threads && run.repeats === repeats && run.texts === plan.items.length &&
        run.corpus_sha256 === corpusHash && run.worker_sha256 === workerHash, "wrong timing inputs or worker");
      if (backend === "specialized_gpu" && process.env.TEXTFLOW_GPU_FORCE_TILED === "1") {
        check(run.precision === "fp32" && run.engine.endsWith("+fp32+vk-tiled"), "expected Vulkan FP32");
      }
      runs.push(run);
      console.error(model.id, r + 1, backend, run.texts_per_second.toFixed(1), "rows/s");
    }
  }
  check(fileDigest(bench) === benchHash && fileDigest(worker) === workerHash, "executable changed during benchmark");
  const report = {bench_sha256: benchHash, source_sha256: plan.metadata.corpus_sha256,
    order: plan.metadata.order, orders, ...summarize(runs)};
  if (o.output) saveReport(o.output, report);
  console.log(JSON.stringify(report, null, 2));
}

if (import.meta.main) main();
