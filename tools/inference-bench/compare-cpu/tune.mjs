// Search thread and batch sizes without mixing models, inputs or precision.
// Each subprocess runs to completion before the next one starts.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { check, load, root, saveReport, utf8 } from "../../../scripts/verify/acceptance.mjs";
import { prepare } from "./corpus.mjs";
import { selectedBackends } from "./main.mjs";

const usage = `bun tools/inference-bench/compare-cpu/tune.mjs --bench <worker-bench> --worker <infer>
  --model-dir <directory> --model <catalog ID> --corpus <jsonl or json> [--validation <different corpus>]
  [--threads 4,6,8] [--batch 8,16,32] [--rounds 2] [--repeats 3] [--output <new.json>]
  [--backends rten,rten_parallel,specialized,specialized_q8]`;

export function grid(threads, batches) {
  function numbers(value, max) {
    const items = value.split(",").map(s => /^\d+$/.test(s) ? Number(s) : NaN);
    check(new Set(items).size === items.length && items.every(n => n >= 1 && n <= max),
      "expected distinct integers in [1, " + max + "]");
    return items;
  }
  const widths = numbers(batches, 64);
  return numbers(threads, 256).flatMap(threads => widths.map(batch => ({threads, batch})));
}

export function checkDisjoint(input, validation) {
  const key = item => JSON.stringify([item.text, item.pair]);
  const seen = new Set(input.map(key));
  check(validation.every(item => !seen.has(key(item))), "validation repeats a tuning input");
}

const identity = ["model", "fingerprint", "bench_sha256", "worker_sha256", "protocol", "order"];
const sameInput = ["source_sha256", "corpus_sha256", "texts", "tokens"];

function verify(reports, source) {
  const rows = source.results;
  check(rows[0]?.backend === "rten" && new Set(rows.map(r => r.backend)).size === rows.length,
    "expected RTen followed by distinct backends");
  for (const r of reports) {
    check(identity.every(k => r[k] === source[k]) && sameInput.every(k => r[k] === reports[0][k]),
      "cannot mix workers, model versions or inputs");
    check(rows.length === r.results.length && r.results.every((b, i) =>
      b.backend === rows[i].backend && b.engine === rows[i].engine &&
      b.precision === rows[i].precision && b.activation_quantization === rows[i].activation_quantization &&
      Number.isFinite(b.median_seconds) && b.median_seconds > 0), "inconsistent engines or times");
  }
}

export function selectSettings(trials, validation = []) {
  check(trials.length > 0, "no trials");
  verify(trials, trials[0]);
  if (validation.length) {
    verify(validation, trials[0]);
    check(validation[0].corpus_sha256 !== trials[0].corpus_sha256, "identical validation corpus");
  }
  const results = trials[0].results.map(({backend, engine}, i) => {
    const best = trials.reduce((a, b) => a.results[i].median_seconds <= b.results[i].median_seconds ? a : b);
    const {threads, batch} = best;
    const {group, median_seconds: seconds} = best.results[i];
    const choice = {backend, engine, threads, batch_size: batch, group, tuning_per_second: best.texts / seconds};
    if (validation.length) {
      const run = validation.find(r => r.threads === threads && r.batch === batch);
      check(run && run.results[i].group === group, "missing validation at selected settings");
      choice.validation_per_second = run.texts / run.results[i].median_seconds;
    }
    return choice;
  });
  // The reference is the best RTen setting, even when its parameters differ.
  if (validation.length) {
    for (const r of results) r.validation_speedup = r.validation_per_second / results[0].validation_per_second;
  }
  return results;
}

function main() {
  const keys = ["bench", "worker", "model-dir", "model", "corpus", "validation", "output",
    "threads", "batch", "rounds", "repeats", "backends"];
  const args = Object.fromEntries(keys.map(k => [k, {type: "string"}]));
  const {values: o} = parseArgs({options: {...args, help: {type: "boolean", short: "h"}}});
  if (o.help) return console.log(usage);
  check(o.bench && o.worker && o["model-dir"] && o.model && o.corpus, usage);
  check(!o.output || !fs.existsSync(o.output), "output file already exists");
  const model = load(path.join(root, "crates/textflow-models/src/catalog.json")).find(m => m.id === o.model);
  check(model && model.task !== "acceleration", "expected a supported model");
  const configs = grid(o.threads ?? "4,6,8", o.batch ?? "8,16,32");
  const engines = [...selectedBackends(model.id, o.backends)];
  function corpus(file) {
    check(fs.statSync(file).size <= 32 << 20, "corpus exceeds 32 MiB");
    return prepare(fs.readFileSync(file), model, 16, "length");
  }
  const train = corpus(o.corpus);
  const held = o.validation ? corpus(o.validation) : null;
  if (held) checkDisjoint(train.items, held.items);
  function run(threads, batch, validate) {
    const file = validate ? o.validation : o.corpus;
    const plan = validate ? held : train;
    // Give each backend a turn in first place on the independent sample.
    const rounds = validate ? String(engines.length) : (o.rounds ?? "2");
    console.error(validate ? "validation" : "tuning", "threads", threads, "batch", batch);
    const p = Bun.spawnSync({
      cmd: [process.execPath, path.join(import.meta.dir, "throughput.mjs"),
        "--bench", o.bench, "--worker", o.worker, "--model-dir", o["model-dir"],
        "--model", model.id, "--corpus", file, "--backends", engines.join(","),
        "--threads", String(threads), "--batch", String(batch), "--rounds", rounds,
        "--repeats", o.repeats ?? "3"],
      stdout: "pipe", stderr: "inherit", windowsHide: true,
    });
    check(p.success, "timing failed");
    const trial = JSON.parse(utf8(p.stdout));
    check(trial.source_sha256 === plan.metadata.corpus_sha256, "input changed during benchmark");
    return trial;
  }
  const trials = configs.map(({threads, batch}) => run(threads, batch, false));
  const choices = selectSettings(trials);
  const validation = [];
  if (held) {
    for (const {threads, batch_size: batch} of choices) {
      if (!validation.some(v => v.threads === threads && v.batch === batch)) {
        validation.push(run(threads, batch, true));
      }
    }
  }
  const report = {model: model.id, selected: selectSettings(trials, validation), trials, validation};
  if (o.output) saveReport(o.output, report);
  console.log(JSON.stringify(report.selected, null, 2));
}

if (import.meta.main) main();
