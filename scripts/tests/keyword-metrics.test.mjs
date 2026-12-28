import { expect, test } from "bun:test";
import { loadCorpus, measure, normalize, median, pairedF1 } from "../verify/keyword-metrics.mjs";

function paper(paper_id, document, extractive_keyphrases, abstractive_keyphrases, extra = {}) {
  return JSON.stringify({paper_id, document, extractive_keyphrases, abstractive_keyphrases, ...extra});
}

test("keyword normalization folds compatibility forms and preserves word and script boundaries", () => {
  expect(normalize(" ＡＩ–２０１９ / Café,  数据  科 学! ")).toBe("ai 2019 café 数据科学");
  expect(normalize("机器—学习 Ｒust-2 数据")).toBe("机器学习 rust 2 数据");
  expect(normalize("ﬁeld\tStudies")).toBe("field studies");
  expect(normalize("!!!")).toBe("");
});

test("CSL keeps only the source text in the request and deduplicates normalized labels per document", () => {
  const {documents, references} = loadCorpus("zh", [
    "to keywords\t研究数据 科学与ＡＩ-２。\t数据科学_数据 科学_ai 2_未提及__！",
    "to keywords\t另一篇\t数据科学",
  ].join("\r\n"));
  expect(documents).toEqual([
    {doc_id: "csl-1", raw_text: "研究数据 科学与ＡＩ-２。"},
    {doc_id: "csl-2", raw_text: "另一篇"},
  ]);
  expect(references.get("csl-1")).toEqual({
    all: new Set(["数据科学", "ai 2", "未提及"]), present: new Set(["数据科学", "ai 2"]),
  });
  expect(references.get("csl-2")).toEqual({all: new Set(["数据科学"]), present: new Set()});
});

test("Inspec restores PTB brackets and excludes annotations and metadata from model input", () => {
  const words = ["-LRB-", "A", "-RRB-", "-LSB-", "B", "-RSB-", "-LCB-", "C", "-RCB-", "x-LRB-y"];
  const record = paper("007", words, ["a", "Ａ"], ["A", "b", "hidden"], {
    doc_bio_tags: ["B"], other_metadata: {text: ["private"]}, keyword_field: "secret",
  });
  const {documents, references} = loadCorpus("en", record);
  expect(documents).toEqual([{doc_id: "inspec-007", raw_text: "( A ) [ B ] { C } x-LRB-y"}]);
  expect(loadCorpus("en", paper("007", words, ["c"], [])).documents).toEqual(documents);
  // B occurs literally, but Inspec classifies it as abstractive.
  expect(references.get("inspec-007")).toEqual({
    all: new Set(["a", "b", "hidden"]), present: new Set(["a"]),
  });
});

test("F1 uses fixed rank cutoffs, one hit per label and document-level macro averages", () => {
  const {references} = loadCorpus("en", [
    paper(1, ["Graph", "learning"], ["graph learning"], ["abstract", "data mining"]),
    paper(2, ["only"], ["only"], []),
    paper(3, ["span"], [], ["bridge"]),
  ].join("\n"));
  const scores = measure([
    {scope: "project", keyword: "only", rank: 1, score: 1},
    {doc_id: "inspec-1", keyword: "Graph-Learning", rank: 1, score: 1},
    {doc_id: "inspec-3", keyword: "bridge", rank: 1, score: 1},
    {doc_id: "inspec-1", keyword: "graph learning", rank: 2, score: 0.8},
    {doc_id: "inspec-1", keyword: "abstract", rank: 3, score: 0.7},
    {doc_id: "inspec-1", keyword: "data mining", rank: 4, score: 0.6},
  ], references, 3);
  expect(scores.docs).toBe(3);
  expect(scores.eligible).toBe(2);
  expect(scores.meanReturned).toBeCloseTo(4 / 3, 12);
  expect(scores.coverage).toBeCloseTo(2 / 3, 12);
  expect(scores.hitRate).toBeCloseTo(2 / 3, 12);
  expect(scores.precision).toBeCloseTo(1 / 3, 12);
  expect(scores.recall).toBeCloseTo((2 / 3 + 0 + 1) / 3, 12);
  expect(scores.f1).toBeCloseTo((4 / 6 + 0 + 2 / 4) / 3, 12);
  expect(scores.presentF1).toBeCloseTo((2 / 4 + 0) / 2, 12);
  expect(scores.lexicalOverlap).toBeCloseTo(1 / 3, 12);
  expect(scores.meanMaxCosine).toBeNull();
});

test("zero extractive labels and absent predictions have explicit denominators", () => {
  const {references} = loadCorpus("zh", "to keywords\t理论研究\t控制系统");
  expect(measure([], references, 5)).toEqual({
    docs: 1, eligible: 0, meanReturned: 0, coverage: 0, hitRate: 0,
    precision: 0, recall: 0, f1: 0, presentF1: null, lexicalOverlap: null, meanMaxCosine: null,
  });
});

test("coverage counts misses while hits require the entire normalized phrase", () => {
  const {references} = loadCorpus("en", [
    paper(1, ["Neural", "networks"], ["neural networks"], []),
    paper(2, ["Models"], ["models"], []),
  ].join("\n"));
  const scores = measure([
    {doc_id: "inspec-1", term: "networks", rank: 1, score: 1},
    {doc_id: "inspec-1", term: "neural network", rank: 2, score: 0.9},
    {doc_id: "inspec-2", term: "MODELS", rank: 1, score: 0.8},
  ], references, 5);
  expect(scores.coverage).toBe(1);
  expect(scores.hitRate).toBe(0.5);
  expect(scores.precision).toBeCloseTo(1 / 10, 12);
  expect(scores.f1).toBeCloseTo(1 / 6, 12);
  expect(scores.presentF1).toBeCloseTo(1 / 6, 12);
});

test("MMR redundancy pools within-document Jaccard pairs and excludes first-choice cosines", () => {
  const {references} = loadCorpus("zh", "to keywords\t数据\t数据\nto keywords\tgraph\tgraph");
  const rows = [
    ["csl-1", 1, "数据 data data", 0], ["csl-1", 2, "数DATA", 0.75],
    ["csl-1", 3, "数据 AI", -0.5], ["csl-1", 4, "ignored", 1],
    ["csl-2", 1, "Graph-NET", 0], ["csl-2", 2, "net graph graph", 0.125],
  ].map(([doc_id, rank, term, max_similarity]) => ({doc_id, rank, term, max_similarity, score: 0.5}));
  const scores = measure(rows, references, 3);
  expect(scores.lexicalOverlap).toBeCloseTo((2 / 3 + 1 / 2 + 1 / 4 + 1) / 4, 12);
  expect(scores.meanMaxCosine).toBeCloseTo((0.75 - 0.5 + 0.125) / 3, 12);
  const one = measure(rows, references, 1);
  expect(one.lexicalOverlap).toBeNull();
  expect(one.meanMaxCosine).toBeNull();
});

test("corpus errors and invalid ranked rows fail before aggregation", () => {
  const record = paper(1, ["word"], ["word"], []);
  expect(() => loadCorpus("en", record + "\n" + record)).toThrow();
  expect(() => loadCorpus("en", paper(1, ["word"], [], ["?!"]))).toThrow();
  expect(() => loadCorpus("zh", "to keywords\t正文\t标签\t额外列")).toThrow();
  const {references} = loadCorpus("en", record);
  const row = {doc_id: "inspec-1", term: "word", rank: 1, score: 1};
  for (const invalid of [{doc_id: "unknown"}, {rank: 2}, {score: NaN}, {score: Infinity}]) {
    expect(() => measure([{...row, ...invalid}], references, 5)).toThrow();
  }
  expect(() => measure([row, row], references, 5)).toThrow();
  expect(() => loadCorpus("en", paper(null, ["word"], ["word"], []))).toThrow();
  expect(() => measure([], new Map(), 5)).toThrow();
  for (const k of [0, 0.5, -2]) expect(() => measure([], references, k)).toThrow();
});

test("timings use the two central values and F1 comparisons pair by document id", () => {
  expect(median([4, 1, 3, 2])).toBe(2.5);
  expect(median([1, 90, 6])).toBe(6);
  expect(() => median([Infinity])).toThrow();
  const base = new Map([["a", 0.5], ["b", 0.25]]);
  const changed = new Map([["b", 0.75], ["a", 0]]);
  expect(pairedF1(changed, base)).toEqual({delta:0, normal95:[-0.98,0.98], improved:1, worsened:1});
  expect(() => pairedF1(base, new Map([["c", 0], ["b", 0]]))).toThrow();
});
