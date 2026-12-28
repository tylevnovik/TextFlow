import { expect, test } from "bun:test";
import { grouped, prepare } from "./corpus.mjs";
import { auc, measure, stability, validate } from "./metrics.mjs";
import { predictions, selectedBackends } from "./main.mjs";
import { bilingual, chinese, paragraphs } from "./samples.mjs";

const model = {task: "embedding", dimensions: 2, max_tokens: 16};
const corpus = (rows, spec = model) => prepare(Buffer.from(JSON.stringify(rows)), spec, 2, "length");
const row = (values, tokens = 2) => ({values, tokens, truncated: false});
const frame = rows => ({event: "predictions", rows});
const jsonl = frames => Buffer.from(frames.map(f => JSON.stringify(f)).join("\r\n") + "\r\n");
const ready = {event: "ready", protocol: 2, engine: "rten/0.28.0", fingerprint: "a".repeat(64)};

test("Q8 comparisons include both FP32 models and skip redundant INT8 reruns by default", () => {
  for (const id of ["bge-small-zh-v1.5", "minilm-xnli"]) {
    expect([...selectedBackends(id)]).toEqual(["rten", "rten_parallel", "specialized", "specialized_q8"]);
  }
  expect(selectedBackends("bge-small-zh-v1.5-int8").has("specialized_q8")).toBe(false);
  expect([...selectedBackends("bge-small-zh-v1.5-int8", "specialized_q8")]).toEqual(["rten", "specialized_q8"]);
  expect(() => selectedBackends("minilm-xnli", "rten,rten")).toThrow("duplicate");
});

test("Vulkan is opt-in and accepts only the two recorded precision and kernel pairs", () => {
  const id = "bge-small-zh-v1.5";
  expect(selectedBackends(id).has("specialized_gpu")).toBe(false);
  expect([...selectedBackends(id, "specialized_gpu")]).toEqual(["rten", "specialized_gpu"]);
  const plan = corpus([{text: "a"}]);
  function read(suffix) {
    const handshake = {...ready, engine: "specialized_gpu/2+" + suffix};
    return predictions(jsonl([handshake, frame([row([1, 0])])]), "specialized_gpu", ready.fingerprint, plan);
  }
  for (const suffix of ["fp16+vk-coop", "fp32+vk-tiled"]) expect(read(suffix).rows.length).toBe(1);
  for (const suffix of ["fp32+vk-coop", "fp16+vk-tiled", "fp16+other"]) {
    expect(() => read(suffix)).toThrow("unexpected Vulkan");
  }
});

test("grouped vectors retain logical boundaries, little-endian floats and tail order", () => {
  const plan = corpus(["aa", "e", "ccccc", "ddd", "bbbb"].map(text => ({text})));
  const g = grouped(plan, model, 2);
  const requests = g.input.toString().trim().split("\n").map(line => JSON.parse(line));
  expect(requests.map(r => r.vectors.batches.map(b => b.items.length))).toEqual([[2, 2], [1]]);
  const handshake = {...ready, engine: "rten_parallel/0.28.0+pack"};
  const vectors = values => {
    const data = Buffer.alloc(4 * values.length * 2);
    values.forEach((x, i) => data.writeFloatLE(x, 8 * i));
    return {event: "vectors", dimensions: 2, rows: values.map(() => ({tokens: 3, truncated: false})),
      values: data.toString("base64")};
  };
  const a = vectors([0.1, 0.2, 0.3, 0.4]), b = vectors([0.5]);
  const read = b => predictions(jsonl([handshake, a, b]), "rten_parallel", ready.fingerprint, g);
  expect(read(b).rows.map(r => r.values[0])).toEqual([0.2, 0.1, 0.5, 0.3, 0.4].map(Math.fround));
  for (const change of [{dimensions: 3}, {values: "!!!!"}, {values: b.values + "!"}, {rows: [{truncated: true}]}]) {
    expect(() => read({...b, ...change})).toThrow("compact");
  }
  for (const n of [0, 9, 2.5]) expect(() => grouped(plan, model, n)).toThrow("group");
  expect(() => grouped({...plan, batch: 64}, model, 3)).toThrow("group");
  const plain = grouped(plan, {task: "sentiment"}, 2);
  const frames = plain.input.toString().trim().split("\n").map(line => JSON.parse(line));
  expect(frames[0].batches).toHaveLength(2);
  expect(frames[1].items).toHaveLength(1);
});

test("stable scalar-count sort, tail batch and original order survive a worker round trip", () => {
  const items = [{text: "a文字"}, {text: "🔬"}, {text: "b"}];
  const bytes = jsonl(items);
  const plan = prepare(bytes, model, 2, "length");
  expect(plan.indices).toEqual([1, 2, 0]);
  expect(plan.metadata.frames_sha256).not.toBe(prepare(bytes, model, 3, "length").metadata.frames_sha256);
  expect(plan.metadata.frames_sha256).not.toBe(prepare(bytes, model, 2, "source").metadata.frames_sha256);
  const rows = [row([1, 0], 4), row([0, 1], 2), row([0, -1], 3)];
  const wire = jsonl([ready, frame(rows.slice(1)), frame(rows.slice(0, 1))]);
  const read = bytes => predictions(bytes, "rten", ready.fingerprint, plan).rows;
  expect(read(wire)).toEqual(rows);
  expect(() => read(wire.subarray(0, -1))).toThrow("frame");
  expect(() => read(jsonl([ready, frame(rows.slice(1)), frame([])]))).toThrow("batch");
  expect(() => read(jsonl([ready, frame(rows), frame([]), frame([])]))).toThrow("frame");
  expect(() => predictions(wire, "specialized", ready.fingerprint, plan)).toThrow("backend");
  expect(() => predictions(wire, "rten", "b".repeat(64), plan)).toThrow("model");
  expect(() => measure(model, plan, rows, [rows[0], rows[2], rows[1]])).toThrow("token");
});

test("binary AUC handles ties and a one-class sample without inventing a score", () => {
  expect(auc([0, 1], [0, 1])).toBe(1);
  expect(auc([0, 1], [1, 0])).toBe(0);
  expect(auc([0, 0, 1], [1, 0, 1])).toBe(0.75);
  expect(auc([1, 2], [1, 1])).toBeNull();
  expect(() => auc([NaN], [1])).toThrow("scores");
});

test("paired evaluation keeps both sides independent and sends no labels", () => {
  const plan = corpus([
    {sentence1: "first", sentence2: "a", score: 1, query: true},
    {sentence1: "other", sentence2: "b", score: 0}
  ]);
  expect(plan.input.toString()).not.toContain("score");
  expect(plan.input.toString()).toContain('"query":true');
  const ref = [row([1, 0]), row([1, 0]), row([1, 0]), row([0, 1])];
  expect(measure(model, plan, ref)).toMatchObject({auc: 1, hits_at_1: 1, positives: 1});
  const changed = [ref[3], ...ref.slice(1)];
  expect(measure(model, plan, changed, ref)).toMatchObject({
    max_abs_vs_rten: 1, min_cosine: 0, mean_cosine: 0.75, auc: 0.5, hits_at_1: 0
  });
});

test("parallel retrieval ranks rows and columns independently and resolves ties by source index", () => {
  const pair = {sentence1: "A", sentence2: "B", score: 1};
  const plan = corpus([pair, pair]);
  const vectors = [[1, 0], [1, 0], [0, 1], [0.8, 0.6]].map(v => row(v));
  expect(measure(model, plan, vectors)).toMatchObject({
    auc: null, hits_at_1: 2, hits_at_5: 2, mrr: 1,
    reverse: {hits_at_1: 1, hits_at_5: 2, mrr: 0.75}
  });
  const ties = corpus(Array(6).fill(pair));
  expect(measure(model, ties, Array(12).fill(vectors[0]))).toMatchObject({
    hits_at_1: 1, hits_at_5: 5, reverse: {hits_at_1: 1, hits_at_5: 5}
  });
});

test("local sampling preserves labels and repeated queries, and checks bilingual alignment", () => {
  const pair = {sentence1: "A", sentence2: "B", score: 0};
  const {rerank, "pairs-4": selected} = chinese(
    [pair, {...pair, sentence2: "D", score: 1}], Array(2).fill({...pair, sentence1: "E"}), [2]);
  expect(selected).toHaveLength(4);
  expect(rerank).toEqual([{text: "A", pair: "B", score: 0}, {text: "A", pair: "D", score: 1}]);
  const nli = premise => ({premise, hypothesis: "X", label: 2});
  const zh = ["甲", "甲", "乙"].map(nli), en = ["A", "A", "B"].map(nli);
  const pairs = bilingual(zh, en, 2).parallel;
  expect(pairs.map(p => p.sentence1 + p.sentence2).sort()).toEqual(["乙B", "甲A"]);
  expect(() => bilingual(zh, [nli("C"), ...en.slice(1)], 2)).toThrow("translations");
  expect(() => bilingual(zh, [{...en[0], label: 1}, ...en.slice(1)], 2)).toThrow("unaligned");
  expect(() => bilingual(zh, en, 3)).toThrow("distinct");
  const text = "🚄".repeat(100);
  expect(paragraphs([{text, id: 1}, {text: text.slice(2), id: 2}], 1)).toEqual([{text}]);
});

test("reject invalid labels, truncated/partial rows, bad dimensions, NaN and unnormalized vectors", () => {
  const sample = {text: "test"};
  for (const bad of [{...row([1, 0]), truncated: true}, row([1]), row([NaN, 0]),
    row([0, 0]), row([1, 0], 0), row([1, 0], 17)]) {
    expect(() => validate(bad, sample, model)).toThrow();
  }
  expect(() => corpus([{sentence1: "a", sentence2: "b", score: 2}])).toThrow("label");
  expect(() => corpus([{text: "a", pair: "b"}])).toThrow("input");
  expect(() => corpus([{text: ""}])).toThrow("input");
  expect(() => corpus([])).toThrow("empty");
});

test("classification changes, gold accuracy and true-by-predicted confusion", () => {
  const nli = {...model, task: "zero_shot", labels: ["yes", "no"]};
  const plan = corpus([{text: "a", pair: "b", label: 1}, {text: "d", pair: "e", label: "yes"}], nli);
  const ref = [row([1, 3]), row([0, -1])];
  expect(measure(nli, plan, [row([0, 0]), ref[1]], ref)).toMatchObject({
    changed: 1, accuracy: 0.5, confusion: [[1, 0], [1, 0]], labels: nli.labels
  });
  expect(() => corpus([{text: "a", pair: "b", label: "other"}], nli)).toThrow("label");
  expect(() => corpus([{text: "a", pair: "b", label: 0}, {text: "a", pair: "c"}], nli)).toThrow("label");
});

test("cache stability includes logits and entity scores even when decisions stay identical", () => {
  const nli = {...model, task: "zero_shot", labels: ["yes", "no"]};
  const plan = corpus([{text: "a", pair: "b"}], nli);
  const base = [row([1, 2])], variant = [row([1, 2.001])];
  expect(stability(nli, plan, base, base).changed_rows).toBe(0);
  expect(stability(nli, plan, variant, base)).toMatchObject({changed_rows: 1, labels_changed: 0});
  expect(measure(nli, plan, variant, base).changed).toBe(0);
  expect(() => stability(nli, plan, [row([1, 2], 3)], base)).toThrow("token");
  const ner = {...model, task: "ner", labels: ["O", "B-PER"]};
  const sample = corpus([{text: "李"}], ner);
  const entity = score => [{...row([]), entities: [{start: 0, end: 3, label: "PER", score}]}];
  expect(stability(ner, sample, entity(0.9), entity(1))).toMatchObject({changed_rows: 1, spans: {changed: 0, f1: 1}});
  expect(stability(ner, sample, [row([])], entity(1))).toMatchObject({changed_rows: 1, spans: {changed: 1, f1: 0}});
  expect(measure(ner, sample, entity(0.9), entity(1)).vs_rten.changed).toBe(0);
});

test("ranking compares query groups in source order with a stable first-place tie break", () => {
  const spec = {...model, task: "rerank", dimensions: 1};
  const plan = corpus([{text: "Q", pair: "B", score: 0}, {text: "R", pair: "other", score: 0},
    {text: "Q", pair: "A", score: 1}], spec);
  const reference = [row([1]), row([2]), row([3])];
  expect(measure(spec, plan, [row([3]), ...reference.slice(1)], reference)).toMatchObject({
    groups: 1, top1_changed: 1, positive_groups: 1, mrr: 0.5
  });
});

test("NER compares exact labelled spans, rejects mid-codepoint offsets and invalid confidence", () => {
  const spec = {...model, task: "ner", labels: ["O", "B-PER", "B-LOC"]};
  const span = {label: "PER", start: 4, end: 10};
  const sample = {text: "🚄李明", entities: [span]};
  const plan = corpus([sample], spec);
  const tagged = changes => ({...row([]), entities: [{...span, score: 0.9, ...changes}]});
  expect(measure(spec, plan, [tagged({label: "LOC"})], [tagged()])).toMatchObject({
    vs_rten: {changed: 1, matched: 0, f1: 0}, vs_labels: {predicted: 1, expected: 1, f1: 0}
  });
  for (const bad of [{start: 1}, {end: 8}, {label: "UNK"}, {score: 2}]) {
    expect(() => validate(tagged(bad), sample, spec)).toThrow("entity");
  }
});
