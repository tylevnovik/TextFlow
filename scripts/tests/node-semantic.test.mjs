import { expect, test } from "bun:test";
import { classificationFilters, cutoff, graphOracle, searchRows, verifyClassification, verifyClusters } from "../verify/node-semantic.mjs";

test("hybrid search thresholds cosine before limiting and keeps upstream ranks", () => {
  const rows = [0.25, 0.5, 0.9, 0.6].map((similarity, i) => ({
    similarity, rank: i + 1, score: 0.03 - i / 1000, semantic_rank: [4, 3, 1, 2][i]
  }));
  expect(searchRows(rows, 2, 0.5)).toEqual([{...rows[1], rank: 1}, {...rows[2], rank: 2}]);
  expect(searchRows(rows, 2, 1)).toEqual([]);
  expect(cutoff([0.1, 0.1, 0.5, 0.8], "sample")).toBe(0.5);
  expect(() => cutoff([0.5, 0.5], "flat")).toThrow("distinct");
  expect(() => cutoff([NaN, 0], "bad")).toThrow("finite");
  expect(() => cutoff([null, 1], "bad")).toThrow("finite");
  expect(searchRows([{similarity: 0.6}], 1, Math.fround(0.6))).toHaveLength(1);
});

test("cluster checks recompute centroid scores and require one representative per group", () => {
  const semantic_embedding = [[1, 0], [0, 1]].map((v, i) => ({doc_id: i, vector: JSON.stringify(v)}));
  const semantic_projection = semantic_embedding.map(({doc_id}) => ({doc_id, cluster_id: 1}));
  const semantic_clusters = semantic_projection.map(r => ({
    ...r, size: 2, representative: r.doc_id === 0, similarity: Math.SQRT1_2
  }));
  const verify = () => verifyClusters({semantic_embedding, semantic_projection, semantic_clusters});
  verify();
  semantic_clusters[1].representative = true;
  expect(verify).toThrow("representative");
  semantic_clusters[1].representative = false;
  semantic_clusters[1].similarity = 0.4;
  expect(verify).toThrow("centroid");
});

test("exact graph checks one-way hits independently of the wider reverse list", () => {
  const vectors = [[1, 0], [0.8, 0.6], [0, 1]].map((v, i) => ({doc_id: i, vector: JSON.stringify(v)}));
  const pair = (source_doc_id, target_doc_id, similarity, source_rank, target_rank) =>
    ({source_doc_id, target_doc_id, similarity, source_rank, target_rank});
  const ab = pair(0, 1, 0.8, 1, 1), ac = pair(0, 2, 0, 2, 2), bc = pair(1, 2, 0.6, 2, 1);
  const {verify} = graphOracle(vectors, [ab, ac, bc]);
  verify([{...bc, source_rank: null}, ab], 1, 0.6);
  expect(() => verify([ab], 1, 0.6)).toThrow("pair count");
  expect(() => verify([ab, bc], 1, 0.6)).toThrow("top-K");
  expect(() => verify([ab, ab], 1, 0.6)).toThrow("top-K");
  expect(() => graphOracle(vectors, [ab, ab, bc])).toThrow("duplicate");
  expect(() => graphOracle(vectors, [ab, {...ac, similarity: 0.1}, bc])).toThrow("inaccurate");
});

test("confidence gates keep exact ties, preserve scores and count type exclusions first", () => {
  const scores = [0.5, 0.75, 0.875];
  const before = {
    semantic_ner: scores.map((score, i) => ({entity_type: i === 1 ? "LOC" : "ORG", score})),
    semantic_sentiment: scores.map(p => ({positive_score: p, negative_score: 1 - p, sentiment: "正向"})),
    semantic_zero_shot: scores.map(score => ({score, label: "A"})),
    semantic_stance: scores.map(p => ({neutral: p, entailment: 1 - p, contradiction: 0, stance: "未表明"}))
  };
  const filters = classificationFilters(before);
  const tables = structuredClone(before);
  tables.semantic_ner = tables.semantic_ner.slice(2);
  tables.semantic_sentiment[0].sentiment = "待确认";
  tables.semantic_zero_shot[0].label = "待确认";
  tables.semantic_stance[0].stance = "待确认";
  const details = Object.fromEntries(Object.keys(before).map(k => [k, {low_confidence: 1}]));
  Object.assign(details.semantic_ner, {entity_types: ["ORG"], excluded_types: 1});
  const verify = () => verifyClassification(before, {tables, details}, filters);
  expect(verify().entities).toEqual({excluded: 1, low: 1, retained: 1});
  tables.semantic_zero_shot[1].label = "待确认";
  expect(verify).toThrow("semantic_zero_shot");
  tables.semantic_zero_shot[1].label = "A";
  tables.semantic_stance[0].neutral = 0;
  expect(verify).toThrow("semantic_stance");
  expect(() => classificationFilters({...before, semantic_ner: []})).toThrow("entity types");
});
