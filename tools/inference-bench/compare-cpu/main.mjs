// Protocol-level quality comparisons. Keep all text and predictions in memory.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { check, fileDigest, load, root, saveReport, utf8 } from "../../../scripts/verify/acceptance.mjs";
import { grouped, prepare } from "./corpus.mjs";
import { measure, stability } from "./metrics.mjs";

const usage = `bun tools/inference-bench/compare-cpu/main.mjs --worker <exe> --model-dir <directory>
  --model <catalog ID> --corpus <jsonl or json> [--batch 16] [--threads 6] [--order source|length]
  [--backends rten,rten_parallel,specialized,specialized_q8,specialized_gpu] [--check-stability] [--check-group 6] [--output <new.json>]`;
const backends = ["rten", "rten_parallel", "specialized", "specialized_q8", "specialized_gpu"];
const defaultBackends = ["rten", "rten_parallel", "specialized", "specialized_q8"];
const catalog = load(path.join(root, "crates/textflow-models/src/catalog.json"));
const quantizable = new Set(["bge-small-zh-v1.5", "minilm-xnli"]);

export function selectedBackends(id, explicit) {
  const selected = explicit?.split(",") ??
    defaultBackends.filter(name => name !== "specialized_q8" || quantizable.has(id));
  check(selected.every(name => backends.includes(name)) && new Set(selected).size === selected.length,
    "unknown or duplicate backend");
  return new Set(["rten", ...selected]);
}

export function predictions(bytes, backend, fingerprint, plan) {
  const lines = utf8(bytes).split("\n");
  const frameCount = plan.metadata.frames ?? plan.metadata.batches;
  check(lines.pop() === "" && lines.length === frameCount + 1, "missing or extra worker frame");
  function frame(line) {
    check(Buffer.byteLength(line) <= 16 << 20, "oversized worker reply");
    try {
      return JSON.parse(line);
    } catch {
      throw new Error("invalid worker reply");
    }
  }
  const handshake = frame(lines[0]);
  check(handshake.event === "ready" && handshake.protocol === 2 &&
    typeof handshake.engine === "string" && handshake.engine.startsWith(backend + "/") &&
    /^[a-z0-9_]+\/[a-z0-9._+-]{1,128}$/i.test(handshake.engine) &&
    handshake.fingerprint === fingerprint, "wrong worker protocol, backend or model");
  if (backend === "specialized_gpu") {
    check(/^specialized_gpu\/[1-9]\d*\+(?:fp16\+vk-coop|fp32\+vk-tiled)$/.test(handshake.engine),
      "unexpected Vulkan precision or kernel");
  }
  const rows = [];
  const size = plan.batch * (plan.group ?? 1);
  for (let i = 1; i < lines.length; i++) {
    const reply = frame(lines[i]);
    const offset = (i - 1) * size;
    const count = Math.min(size, plan.items.length - offset);
    check(reply.event === (plan.compact ? "vectors" : "predictions") &&
      Array.isArray(reply.rows) && reply.rows.length === count,
      backend + " invalid reply to batch " + i);
    if (plan.compact) {
      check(reply.dimensions === plan.compact && typeof reply.values === "string" &&
        reply.rows.every(r => r.truncated === false), "invalid compact shape or truncated row");
      const raw = Buffer.from(reply.values, "base64");
      check(raw.length === 4 * count * plan.compact && raw.toString("base64") === reply.values,
        "invalid compact vector data");
      reply.rows.forEach((row, j) => {
        row.values = Array.from({length: plan.compact}, (_, k) => raw.readFloatLE(4 * (j * plan.compact + k)));
      });
    }
    reply.rows.forEach((row, j) => { rows[plan.indices[offset + j]] = row; });
  }
  return {engine: handshake.engine, rows};
}

function run(worker, directory, model, backend, threads, fingerprint, plan) {
  const env = {TEXTFLOW_MODEL_DIR: directory, TOKENIZERS_PARALLELISM: "false",
    RTEN_NUM_THREADS: String(threads), RAYON_NUM_THREADS: String(threads)};
  if (backend === "specialized_gpu" && process.env.TEXTFLOW_GPU_FORCE_TILED === "1") {
    env.TEXTFLOW_GPU_FORCE_TILED = "1";
  }
  if (process.platform === "win32") {
    env.SystemRoot = process.env.SystemRoot;
    env.PATH = path.join(env.SystemRoot, "System32") + ";" + env.SystemRoot;
  }
  const proc = Bun.spawnSync({
    cmd: [worker, "--model", model.id, "--backend", backend, "--threads", String(threads)],
    env, windowsHide: true, timeout: 600_000, stdin: plan.input, stdout: "pipe", stderr: "pipe"
  });
  check(proc.success, backend + " worker failed or timed out");
  const result = predictions(proc.stdout, backend, fingerprint, plan);
  if (env.TEXTFLOW_GPU_FORCE_TILED === "1") {
    check(result.engine.endsWith("+fp32+vk-tiled"), "Vulkan worker ignored forced FP32");
  }
  if (backend === "specialized" || backend === "specialized_q8") {
    const q8 = model.precision === "int8" || (backend === "specialized_q8" && quantizable.has(model.id));
    check(result.engine.split("+").includes(q8 ? "int8-token" : "fp32"), "unexpected CPU precision");
  }
  return result;
}

function main() {
  const {values} = parseArgs({options: {
    worker: {type: "string"}, "model-dir": {type: "string"}, model: {type: "string"},
    corpus: {type: "string"}, order: {type: "string", default: "source"}, backends: {type: "string"},
    batch: {type: "string", default: "16"}, threads: {type: "string", default: "6"},
    "check-stability": {type: "boolean"}, "check-group": {type: "string"},
    output: {type: "string"}, help: {type: "boolean", short: "h"}
  }});
  if (values.help) return console.log(usage);
  check(values.worker && values["model-dir"] && values.model && values.corpus, usage);
  check(!values.output || !fs.existsSync(values.output), "output file already exists");
  const model = catalog.find(v => v.id === values.model);
  check(model, "expected a model from the TextFlow catalog");
  const worker = path.resolve(values.worker), directory = path.resolve(values["model-dir"]);
  const threads = Number(values.threads);
  check(Number.isInteger(threads) && threads >= 1 && threads <= 256, "invalid thread count");
  const selected = selectedBackends(model.id, values.backends);
  const receipt = JSON.parse(fs.readFileSync(path.join(directory, model.id, "textflow-model.json"), "utf8"));
  check(receipt.id === model.id && /^[a-f0-9]{64}$/.test(receipt.fingerprint), "invalid model receipt");
  check(fs.statSync(values.corpus).size <= 32 << 20, "corpus exceeds 32 MiB");
  const corpus = fs.readFileSync(values.corpus);
  const plan = prepare(corpus, model, Number(values.batch), values.order);
  const frames = values["check-group"] === undefined ? null : grouped(plan, model, Number(values["check-group"]));
  check(!frames || selected.size > 1, "--check-group requires a grouped backend");
  const variants = [];
  if (values["check-stability"]) {
    if (plan.batch !== 1) variants.push([prepare(corpus, model, 1, values.order), threads]);
    if (threads !== 1) variants.push([plan, 1]);
    check(variants.length, "--check-stability needs --batch or --threads greater than one");
  }
  const workerHash = fileDigest(worker);
  const results = [];
  let reference;
  for (const backend of selected) {
    const {rows, engine} = run(worker, directory, model, backend, threads, receipt.fingerprint, plan);
    reference ??= rows;
    const result = {backend, engine, ...measure(model, plan, rows, reference)};
    // Deliberately varying one factor within this backend is a separate
    // experiment. Never substitute its predictions for the shared baseline.
    if (variants.length) result.stability = variants.map(([requests, count]) => {
      const alt = run(worker, directory, model, backend, count, receipt.fingerprint, requests);
      check(alt.engine === engine, "backend version or kernel changed");
      return {batch: requests.batch, threads: count, frames_sha256: requests.metadata.frames_sha256,
        ...stability(model, plan, alt.rows, rows)};
    });
    if (frames && backend !== "rten") {
      const alt = run(worker, directory, model, backend, threads, receipt.fingerprint, frames);
      check(alt.engine === engine, "backend version or kernel changed");
      // serde_json emits shortest round-trip f32 decimals. JS reads f64,
      // so round those reference decimals back to f32 before comparing bits.
      const base = frames.compact ? rows.map(r => ({...r, values: r.values.map(Math.fround)})) : rows;
      result.grouped = {group: frames.group, frames: frames.metadata.frames, frames_sha256: frames.metadata.frames_sha256,
        reply_format: frames.compact ? "f32_le_base64" : "json", ...stability(model, plan, alt.rows, base)};
    }
    results.push(result);
  }
  check(fileDigest(worker) === workerHash, "worker changed during evaluation");
  const report = {protocol: 2, model: model.id, fingerprint: receipt.fingerprint, worker_sha256: workerHash,
    threads, ...plan.metadata, results};
  if (values.output) saveReport(values.output, report);
  console.log(JSON.stringify(report, null, 2));
}

if (import.meta.main) main();
