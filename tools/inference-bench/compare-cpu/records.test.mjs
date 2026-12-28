// Verify the checked-in measurements offline. This checks identities and
// arithmetic, not performance thresholds or artifacts on the developer's PC.
import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { selectSettings } from "./tune.mjs";

const report = name => JSON.parse(readFileSync(new URL("../results/cpu-" + name + "-windows-x64.json", import.meta.url)));
const quality = report("quality");
const speed = report("speed");
const tuning = report("tuning");
const worker = speed.compute.worker_sha256;

function median(values) {
  const a = values.toSorted((x, y) => x - y);
  return (a[Math.floor((a.length - 1) / 2)] + a[Math.floor(a.length / 2)]) / 2;
}

test("CPU measurements identify the same worker, model, source and token count", () => {
  expect(worker).toMatch(/^[a-f0-9]{64}$/);
  for (const q of Object.values(quality.workloads)) {
    expect(q.worker_sha256).toBe(worker);
    expect(quality.samples[q.sample]).toEqual({rows: q.records, sha256: q.corpus_sha256});
    for (const r of q.results) {
      expect(r.tokens).toBe(q.results[0].tokens);
      if (r.grouped) expect(r.grouped.changed_rows).toBe(0);
      if (r.stability && r.backend.startsWith("specialized")) {
        expect(r.stability.map(s => [s.batch, s.threads, s.changed_rows])).toEqual([[1, q.threads, 0], [q.batch, 1, 0]]);
      }
    }
  }
  for (const [name, run] of Object.entries(speed.workloads)) {
    const q = quality.workloads[name];
    for (const k of ["worker_sha256", "model", "fingerprint", "protocol", "threads", "batch", "order", "sample"]) {
      expect(run[k]).toBe(q[k]);
    }
    expect(run.source_sha256).toBe(q.corpus_sha256);
    expect(run.texts).toBe(q.inputs);
    expect(run.tokens).toBe(q.results[0].tokens);
    expect(run.results.map(r => r.engine)).toEqual(q.results.map(r => r.engine));
    for (const [i, r] of run.results.entries()) {
      const group = q.results[i].grouped;
      expect(r.group).toBe(group?.group ?? 1);
      expect(r.reply_format).toBe(group?.reply_format ?? "json");
      expect(r.frames_per_pass).toBe(group?.frames ?? q.batches);
      expect(r.memory_bytes.every(x => x.peak >= x.end && x.peak >= x.ready_peak && x.ready_peak >= x.ready)).toBe(true);
    }
  }
});

test("published CPU speedups use the same configuration and exclude the first pass", () => {
  for (const workloads of [speed.workloads, ...Object.values(tuning.variants)]) {
    for (const [name, run] of Object.entries(workloads)) {
      const original = speed.workloads[name];
      for (const k of ["worker_sha256", "bench_sha256", "source_sha256", "model", "fingerprint", "texts", "tokens"]) {
        expect(run[k]).toBe(original[k]);
      }
      if (run.order === original.order) expect(run.corpus_sha256).toBe(original.corpus_sha256);
      const base = run.results.find(r => r.backend === "rten");
      for (const r of run.results) {
        expect(r.passes_seconds).toHaveLength(run.orders.length);
        expect(r.passes_seconds.every(p => p.length === run.repeats && p.every(x => x > 0))).toBe(true);
        const t = median(r.passes_seconds.flat());
        expect(r.median_seconds).toBeCloseTo(t, 9);
        expect(r.texts_per_second).toBeCloseTo(run.texts / t, 6);
        expect(r.tokens_per_second).toBeCloseTo(run.tokens / t, 6);
        expect(r.speedup).toBeCloseTo(base.median_seconds / t, 9);
        expect(r.median_startup_ms).toBeCloseTo(median(r.startup_ms), 6);
        const first = r.startup_ms.map((ms, i) => ms + r.warmup_seconds[i] * 1000);
        expect(r.first_pass_ms).toBeCloseTo(median(first), 6);
      }
    }
  }
});

test("Compute measurements account for every document without cache hits", () => {
  expect(speed.compute.source_sha256).toBe(quality.samples["pairs-2048"].sha256);
  const { results: checked } = speed.compute.group_check;
  expect(checked.rten.table_sha256).toBe(checked.rten_parallel.table_sha256);
  expect([checked.rten.groups, checked.rten_parallel.groups, checked.specialized.groups]).toEqual([8, 3, 2]);
  for (const {rows, results} of speed.compute.cases) {
    for (const r of Object.values(results)) {
      expect([r.cache_hits, r.truncated, r.inputs, r.inferred + r.repeated]).toEqual([0, 0, rows, rows]);
      expect(r.model_sha256).toBe(speed.workloads.bge.fingerprint);
      expect(r.wall_ms).toHaveLength(speed.compute.orders.length);
      expect(r.median_ms).toBeCloseTo(median(r.wall_ms), 6);
      expect(r.speedup).toBeCloseTo(results.rten.median_ms / r.median_ms, 9);
    }
  }
});

test("each backend uses its own selected settings on a separate input", () => {
  const samples = Object.values(tuning.external_cpu_samples);
  expect(samples).toHaveLength(56);
  expect(samples.every(xs => xs.at(-1) <= 2.5 && xs.slice(0, -1).every(x => x > 2.5))).toBe(true);
  for (const [name, validation] of Object.entries(tuning.validation)) {
    const base = speed.workloads[name];
    expect(validation.source_sha256).not.toBe(base.source_sha256);
    expect(validation.worker_sha256).toBe(worker);
    expect(validation.fingerprint).toBe(base.fingerprint);
    expect(validation.candidates).toHaveLength(22);
    const candidates = validation.candidates.map(tag => tag === "bulk" ? base : tuning.variants[tag][name]);
    expect(new Set(candidates.map(r => r.threads + "/" + r.batch)).size).toBe(22);
    const settings = selectSettings(candidates);
    for (const [i, result] of validation.results.entries()) {
      expect(settings[i]).toMatchObject({backend: result.backend, group: result.group,
        threads: result.threads, batch_size: result.batch});
      const chosen = candidates.reduce((a, b) => a.results[i].median_seconds <= b.results[i].median_seconds ? a : b);
      expect([result.engine, result.threads, result.batch, result.group]).toEqual([
        chosen.results[i].engine, chosen.threads, chosen.batch, chosen.results[i].group,
      ]);
      expect(result.quality.tokens).toBe(validation.results[0].quality.tokens);
      const duration = median(result.passes_seconds.flat());
      expect(result.texts_per_second).toBeCloseTo(validation.texts / duration, 6);
      expect(result.speedup).toBeCloseTo(validation.results[0].median_seconds / duration, 9);
    }
  }
  for (const { workload, batch, groups, orders } of Object.values(tuning.group_selection)) {
    expect(orders[0]).toEqual(orders[1].toReversed());
    for (const [group, run] of Object.entries(groups)) {
      expect(Number(group) * batch).toBeLessThanOrEqual(128);
      expect(run.passes_seconds).toHaveLength(orders.length);
      const duration = median(run.passes_seconds.flat());
      expect(run.texts_per_second).toBeCloseTo(speed.workloads[workload].texts / duration, 6);
    }
  }
});

test("the AVX2 comparison counts the same inputs and identifies each kernel", () => {
  const { hashes, cases, inputs, changed_rows: changed } = tuning.avx2_gemm_check;
  expect(hashes[0]).toBe(worker);
  expect(hashes[1]).not.toBe(worker);
  expect(new Set(cases.map(c => c.key + "/" + c.backend)).size).toBe(12);
  expect(cases.reduce((n, c) => n + c.inputs, 0)).toBe(inputs);
  expect(cases.reduce((n, c) => n + c.results.changed_rows, 0)).toBe(changed);
  for (const c of cases) {
    const workload = speed.workloads[c.key];
    expect(c.inputs).toBe(workload.texts);
    expect(c.engines[0]).toBe(workload.results.find(r => r.backend === c.backend).engine);
    if (c.engines[0].endsWith("+avx512vnni")) {
      expect(c.engines[1]).toMatch(/\+rten-i8(-split)?$/);
    } else {
      expect(c.engines[1]).toBe(c.engines[0]);
    }
  }
});
