import { expect, test } from "bun:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { summarize } from "../summarize-keywords.mjs";
import { csvRows, root, saveReport, withScratch } from "../verify/acceptance.mjs";

const sha = "a".repeat(64);
const rows = (...reports) => csvRows(Buffer.from(summarize(reports)));
const stats = (engineMs, wallMs, computePeakKiB) => ({engineMs, wallMs, computePeakKiB});
function quality() {
  const at5 = {docs: 2, eligible: 1, f1: 0.2, precision: 0.25, recall: 0.3, coverage: 0.5,
    meanReturned: 2, presentF1: 0.4, lexicalOverlap: 0.1, meanMaxCosine: null};
  return {at5, at10: {...at5, f1: 0.15}, hash: sha};
}

function lexical() {
  const times = {singles: [stats(3, 4, 9), stats(2, 7, 7)], trials: [stats(2, 6, null), stats(1, 2, null)]};
  const runs = {
    tfidf: {...quality(), ...times},
    yake: {...quality(), ...times, pairedAt10: {delta: 0, normal95: [-0.1, 0.1], improved: 1, worsened: 1}},
    dice: {...times, pairs: 1, hash: sha},
  };
  return {mode: "lexical", minLength: 1, candidates: 16, threads: 4, lexicalRepeats: 2, exeSha256: sha,
    corpora: {zh: {docs: 2, tokenCount: 32, sha, labels: {all: 4, present: 1}, runs}}};
}

function semantic() {
  const report = lexical();
  report.mode = "semantic";
  report.embedding = {model: "multilingual-e5-small", precision: "int8", model_sha256: sha,
    engine: "rten/0.28.0", revision: "b".repeat(40)};
  const runs = report.corpora.zh.runs = {};
  for (const [name, lambda] of Object.entries({cold: null, warm: null, control: 1, mmr: 0.7, mmr50: 0.5, mmr85: 0.85})) {
    const cold = name === "cold";
    const row = runs["keybert_" + name] = {...quality(), lambda,
      stats: stats(cold ? 92 : 4, cold ? 120 : 8, 200), inferred: cold ? 16 : 0, hits: cold ? 0 : 16};
    if (!cold) row.pairedAt10 = {delta: 0, normal95: [0, 0], improved: 0, worsened: 0};
    if (lambda != null) row.at10.meanMaxCosine = -0.125;
  }
  return report;
}

test("lexical and similarity timings use individual samples and preserve empty cells", () => {
  const result = rows(lexical());
  expect(result.length).toBe(3);
  expect(result.find(r => r.method === "tfidf")).toMatchObject({
    corpus: "CSL", docs: "2", sourceSha256: sha, exeSha256: sha, tableSha256: sha,
    singleEngineMedianMs: "2.5", multiEngineMedianMs: "1.5", singleWallMedianMs: "5.5", multiWallMedianMs: "4",
    singlePeakKiB: "9", peakKiB: "", pairedBaseline: "", presentLabels: "1", eligible: "1",
    f1At5: "0.2", f1At10: "0.15", coverage: "0.5", meanMaxCosineAt10: "", lexicalOverlapAt10: "0.1",
  });
  expect(result.find(r => r.method === "yake")).toMatchObject({
    pairedBaseline: "tfidf", deltaF1At10: "0", normal95Low: "-0.1", normal95High: "0.1",
  });
  expect(result.find(r => r.method === "dice")).toMatchObject({
    pairs: "1", f1At5: "", f1At10: "", coverage: "", pairedBaseline: "", engineMs: "", model: "",
  });
});

test("cache state, control, MMR lambda and all candidate/length combinations remain distinct", () => {
  const reports = [1, 2].flatMap(minLength => [16, 32].map(candidates => ({...semantic(), minLength, candidates})));
  const result = rows(...reports);
  expect(result.length).toBe(24);
  expect(summarize(reports)).toBe(summarize([...reports].reverse()));
  expect(result.find(r => r.run === "keybert_cold")).toMatchObject({
    engine: "rten/0.28.0", modelSha256: sha, cache: "cold", lambda: "", hits: "0", engineMs: "92",
    wallMs: "120", peakKiB: "200", singleEngineMedianMs: "", multiEngineMedianMs: "",
  });
  expect(result.find(r => r.run === "keybert_warm")).toMatchObject({
    method: "keybert", cache: "warm", lambda: "", inferred: "0", hits: "16", engineMs: "4", wallMs: "8",
  });
  expect(result.find(r => r.run === "keybert_control")).toMatchObject({
    pairedBaseline: "keybert_cold", lambda: "1", meanMaxCosineAt10: "-0.125", normal95Low: "0",
  });
  expect(result.find(r => r.run === "keybert_mmr85").lambda).toBe("0.85");
});

test("only active settings distinguish runs in a mixed report", () => {
  const combined = semantic();
  combined.mode = "all";
  Object.assign(combined.corpora.zh.runs, lexical().corpora.zh.runs);
  const result = rows(combined);
  expect(result.length).toBe(9);
  for (const row of result) {
    expect(row.candidates).toBe(row.model ? "16" : "");
    expect(row.lexicalRepeats).toBe(row.model ? "" : "2");
  }
  const differentPool = {...lexical(), candidates: 32};
  const differentRepeats = {...semantic(), lexicalRepeats: 5};
  expect(summarize([differentPool])).toBe(summarize([lexical()]));
  expect(summarize([differentRepeats])).toBe(summarize([semantic()]));
  expect(() => summarize([combined, differentPool])).toThrow("duplicate");
  expect(() => summarize([combined, differentRepeats])).toThrow("duplicate");
});

test("comparisons need the corresponding baseline in the same corpus and experiment", () => {
  const otherLanguage = lexical();
  otherLanguage.corpora.en = lexical().corpora.zh;
  delete otherLanguage.corpora.en.runs.tfidf;
  expect(() => summarize([otherLanguage])).toThrow("baseline");
  const otherPool = {...semantic(), candidates: 32};
  delete otherPool.corpora.zh.runs.keybert_cold;
  expect(() => summarize([semantic(), otherPool])).toThrow("baseline");
  const otherMethod = semantic();
  const runs = otherMethod.corpora.zh.runs;
  runs.embedrank_cold = runs.keybert_cold;
  delete runs.keybert_cold;
  expect(() => summarize([otherMethod])).toThrow("baseline");
  for (const mutate of [
    r => { delete r.yake.pairedAt10; },
    r => { r.tfidf.pairedAt10 = r.yake.pairedAt10; },
    r => { r.yake.at10.eligible = 2; },
    r => { r.yake.pairedAt10.delta = 0.02; },
  ]) {
    const report = lexical();
    mutate(report.corpora.zh.runs);
    expect(() => summarize([report])).toThrow("baseline");
  }
});

test("a nonzero paired difference tolerates summation error and arbitrary run order", () => {
  const report = semantic();
  const {keybert_cold, keybert_mmr} = report.corpora.zh.runs;
  keybert_mmr.at10.f1 = 0.1;
  keybert_mmr.pairedAt10 = {delta: -0.05, normal95: [-0.1, 0], improved: 0, worsened: 1};
  report.corpora.zh.runs = {keybert_mmr, keybert_cold};
  expect(rows(report).find(r => r.run === "keybert_mmr")).toMatchObject({
    pairedBaseline: "keybert_cold", deltaF1At10: "-0.05",
  });
  keybert_mmr.at10.f1 = 0.2;
  expect(() => summarize([report])).toThrow("baseline");
});

test("private fields cannot add columns, replace validated cells or leak into the CSV", () => {
  const report = semantic(), corpus = report.corpora.zh, run = corpus.runs.keybert_cold;
  const before = summarize([report]);
  const secret = '=HYPERLINK("C:\\Users\\private")\n正文,标签';
  report.host = {cpu: secret};
  report.columns = ["raw_text", secret];
  corpus.file = secret;
  corpus.documents = [{raw_text: secret}];
  run.stats.note = run.at10.keyword = run.tableSha256 = run[secret] = secret;
  expect(summarize([report])).toBe(before);
  for (const field of ["model", "precision", "engine", "model_sha256", "revision"]) {
    expect(() => summarize([{...report, embedding: {...report.embedding, [field]: secret}}])).toThrow();
  }
  for (const mutate of [
    r => { r.corpora.zh.runs[secret] = run; },
    r => { r.corpora[secret] = corpus; },
    r => { r.corpora.zh.runs.keybert_warm.stats.wallMs = secret; },
    r => { r.corpora.zh.runs.keybert_cold.at10.f1 = secret; },
  ]) {
    const invalid = semantic();
    mutate(invalid);
    expect(() => summarize([invalid])).toThrow();
  }
});

test("rejects duplicate configurations, malformed metrics, hashes and timing samples", () => {
  const changed = lexical();
  changed.corpora.zh.runs.tfidf.hash = "b".repeat(64);
  expect(() => summarize([lexical(), changed])).toThrow("duplicate");
  expect(() => summarize([])).toThrow();
  for (const mutate of [
    r => { r.mode = "semantic"; },
    r => { r.corpora = {}; },
    r => { r.minLength = 0; },
    r => { r.exeSha256 = "short"; },
    r => { r.corpora.zh.runs.dice.trials = []; },
    r => { r.corpora.zh.runs.yake.pairedAt10.normal95 = [0.5, -0.5]; },
    r => { r.corpora.zh.runs.tfidf.at10.docs = 3; },
    r => { r.corpora.zh.runs.tfidf.at5.recall = 1.1; },
    r => { r.corpora.zh.runs.tfidf.singles[0].engineMs = Infinity; },
  ]) {
    const invalid = lexical();
    mutate(invalid);
    expect(() => summarize([invalid])).toThrow();
  }
  const invalid = semantic();
  invalid.corpora.zh.runs.keybert_mmr.lambda = 0.85;
  expect(() => summarize([invalid])).toThrow("lambda");
});

test("CLI validates all inputs before writing and never overwrites a report", () => {
  withScratch(os.tmpdir(), "tf-summary-", home => {
    const file = path.join(home, "input.json"), out = path.join(home, "new", "summary.csv");
    saveReport(file, lexical());
    const run = (...inputs) => Bun.spawnSync({
      cmd: [process.execPath, path.join(root, "scripts/summarize-keywords.mjs"), "--out", out, ...inputs],
      cwd: home, windowsHide: true, stdout: "pipe", stderr: "pipe", timeout: 15000,
    });
    expect(run(file, file).success).toBe(false);
    expect(fs.existsSync(out)).toBe(false);
    expect(run(file).success).toBe(true);
    expect(run(file).success).toBe(false);
    expect(fs.readFileSync(out, "utf8")).toBe(summarize([lexical()]));
  });
}, 60000);
