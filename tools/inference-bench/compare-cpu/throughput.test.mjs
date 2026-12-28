import { expect, test } from "bun:test";
import { prepare } from "./corpus.mjs";
import { groupWidth, lines, summarize } from "./throughput.mjs";

test("default timing groups match the host without overriding explicit sweeps", () => {
  expect(groupWidth("rten", 6, 32, 4)).toBe(1);
  expect(groupWidth("rten_parallel", 6, 32)).toBe(3);
  expect(groupWidth("rten_parallel", 6, 32, 4)).toBe(4);
  expect(groupWidth("rten_parallel", 6, 16)).toBe(6);
  expect(groupWidth("rten_parallel", 6, 64)).toBe(2);
  expect(groupWidth("rten_parallel", 16, 32)).toBe(4);
  expect(groupWidth("specialized", 6, 32)).toBe(4);
  expect(groupWidth("specialized_q8", 6, 32)).toBe(4);
});

test("timing documents match quality order and do not include the labels", () => {
  const corpus = Buffer.from(JSON.stringify([{sentence1: "多字", sentence2: "𠮷", score: 1},
    {sentence1: "二", sentence2: "重复", score: 0}]));
  const make = order => prepare(corpus, {task: "embedding"}, 2, order);
  expect(lines(make("length")).toString()).toBe("𠮷\n二\n多字\n重复\n");
  expect(lines(make("source")).toString()).toBe("多字\n𠮷\n二\n重复\n");
  expect(lines({items: [{text: "\uFEFF北京"}], indices: [0]}).toString()).toBe("\uFEFF\uFEFF北京\n");
  for (const row of [{text: "标题\n正文"}, {text: "短句", query: true}]) {
    const plan = prepare(Buffer.from(JSON.stringify([row])), {task: "embedding"}, 1, "length");
    expect(() => lines(plan)).toThrow();
  }
});

test("timing pairs preserve both inputs, including embedded line breaks", () => {
  const data = Buffer.from(JSON.stringify([{text: "查询", pair: "两\n行", score: 0}, {text: "a", pair: "b", score: 1}]));
  const plan = prepare(data, {task: "rerank"}, 1, "length");
  expect(lines(plan).toString().trimEnd().split("\n").map(s => JSON.parse(s))).toEqual([
    {text: "a", pair: "b"}, {text: "查询", pair: "两\n行"}
  ]);
});

test("medians pool all hot passes but keep cold starts separate", () => {
  const run = (backend, startup_ms, passes_seconds) => ({
    model: "test", fingerprint: "abc", texts: 100, tokens: 400, repeats: 2, truncated: 0, skipped_blank_lines: 0,
    backend, engine: backend + "/1", startup_ms, warmup_seconds: 90, passes_seconds
  });
  const a = run("rten", 2, [1, 7]), b = run("specialized", 3, [1, 2]);
  const c = run("rten", 8, [2, 4]), d = run("specialized", 5, [2, 1]);
  const {results} = summarize([a, b, d, c]);
  expect(results[0]).toMatchObject({median_startup_ms: 5, median_seconds: 3, speedup: 1});
  expect(results[1]).toMatchObject({median_startup_ms: 4, median_seconds: 1.5, speedup: 2, tokens_per_second: 400 / 1.5});
  expect(() => summarize([a, b, d])).toThrow();
  expect(() => summarize([b])).toThrow();
  for (const change of [{fingerprint: "other"}, {tokens: 399}, {truncated: 1}, {engine: "other"},
    {passes_seconds: [NaN, 2]}, {passes_seconds: [1]}]) {
    expect(() => summarize([a, b, d, {...c, ...change}])).toThrow();
  }
});
