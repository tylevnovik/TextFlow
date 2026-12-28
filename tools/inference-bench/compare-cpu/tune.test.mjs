import { expect, test } from "bun:test";
import { checkDisjoint, grid, selectSettings } from "./tune.mjs";

test("tuning enumerates a bounded grid with no duplicate trials", () => {
  expect(grid("1,16", "8,64")).toEqual([
    {threads: 1, batch: 8}, {threads: 1, batch: 64}, {threads: 16, batch: 8}, {threads: 16, batch: 64},
  ]);
  for (const value of ["", "1,", "1,01", "1.5", "0", "257", "1e2"]) {
    expect(() => grid(value, "8")).toThrow();
  }
  expect(() => grid("6", "65")).toThrow();
});

test("holdout inputs must be distinct after expanding sentences or sentence pairs", () => {
  const inputs = [{text: "甲"}, {text: "乙", pair: "丙"}];
  checkDisjoint(inputs, [{text: "乙"}, {text: "乙", pair: "丁"}]);
  expect(() => checkDisjoint(inputs, [{text: "甲"}])).toThrow();
  expect(() => checkDisjoint(inputs, [{text: "乙", pair: "丙"}])).toThrow();
});

function run(threads, rten, specialized, corpus = "a") {
  return {
    threads, batch: 16, worker_sha256: "worker", model: "test", fingerprint: "fp",
    texts: 120, tokens: 720, corpus_sha256: corpus, source_sha256: corpus,
    results: [
      {backend: "rten", engine: "baseline", group: 1, median_seconds: rten},
      {backend: "specialized", engine: "fast", group: threads, median_seconds: specialized},
    ],
  };
}

test("validation uses the frozen choice per engine, including the RTen baseline", () => {
  const trials = [run(2, 2, 3), run(4, 4, 1)];
  const held = [run(2, 6, 1, "b"), run(4, 1, 3, "b")];
  const picked = selectSettings(trials, held);
  expect(picked[0]).toMatchObject({threads: 2, batch_size: 16, tuning_per_second: 60, validation_per_second: 20, validation_speedup: 1});
  expect(picked[1]).toMatchObject({threads: 4, group: 4, tuning_per_second: 120, validation_per_second: 40, validation_speedup: 2});
  expect(selectSettings([run(2, 2, 3), run(4, 2, 3)])[1].threads).toBe(2);
  expect(() => selectSettings(trials, held.slice(1))).toThrow();
  expect(() => selectSettings(trials, trials)).toThrow();
  held[1].results[1].group = 1;
  expect(() => selectSettings(trials, held)).toThrow();
});

test("selection rejects a changed worker, sample, model, precision or broken time", () => {
  const a = run(2, 2, 3);
  expect(() => selectSettings([])).toThrow();
  for (const change of [{model: "other"}, {worker_sha256: "other"}, {fingerprint: "other"},
    {order: "source"}, {tokens: 17}, {source_sha256: "other"}, {results: []}]) {
    expect(() => selectSettings([a, {...a, ...change}])).toThrow();
  }
  for (const change of [{backend: "other"}, {engine: "other"}, {precision: "int8"}, {median_seconds: 0},
    {median_seconds: NaN}, {median_seconds: Infinity}]) {
    const b = run(4, 2, 3);
    Object.assign(b.results[1], change);
    expect(() => selectSettings([a, b])).toThrow();
  }
});
