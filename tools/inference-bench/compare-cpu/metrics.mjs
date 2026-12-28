import { check } from "../../../scripts/verify/acceptance.mjs";
import { spanKey, spans } from "./corpus.mjs";

const ratio = (n, d) => d ? n / d : null;
const winner = values => values.indexOf(Math.max(...values));

// At equal scores count half a win for each positive-negative pair.
export function auc(scores, gold) {
  check(scores.length === gold.length && scores.every(Number.isFinite) &&
    gold.every(x => x === 0 || x === 1), "invalid scores or labels");
  const indices = scores.map((_, i) => i).sort((a, b) => scores[a] - scores[b]);
  let negative = 0, wins = 0;
  for (let i = 0; i < indices.length;) {
    let j = i, pos = 0;
    while (j < indices.length && scores[indices[j]] === scores[indices[i]]) pos += gold[indices[j++]];
    const neg = j - i - pos;
    wins += pos * (negative + neg / 2);
    negative += neg;
    i = j;
  }
  return ratio(wins, negative * (gold.length - negative));
}

function dot(a, b) {
  let sum = 0;
  for (let i = 0; i < a.length; i++) sum += a[i] * b[i];
  return sum;
}

export function validate(row, item, model) {
  check(row && row.truncated === false && Number.isSafeInteger(row.tokens) &&
    row.tokens > 0 && row.tokens <= model.max_tokens, "truncated input or invalid token count");
  check(Array.isArray(row.values) && row.values.every(Number.isFinite), "invalid values");
  const entities = row.entities === undefined ? [] : row.entities;
  if (model.task === "ner") {
    check(row.values.length === 0, "unexpected NER logits");
    return spans(item.text, entities, model, true);
  }
  check(Array.isArray(entities) && entities.length === 0 && row.values.length === model.dimensions,
    "invalid output dimensions");
  if (model.task === "embedding") {
    const norm = Math.sqrt(dot(row.values, row.values));
    check(Math.abs(norm - 1) <= 1e-5, "invalid L2 norm");
    return row.values.map(x => x / norm);
  }
  return row.values;
}

// Keep only the ranks of the original pairs. In an aligned bilingual corpus
// the same score matrix also gives the reverse direction, without re-encoding.
function retrieval(vectors, gold) {
  const scores = gold.map((_, i) => dot(vectors[2 * i], vectors[2 * i + 1]));
  const positive = gold.reduce((a, v) => a + v, 0);
  const left = gold.slice(), right = gold.slice();
  for (const [i, relevant] of gold.entries()) {
    if (!relevant) continue;
    for (let j = 0; j < gold.length; j++) {
      if (i === j) continue;
      const s = dot(vectors[i * 2], vectors[j * 2 + 1]);
      if (s > scores[i] || (s === scores[i] && j < i)) left[i]++;
      if (positive === gold.length && (s > scores[j] || (s === scores[j] && i < j))) right[j]++;
    }
  }
  const hits = ranks => ranks.filter(rank => rank === 1).length;
  const summary = ranks => ({
    hits_at_1: hits(ranks), hits_at_5: ranks.filter(rank => rank <= 5).length,
    mrr: ranks.reduce((sum, rank) => sum + 1 / rank, 0) / ranks.length
  });
  const result = {auc: auc(scores, gold), positives: positive, hits_at_1: hits(left)};
  if (positive === gold.length) Object.assign(result, summary(left), {reverse: summary(right)});
  return result;
}

function embeddings(vectors, reference, corpus) {
  const cosines = vectors.map((v, i) => vectors === reference ? 1 : Math.min(1, Math.max(-1, dot(v, reference[i]))));
  const result = {
    mean_cosine: cosines.reduce((a, b) => a + b) / vectors.length,
    min_cosine: Math.min(...cosines)
  };
  if (corpus.paired) Object.assign(result, retrieval(vectors, corpus.gold));
  return result;
}

function classification(vectors, reference, gold, model) {
  const predicted = vectors.map(winner);
  const changed = predicted.filter((v, i) => v !== winner(reference[i])).length;
  if (!gold.length) return {changed, labels: model.labels,
    predictions: model.labels.map((_, i) => predicted.filter(v => v === i).length)};
  const confusion = model.labels.map(() => model.labels.map(() => 0));
  for (const [i, label] of gold.entries()) confusion[label][predicted[i]]++;
  return {changed, labels: model.labels, confusion,
    accuracy: predicted.filter((v, i) => v === gold[i]).length / gold.length};
}

function rerank(scores, reference, {items, gold}) {
  const queries = new Map();
  for (const [i, {text}] of items.entries()) {
    if (!queries.has(text)) queries.set(text, []);
    queries.get(text).push(i);
  }
  let groups = 0, changed = 0, positives = 0, sum = 0;
  for (const ids of queries.values()) {
    if (ids.length < 2) continue;
    groups++;
    const ranked = ids.slice().sort((a, b) => scores[b] - scores[a]);
    if (ranked[0] !== ids[winner(ids.map(i => reference[i]))]) changed++;
    const first = ranked.findIndex(i => gold[i] === 1);
    if (first >= 0) {
      positives++;
      sum += 1 / (first + 1);
    }
  }
  check(groups > 0, "reranking requires a query with multiple candidates");
  return {groups, top1_changed: changed, ...(gold.length ? {positive_groups: positives, mrr: ratio(sum, positives)} : {})};
}

function overlap(rows, gold) {
  let predicted = 0, expected = 0, matched = 0, changed = 0;
  for (const [i, row] of rows.entries()) {
    let common = 0;
    for (const span of row) if (gold[i].has(span)) common++;
    if (common !== row.size || common !== gold[i].size) changed++;
    matched += common;
    predicted += row.size;
    expected += gold[i].size;
  }
  return {predicted, expected, matched, changed, f1: ratio(2 * matched, predicted + expected)};
}

function scoreDrift(rows, base) {
  let worst = null;
  for (const [i, row] of rows.entries()) {
    const expected = new Map((base[i].entities ?? []).map(e => [spanKey(e), e.score]));
    for (const entity of row.entities ?? []) {
      const prior = expected.get(spanKey(entity));
      if (prior !== undefined) worst = Math.max(worst ?? 0, Math.abs(entity.score - prior));
    }
  }
  return worst;
}

// The reference comes from this same backend with the requested parameters.
// A difference can matter to a per-row cache even if the top label is stable.
export function stability(model, corpus, rows, reference) {
  const {values, ref, maxAbs} = compareRows(model, corpus, rows, reference);
  let changed = 0;
  for (const [i, row] of rows.entries()) {
    const prior = reference[i];
    const a = row.entities ?? [], b = prior.entities ?? [];
    if (row.values.some((x, j) => x !== prior.values[j]) || a.length !== b.length ||
      a.some((e, j) => e.start !== b[j].start || e.end !== b[j].end ||
        e.label !== b[j].label || e.score !== b[j].score)) changed++;
  }
  if (model.task === "ner") return {changed_rows: changed, spans: overlap(values, ref)};
  const result = {changed_rows: changed, max_abs: maxAbs};
  if (model.task === "embedding") return {...result, ...embeddings(values, ref, {paired: false})};
  if (model.task === "rerank") {
    const {top1_changed} = rerank(values.map(v => v[0]), ref.map(v => v[0]), corpus);
    return {...result, top1_changed};
  }
  return {...result, labels_changed: values.filter((v, i) => winner(v) !== winner(ref[i])).length};
}

function compareRows(model, corpus, rows, base) {
  check(rows.length === corpus.items.length && base.length === rows.length, "incomplete prediction set");
  let maxAbs = 0, maxNormError = 0, tokens = 0;
  const values = rows.map((row, i) => {
    const validated = validate(row, corpus.items[i], model);
    check(row.tokens === base[i].tokens, "per-row token counts differ");
    tokens += row.tokens;
    for (const [j, v] of row.values.entries()) maxAbs = Math.max(maxAbs, Math.abs(v - base[i].values[j]));
    if (model.task === "embedding")
      maxNormError = Math.max(maxNormError, Math.abs(1 - Math.sqrt(dot(row.values, row.values))));
    return validated;
  });
  const ref = base === rows ? values : base.map((row, i) => validate(row, corpus.items[i], model));
  return {values, ref, maxAbs, maxNormError, tokens};
}

export function measure(model, corpus, rows, base = rows) {
  const {values, ref, maxAbs, maxNormError, tokens} = compareRows(model, corpus, rows, base);
  if (model.task === "ner") return {tokens, vs_rten: overlap(values, ref), max_matched_score_delta: scoreDrift(rows, base),
    ...(corpus.gold.length ? {vs_labels: overlap(values, corpus.gold)} : {})};
  const result = {tokens, max_abs_vs_rten: maxAbs};
  if (model.task === "embedding") return {...result, max_norm_error: maxNormError, ...embeddings(values, ref, corpus)};
  if (model.task === "rerank") return {...result,
    ...rerank(values.map(v => v[0]), ref.map(v => v[0]), corpus)};
  return {...result, ...classification(values, ref, corpus.gold, model)};
}
