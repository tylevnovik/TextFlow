// Optional, local-only selection for the published benchmark inputs.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { check, digest, root, saveReport } from "../../../scripts/verify/acceptance.mjs";
import { parseCorpus } from "./corpus.mjs";

const text = s => typeof s === "string" && s.trim();

function order(rows, dataset) {
  const hashes = rows.map((_, i) => digest(`textflow-v1/${dataset}/${i}`));
  return rows.map((_, i) => i).sort((a, b) => hashes[a] < hashes[b] ? -1 : hashes[a] > hashes[b] ? 1 : 0);
}

export function chinese(atec, lcqmc, counts = [128, 1024]) {
  const groups = new Map(), selections = counts.map(() => []);
  for (const [name, rows] of [["atec", atec], ["lcqmc", lcqmc]]) {
    check(rows.length >= Math.max(...counts), "not enough sentence pairs");
    const indices = order(rows, name);
    const pairs = rows.map(({sentence1, sentence2, score}) => {
      check(text(sentence1) && text(sentence2) && (score === 0 || score === 1), "invalid pair");
      if (!groups.has(sentence1)) groups.set(sentence1, []);
      groups.get(sentence1).push({text: sentence1, pair: sentence2, score});
      return {sentence1, sentence2, score};
    });
    counts.forEach((n, i) => selections[i].push(...indices.slice(0, n).map(j => pairs[j])));
  }
  const rerank = [...groups.values()].filter(group => group.some(r => r.score !== group[0].score)).flat();
  return {rerank, ...Object.fromEntries(counts.map((n, i) => ["pairs-" + 2 * n, selections[i]]))};
}

export function bilingual(zh, en, n = 512) {
  check(zh.length === en.length && zh.length >= n, "XNLI languages have different lengths or too few rows");
  const left = new Map(), right = new Map();
  const pairs = [], indices = order(zh, "xnli");
  for (const i of indices) {
    const a = zh[i].premise, b = en[i].premise;
    check(text(a) && text(b) && text(zh[i].hypothesis) && text(en[i].hypothesis) &&
      [0, 1, 2].includes(zh[i].label) && zh[i].label === en[i].label, "unaligned XNLI rows");
    if (left.has(a) || right.has(b)) {
      check(left.get(a) === b && right.get(b) === a, "inconsistent XNLI translations");
    } else {
      left.set(a, b);
      right.set(b, a);
      if (pairs.length < n) pairs.push({sentence1: a, sentence2: b, score: 1});
    }
  }
  check(pairs.length === n, "not enough distinct XNLI premises");
  const nli = rows => indices.slice(0, n).map(i => ({
    text: rows[i].premise, pair: rows[i].hypothesis, label: rows[i].label
  }));
  return {"xnli-zh": nli(zh), "xnli-en": nli(en), parallel: pairs};
}

export function paragraphs(rows, count = 64) {
  const sources = [];
  for (const row of rows) {
    check(text(row.id) || Number.isSafeInteger(row.id), "invalid paragraph ID");
    if (!text(row.text)) continue;
    const n = Array.from(row.text).length;
    if (n >= 100 && n <= 180) sources.push({key: digest(String(row.id)), text: row.text});
  }
  check(sources.length >= count, "not enough paragraphs");
  sources.sort((a, b) => a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
  return sources.slice(0, count).map(({text}) => ({text}));
}

function main() {
  const {values} = parseArgs({options: {source: {type: "string"}, output: {type: "string"}}});
  check(values.source && values.output, "expected --source <directory> --output <new directory>");
  const output = path.resolve(values.output);
  const relative = path.relative(fs.realpathSync(root), fs.realpathSync(path.dirname(output)));
  check(relative === ".." || relative.startsWith(".." + path.sep) || path.isAbsolute(relative),
    "create the local samples outside this repository");
  const manifest = {sources: {}, samples: {}};
  function read(name) {
    const filename = path.join(values.source, name + ".jsonl");
    check(fs.statSync(filename).size <= 32 << 20, "prefilter long documents to 100–180 characters");
    const bytes = fs.readFileSync(filename);
    const rows = parseCorpus(bytes);
    manifest.sources[name] = {rows: rows.length, sha256: digest(bytes)};
    return rows;
  }
  const samples = {...chinese(read("atec"), read("lcqmc")),
    ...bilingual(read("xnli-zh"), read("xnli-en")), t2: paragraphs(read("t2"))};
  fs.mkdirSync(output, {mode: 0o700});
  for (const [name, rows] of Object.entries(samples)) {
    const bytes = rows.map(r => JSON.stringify(r)).join("\n") + "\n";
    fs.writeFileSync(path.join(output, name + ".jsonl"), bytes, {flag: "wx", mode: 0o600});
    manifest.samples[name] = {rows: rows.length, sha256: digest(bytes)};
  }
  saveReport(path.join(output, "manifest.json"), manifest);
  console.log(JSON.stringify(manifest, null, 2));
}

if (import.meta.main) main();
