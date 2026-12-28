// Scoring is intentionally independent of the engine. The query builder must
// never spread a reference record into a document or populate keyword_field.
import {check} from "./acceptance.mjs";

// Restore Penn Treebank brackets before letting the native tokenizer run.
// Otherwise LRB/RRB and similar artifacts compete with real keywords.
const brackets = new Map([
  ["-LRB-", "("], ["-RRB-", ")"], ["-LSB-", "["], ["-RSB-", "]"], ["-LCB-", "{"], ["-RCB-", "}"],
]);

export function normalize(term) {
  return term.normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim().replace(/(?<=\p{Script=Han}) +(?=\p{Script=Han})/gu, "");
}

function labels(terms) {
  return new Set(terms.map(normalize).filter(Boolean));
}

export function loadCorpus(language, data) {
  const documents = [], references = new Map();
  for (const line of data.trimEnd().split(/\r?\n/)) {
    let doc_id, raw_text, all, present;
    if (language === "zh") {
      const parts = line.split("\t");
      check(parts.length === 3 && parts[0] === "to keywords", "unexpected CSL record");
      doc_id = "csl-" + (documents.length + 1);
      raw_text = parts[1];
      all = labels(parts[2].split("_"));
      const body = normalize(raw_text);
      present = new Set([...all].filter(term => body.includes(term)));
    } else {
      check(language === "en", "expected zh or en");
      const record = JSON.parse(line);
      check((typeof record.paper_id === "string" && record.paper_id.trim()) ||
        Number.isSafeInteger(record.paper_id), "missing Inspec paper id");
      doc_id = "inspec-" + record.paper_id;
      raw_text = record.document.map(word => brackets.get(word) ?? word).join(" ");
      present = labels(record.extractive_keyphrases);
      all = labels([...record.extractive_keyphrases, ...record.abstractive_keyphrases]);
    }
    check(!references.has(doc_id) && raw_text && all.size, "invalid document or reference");
    documents.push({doc_id, raw_text});
    references.set(doc_id, {all, present});
  }
  return {documents, references};
}

// Lexical overlap proxy independent of the embedding model. Count one unit
// per Han character or alphanumeric word, ignoring order and multiplicity.
function units(s) {
  return new Set(s.match(/\p{Script=Han}|(?:(?!\p{Script=Han})[\p{L}\p{N}])+/gu) ?? []);
}

function jaccard(a, b) {
  const common = [...a].filter(t => b.has(t)).length;
  return common / Math.max(1, a.size + b.size - common);
}

export function measure(rows, references, k, perDocumentF1) {
  check(references.size > 0 && Number.isSafeInteger(k) && k > 0, "expected references and a positive rank cutoff");
  const byId = new Map();
  for (const row of rows) {
    if (row.scope === "project") continue;
    const list = byId.get(row.doc_id) ?? [];
    check(references.has(row.doc_id) && row.rank === list.length + 1 &&
      Number.isFinite(row.score), "unmatched document, rank gap or nonfinite score");
    list.push(row);
    byId.set(row.doc_id, list);
  }
  let allF1 = 0, presentF1 = 0, precision = 0, recall = 0, eligible = 0;
  let overlap = 0, pairs = 0, redundancy = 0, steps = 0, hits = 0, predicted = 0;
  for (const [id, ref] of references) {
    const top = (byId.get(id) ?? []).slice(0, k);
    const keys = top.map(r => normalize(r.keyword ?? r.term));
    const selected = new Set(keys.filter(Boolean));
    const count = gold => [...selected].filter(t => gold.has(t)).length;
    const n = count(ref.all);
    const f1 = 2 * n / (k + ref.all.size);
    allF1 += f1;
    perDocumentF1?.set(id, f1);
    precision += n / k;
    recall += n / ref.all.size;
    hits += Number(n > 0);
    predicted += keys.length;
    if (ref.present.size) {
      eligible++;
      presentF1 += 2 * count(ref.present) / (k + ref.present.size);
    }
    const sets = keys.map(units);
    for (let i = 1; i < sets.length; i++) {
      for (let j = 0; j < i; j++) {
        overlap += jaccard(sets[i], sets[j]);
        pairs++;
      }
      if (Number.isFinite(top[i].max_similarity)) {
        redundancy += top[i].max_similarity;
        steps++;
      }
    }
  }
  const docs = references.size;
  return {
    docs, eligible, meanReturned: predicted / docs, coverage: byId.size / docs,
    hitRate: hits / docs, precision: precision / docs, recall: recall / docs,
    f1: allF1 / docs, presentF1: eligible ? presentF1 / eligible : null,
    lexicalOverlap: pairs ? overlap / pairs : null, meanMaxCosine: steps ? redundancy / steps : null,
  };
}

// Paired document differences cancel much of the between-document variation.
// This descriptive interval assumes independent documents, not independent
// methods. It does not correct for multiple comparisons or corpus tuning.
export function pairedF1(current, baseline) {
  check(current.size > 0 && current.size === baseline.size, "mismatched samples");
  const diffs = Array.from(current, ([id, score]) => score - baseline.get(id));
  check(diffs.every(Number.isFinite), "mismatched documents");
  const delta = diffs.reduce((s, x) => s + x, 0) / diffs.length;
  const ss = diffs.reduce((s, x) => s + (x - delta) ** 2, 0);
  const width = 1.96 * Math.sqrt(ss / (diffs.length * (diffs.length - 1)));
  return {delta, normal95:diffs.length > 1 ? [delta - width, delta + width] : null,
    improved:diffs.filter(x => x > 0).length, worsened:diffs.filter(x => x < 0).length};
}

export function median(numbers) {
  check(numbers.length > 0 && numbers.every(Number.isFinite), "expected finite timing samples");
  const sorted = [...numbers].sort((a,b) => a-b);
  const i = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[i] : (sorted[i-1] + sorted[i]) / 2;
}
