// Oracles for the local semantic node check. Never include a row in an error.
import { isDeepStrictEqual } from "node:util";
import { check } from "./acceptance.mjs";
import { cosine } from "./semantic-runner.mjs";

export function same(actual, expected, label) {
  check(isDeepStrictEqual(actual, expected), label + " differs from the expected output");
}

// Use an observed f32 value, so the sample exercises both sides of the filter
// and retaining a score exactly equal to its threshold.
export function cutoff(scores, label) {
  const values = [...new Set(scores.map(Math.fround))].sort((a, b) => a - b);
  check(scores.every(Number.isFinite) && values.length >= 2 && values.every(Number.isFinite),
    label + " needs distinct finite scores");
  return values[Math.floor(values.length / 2)];
}

// Validate the entire unfiltered graph against exported vectors. Use the
// verified model scores (f32) for ties and threshold decisions, not JS doubles.
export function graphOracle(embedding, pairs) {
  const vectors = embedding.map(row => JSON.parse(row.vector));
  const ids = new Map(embedding.map((row, i) => [row.doc_id, i]));
  const lists = vectors.map(() => new Map());
  let maxError = 0;
  for (const row of pairs) {
    const a = ids.get(row.source_doc_id), b = ids.get(row.target_doc_id);
    check(a < b && !lists[a].has(b), "duplicate, reversed or unknown pair");
    maxError = Math.max(maxError, Math.abs(cosine(vectors[a], vectors[b]) - row.similarity));
    lists[a].set(b, row.similarity);
    lists[b].set(a, row.similarity);
  }
  check(maxError < 1e-6 && lists.every(list => list.size === vectors.length - 1), "incomplete or inaccurate graph");
  const ranks = lists.map(list => new Map([...list].sort(([i, a], [j, b]) => b - a || i - j)
    .map(([j], i) => [j, i + 1])));
  const key = row => JSON.stringify([row.source_doc_id, row.target_doc_id]);
  function verify(rows, limit, threshold) {
    const expected = new Map();
    for (const row of pairs) {
      const a = ids.get(row.source_doc_id), b = ids.get(row.target_doc_id);
      const left = ranks[a].get(b), right = ranks[b].get(a);
      if (Math.fround(row.similarity) < Math.fround(threshold) || Math.min(left, right) > limit) continue;
      expected.set(key(row), {...row, source_rank: left <= limit ? left : null, target_rank: right <= limit ? right : null});
    }
    check(rows.length === expected.size, "wrong pair count");
    same(new Map(rows.map(row => [key(row), row])), expected, "directed top-K union");
  }
  verify(pairs, vectors.length, -1);
  return {verify, maxError};
}

export function searchRows(rows, limit, threshold) {
  return rows.filter(row => Math.fround(row.similarity) >= Math.fround(threshold)).slice(0, limit)
    .map((row, i) => ({...row, rank: i + 1}));
}

// One iteration may already give the final partition. Check the actual
// centroids, scores and membership counts in both runs without requiring churn.
export function verifyClusters({semantic_embedding: embedding, semantic_clusters: rows, semantic_projection: points}) {
  const vectors = new Map(embedding.map(r => [r.doc_id, JSON.parse(r.vector)]));
  same(rows.map(r => r.doc_id), [...vectors.keys()], "cluster coverage");
  same(points.map(r => [r.doc_id, r.cluster_id]), rows.map(r => [r.doc_id, r.cluster_id]), "map clusters");
  for (const group of Map.groupBy(rows, r => r.cluster_id).values()) {
    const center = Array(vectors.get(group[0].doc_id).length).fill(0);
    for (const row of group) vectors.get(row.doc_id).forEach((value, i) => { center[i] += value; });
    const representatives = group.filter(r => r.representative);
    check(representatives.length === 1 && group.every(r => r.size === group.length &&
      r.similarity <= representatives[0].similarity &&
      Math.abs(r.similarity - cosine(vectors.get(r.doc_id), center)) < 1e-5), "cluster centroid or representative");
  }
}

const decisions = [
  ["semantic_sentiment", "sentiment", r => Math.max(r.positive_score, r.negative_score)],
  ["semantic_zero_shot", "label", r => r.score],
  ["semantic_stance", "stance", r => Math.max(r.entailment, r.neutral, r.contradiction)]
];

export function classificationFilters(tables) {
  const entities = tables.semantic_ner;
  const types = [...new Set(entities.map(r => r.entity_type))];
  const scores = type => entities.filter(r => r.entity_type === type).map(r => r.score);
  check(types.every(t => ["PER", "ORG", "LOC", "MISC"].includes(t)), "unknown entity type");
  const type = types.find(t => new Set(scores(t).map(Math.fround)).size >= 2);
  check(types.length > 1 && type, "need two entity types, one with distinct scores, in the Chinese sample");
  const filters = {entity_types: [type], ner_min_confidence: cutoff(scores(type), "entities")};
  for (const [key, , score] of decisions) {
    filters[key.slice("semantic_".length) + "_min_confidence"] = cutoff(tables[key].map(score), key);
  }
  return filters;
}

export function verifyClassification(before, {tables, details}, filters) {
  const pending = {};
  for (const [key, field, score] of decisions) {
    const min = filters[key.slice("semantic_".length) + "_min_confidence"];
    const below = r => Math.fround(score(r)) < min;
    const expected = before[key].map(r => below(r) ? {...r, [field]: "待确认"} : r);
    same(tables[key], expected, key + " labels and original scores");
    pending[key] = before[key].filter(below).length;
    same(details[key].low_confidence, pending[key], key + " audit");
  }
  const selected = before.semantic_ner.filter(r => filters.entity_types.includes(r.entity_type));
  const kept = selected.filter(r => Math.fround(r.score) >= filters.ner_min_confidence);
  same(tables.semantic_ner, kept, "NER type, score and offsets");
  const excluded = before.semantic_ner.length - selected.length, low = selected.length - kept.length;
  same(details.semantic_ner.entity_types, filters.entity_types, "NER types");
  same(details.semantic_ner.excluded_types, excluded, "NER type exclusions");
  same(details.semantic_ner.low_confidence, low, "NER low confidence count");
  return {filters, pending, entities: {excluded, low, retained: kept.length}};
}
