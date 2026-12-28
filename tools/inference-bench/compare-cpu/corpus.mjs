// Prepare the request once. All backends see exactly these frames in this order.
import { check, digest, utf8 } from "../../../scripts/verify/acceptance.mjs";

const has = Object.hasOwn;
const text = value => typeof value === "string" && value.trim() && Buffer.byteLength(value) <= 256 * 1024;
const length = s => Array.from(s).length;
export const spanKey = e => [e.start, e.end, e.label].join("/");

export function spans(source, entities, model, prediction) {
  check(Array.isArray(entities), "expected an entity list");
  const bytes = Buffer.from(source);
  const boundary = n => Number.isInteger(n) && n >= 0 && n <= bytes.length &&
    (n === bytes.length || (bytes[n] & 0xc0) !== 0x80);
  const result = new Set();
  for (const entity of entities) {
    const {label, start, end, score} = entity;
    check(typeof label === "string" && model.labels.includes("B-" + label) &&
      boundary(start) && boundary(end) && start < end, "invalid entity label or UTF-8 byte range");
    if (prediction) check(Number.isFinite(score) && score >= 0 && score <= 1, "invalid entity score");
    result.add(spanKey(entity));
  }
  check(result.size === entities.length, "duplicate entity");
  return result;
}

export function parseCorpus(bytes) {
  const raw = utf8(bytes).trim();
  try {
    return raw.startsWith("[") ? JSON.parse(raw) : raw.split(/\r?\n/).filter(s => s.trim()).map(s => JSON.parse(s));
  } catch {
    throw new Error("expected a UTF-8 JSON array or JSONL corpus");
  }
}

// Keep each logical batch byte-for-byte within the request. The last
// non-embedding request may fall back to the original one-batch frame.
export function grouped(plan, model, size) {
  check(Number.isInteger(size) && size > 0 && size <= 8 && size * plan.batch <= 128,
    "invalid group size");
  const compact = model.task === "embedding";
  const batches = utf8(plan.input).trimEnd().split("\n");
  const frames = [];
  for (let i = 0; i < batches.length; i += size) {
    const slice = batches.slice(i, i + size);
    const group = '{"batches":[' + slice.join(",") + ']}';
    const frame = compact ? '{"vectors":' + group + '}' : slice.length === 1 ? slice[0] : group;
    check(Buffer.byteLength(frame) <= 16 << 20, "request exceeds frame limit");
    frames.push(frame);
  }
  const input = Buffer.from(frames.join("\n") + "\n");
  return {...plan, input, group: size, compact: compact ? model.dimensions : 0,
    metadata: {...plan.metadata, frames: frames.length, frames_sha256: digest(input)}};
}

export function prepare(bytes, model, batch, order) {
  check(Number.isInteger(batch) && batch >= 1 && batch <= 64, "invalid batch size");
  check(order === "source" || order === "length", "invalid order");
  const records = parseCorpus(bytes);
  const {task} = model;
  const paired = task === "embedding" && !!records[0] && has(records[0], "sentence1");
  const field = paired || task === "rerank" ? "score" : task === "ner" ? "entities" : "label";
  const labelled = !!records[0] && has(records[0], field);
  const items = [], gold = [];
  check(records.length > 0 && records.length * (paired ? 2 : 1) <= (task === "embedding" ? 4096 : 20000),
    "empty or oversized corpus");
  for (const [i, row] of records.entries()) {
    const issue = "invalid input or label at record " + (i + 1);
    check(row && typeof row === "object" && !Array.isArray(row) && has(row, field) === labelled, issue);
    check(["label", "score", "entities"].every(key => key === field || !has(row, key)), issue);
    check(!has(row, "query") || (task === "embedding" && typeof row.query === "boolean"), issue);
    if (paired) {
      check(text(row.sentence1) && text(row.sentence2) && !has(row, "text") && !has(row, "pair") && labelled, issue);
      items.push({text: row.sentence1, query: row.query ?? false}, {text: row.sentence2});
    } else {
      const needsPair = task === "zero_shot" || task === "rerank";
      check(text(row.text) && !has(row, "sentence1") && !has(row, "sentence2") &&
        (needsPair ? text(row.pair) : !has(row, "pair")), issue);
      items.push(needsPair ? {text: row.text, pair: row.pair} : {text: row.text, query: row.query ?? false});
    }
    if (labelled) {
      if (field === "score") {
        check(row.score === 0 || row.score === 1, issue);
        gold.push(row.score);
      } else if (field === "entities") {
        gold.push(spans(row.text, row.entities, model, false));
      } else {
        const id = typeof row.label === "string" ? model.labels.indexOf(row.label) : row.label;
        check(task !== "embedding" && Number.isInteger(id) && id >= 0 && id < model.dimensions, issue);
        gold.push(id);
      }
    }
  }
  const indices = items.map((_, i) => i);
  if (order === "length") {
    const lengths = items.map(item => length(item.text) + length(item.pair ?? ""));
    indices.sort((a, b) => lengths[a] - lengths[b]);
  }
  const frames = [];
  for (let i = 0; i < items.length; i += batch) {
    const frame = JSON.stringify({items: indices.slice(i, i + batch).map(j => items[j])});
    check(Buffer.byteLength(frame) <= 16 << 20, "request exceeds frame limit");
    frames.push(frame);
  }
  const input = Buffer.from(frames.join("\n") + "\n");
  return {items, indices, gold, paired, batch, input, metadata: {
    corpus_sha256: digest(bytes), frames_sha256: digest(input), records: records.length, inputs: items.length,
    batch, batches: frames.length, order, labelled
  }};
}
