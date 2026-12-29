//! Read each run independently. A complete project ranking can establish
//! table membership. A bounded snapshot can establish only top-K membership.
use super::{field, rows};
use crate::model::retained_tokens;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const WORDS: &str = "frequency_table";
const KEYS: &str = "keyword_result";
const CLUSTERS: &str = "keyword_cluster_result";
const SNAPSHOT_LIMIT: usize = 25;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Record {
    term: String,
    scope: String,
    keyword: String,
    rank: Option<usize>,
    tf: Option<u64>,
    df: Option<u64>,
    documents_in_scope: Option<u64>,
    retained_tokens: Option<u64>,
    ratio: Option<f64>,
}

struct Entry {
    text: String,
    rank: usize,
    counts: Option<Counts>,
}

struct Counts {
    tf: u64,
    df: u64,
    tokens: Option<u64>,
    docs: Option<u64>,
}

impl Counts {
    fn data(&self) -> Value {
        json!({"tf":self.tf,"df":self.df,"retained_tokens":self.tokens,"documents_in_scope":self.docs})
    }
}
struct Ranking {
    entries: Vec<Entry>,
    total: Option<usize>,
    source: &'static str,
    complete: bool,
    comparable: bool,
}

impl Ranking {
    fn missing(reason: &'static str) -> Self {
        Self {
            entries: vec![],
            total: None,
            source: reason,
            complete: false,
            comparable: false,
        }
    }
    fn meta(&self, limit: usize) -> Value {
        json!({"total":self.total,"source":self.source,"complete":self.complete,"available":self.comparable,
            "shown":self.entries.len().min(limit)})
    }
}

// The visitor discards per-document keywords as it reads. Avoid materializing
// millions of doc/keyword pairs or trusting a small preview as the full list.
struct Reader<'a> {
    key: &'a str,
    docs: Option<u64>,
    entries: Vec<Entry>,
    count: usize,
}
impl<'a> Reader<'a> {
    fn new(key: &'a str, run: &Value) -> Self {
        let plan = &run["execution_plan"];
        let route = plan["count_inputs"][key]["route"]
            .as_u64()
            .or_else(|| plan["analysis_outputs"][key]["route"].as_u64())
            .unwrap_or(1);
        let routes = rows(&plan["text_routes"]);
        let docs = if routes.is_empty() && route == 1 {
            run["processed_document_count"].as_u64()
        } else {
            route
                .checked_sub(1)
                .and_then(|index| routes.get(index as usize))
                .and_then(|r| r["documents"].as_u64())
        };
        Self {
            key,
            docs,
            entries: vec![],
            count: 0,
        }
    }
    fn push(&mut self, r: Record) -> Option<()> {
        self.count += 1;
        let entry = if self.key == KEYS {
            match r.scope.as_str() {
                "project" => Entry {
                    text: r.keyword,
                    rank: r.rank?,
                    counts: None,
                },
                "doc" | "document" => return Some(()),
                _ => return None,
            }
        } else {
            let counts = r.tf.zip(r.df).map(|(tf, df)| Counts {
                tf,
                df,
                tokens: r
                    .ratio
                    .and_then(|ratio| retained_tokens(tf, ratio, r.retained_tokens)),
                docs: r
                    .documents_in_scope
                    .or(self.docs)
                    .filter(|&d| d >= df && d != 0),
            });
            Entry {
                text: r.term,
                rank: self.entries.len() + 1,
                counts,
            }
        };
        if entry.text.trim().is_empty() {
            return None;
        }
        self.entries.push(entry);
        Some(())
    }
    fn finish(mut self, expected: Option<usize>, source: &'static str) -> Option<Ranking> {
        if expected.is_some_and(|n| n != self.count) {
            return None;
        }
        if self.key == KEYS {
            // A doc-only legacy export is not an empty project ranking.
            // A v2 snapshot can still confirm an intentionally empty one.
            if self.count > 0 && self.entries.is_empty() {
                return None;
            }
            self.entries.sort_unstable_by_key(|e| e.rank);
        }
        let mut seen = HashSet::new();
        if self
            .entries
            .iter()
            .enumerate()
            .any(|(i, e)| e.rank != i + 1 || !seen.insert(e.text.as_str()))
        {
            return None;
        }
        Some(Ranking {
            total: Some(self.entries.len()),
            entries: self.entries,
            source,
            complete: true,
            comparable: true,
        })
    }
}

fn archived(db: &Connection, run: &Value, a: &Value, key: &str) -> Option<Ranking> {
    let mut out = Reader::new(key, run);
    super::archive::read(db, run, a, |r| out.push(r))?;
    out.finish(None, "完整归档")
}

fn csv(root: &Path, run: &Value, key: &str) -> Option<csv::Reader<std::fs::File>> {
    let id = field(run, "run_id");
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    let path = root
        .canonicalize()
        .ok()?
        .join("runs")
        .join(id)
        .join("outputs")
        .join(format!("{key}.csv"));
    if !path.symlink_metadata().ok()?.is_file() || path.canonicalize().ok()? != path {
        return None;
    }
    csv::Reader::from_path(path).ok()
}

fn legacy(root: &Path, run: &Value, key: &str, expected: Option<usize>) -> Option<Ranking> {
    let mut csv = csv(root, run, key)?;
    let headers = csv.headers().ok()?;
    let required: &[&str] = if key == KEYS {
        &["keyword", "scope", "rank"]
    } else {
        &["term"]
    };
    if required.iter().any(|k| !headers.iter().any(|v| v == *k)) {
        return None;
    }
    let mut out = Reader::new(key, run);
    let mut seen = HashSet::new();
    for line in csv.deserialize::<Record>() {
        let r = line.ok()?;
        // Some original term-only exports repeated entries and had no count.
        if key == WORDS && expected.is_none() && !seen.insert(r.term.clone()) {
            continue;
        }
        out.push(r)?;
    }
    out.finish(expected, "历史 CSV")
}

fn computed(run: &Value, key: &str) -> Option<bool> {
    if rows(&run["artifacts"])
        .iter()
        .any(|a| a["kind"] == "table" && a["result_key"] == key)
        || run["execution_plan"]["analysis_outputs"][key].is_object()
    {
        return Some(true);
    }
    let nodes = rows(&run["node_runs"]);
    if !nodes.is_empty() && nodes.iter().all(|n| n["output_ports"].is_array()) {
        return Some(
            nodes
                .iter()
                .any(|n| rows(&n["output_ports"]).iter().any(|v| v == key)),
        );
    }
    let snap = &run["comparison_snapshot"];
    (snap["version"] == 2).then(|| snap.get(key).is_some())
}

fn load(db: Option<&Connection>, root: &Path, run: &Value, key: &str, limit: usize) -> Ranking {
    if computed(run, key) == Some(false) {
        return Ranking::missing("未计算");
    }
    let mut artifacts = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["result_key"] == key && a["kind"] == "table");
    let artifact = artifacts.next();
    if artifacts.next().is_none() {
        if let (Some(a), Some(db)) = (artifact, db)
            && let Some(saved) = archived(db, run, a, key)
        {
            return saved;
        }
        let n = artifact
            .and_then(|a| a["row_count"].as_u64())
            .and_then(|n| usize::try_from(n).ok());
        if (artifact.is_none() || n.is_some())
            && let Some(mut saved) = legacy(root, run, key, n)
        {
            // Without an independent row count, a legacy CSV may end
            // early. Its ranked prefix is still usable up to that point.
            if n.is_none() && key == KEYS {
                if saved.entries.len() < limit {
                    return Ranking::missing("历史 CSV 不足所选项数，且缺少完整行数记录");
                }
                saved.complete = false;
                saved.total = None;
                saved.source = "历史 CSV · 仅核对前几项";
            }
            return saved;
        }
    }
    let s = &run["comparison_snapshot"];
    if key == KEYS && s[key].is_array() && (s["version"] != 2 || s["keyword_scope"] != "project") {
        return Ranking::missing("旧快照未区分逐篇与项目，缺少可核对的项目榜");
    }
    let Some(items) = s[key].as_array() else {
        return Ranking::missing("缺少完整归档或有效快照");
    };
    let total = s[if key == KEYS {
        "keyword_count"
    } else {
        "frequency_count"
    }]
    .as_u64()
    .and_then(|n| usize::try_from(n).ok());
    let mut seen = HashSet::new();
    let mut entries = vec![];
    for (i, v) in items.iter().enumerate() {
        let Some(text) = v.as_str().filter(|s| !s.is_empty() && seen.insert(*s)) else {
            return Ranking::missing("快照损坏");
        };
        entries.push(Entry {
            text: text.into(),
            rank: i + 1,
            counts: None,
        });
    }
    if total.is_some_and(|n| n.min(SNAPSHOT_LIMIT) != entries.len()) {
        return Ranking::missing("快照与保存的结果数量不符");
    }
    let complete = Some(entries.len()) == total;
    let comparable = complete || limit <= SNAPSHOT_LIMIT;
    Ranking {
        entries,
        total,
        complete,
        comparable,
        source: if comparable {
            "仅有榜单快照"
        } else {
            "快照最多支持前 25 项，请调小比较范围"
        },
    }
}

fn difference<'a>(a: &'a [&'a str], b: &[&str]) -> Vec<&'a str> {
    a.iter().copied().filter(|s| !b.contains(s)).collect()
}
fn only(a: &Ranking, b: &HashMap<&str, &Entry>) -> (usize, Vec<String>) {
    let mut preview = Vec::new();
    let mut count = 0;
    for e in &a.entries {
        if !b.contains_key(e.text.as_str()) {
            count += 1;
            if preview.len() < SNAPSHOT_LIMIT {
                preview.push(e.text.clone());
            }
        }
    }
    (count, preview)
}
fn ranks(r: &Ranking) -> HashMap<&str, &Entry> {
    r.entries.iter().map(|e| (e.text.as_str(), e)).collect()
}
fn top(r: &Ranking, limit: usize) -> Vec<&str> {
    r.entries
        .iter()
        .take(limit)
        .map(|e| e.text.as_str())
        .collect()
}
fn compare(a: &Ranking, b: &Ranking, limit: usize, term: &str) -> (Value, Value) {
    let available = a.comparable && b.comparable;
    let mut info =
        json!({"available":available,"left":a.meta(limit),"right":b.meta(limit),"limit":limit});
    if !available {
        return (json!({"available":false,"added":[],"removed":[]}), info);
    }
    let (left, right) = (top(a, limit), top(b, limit));
    let bounded = json!({"available":true,"added":difference(&right,&left),"removed":difference(&left,&right)});
    let (l, r) = (ranks(a), ranks(b));
    if a.complete && b.complete {
        let (added, new) = only(b, &l);
        let (removed, old) = only(a, &r);
        info["full_diff"] =
            json!({"added_count":added,"removed_count":removed,"added":new,"removed":old});
    }
    let mut moves = vec![];
    // Include a requested term even if it lies below the selected cutoff.
    let mut seen = HashSet::new();
    for text in std::iter::once(term).chain(right.iter().chain(&left).copied()) {
        if text.is_empty() || !seen.insert(text) {
            continue;
        }
        let before = l.get(text).map(|e| e.rank);
        let after = r.get(text).map(|e| e.rank);
        if (before != after && before.is_some() && after.is_some()) || text == term {
            moves.push(json!({"term":text,"left":before,"right":after,
                "delta":before.zip(after).map(|(x,y)|x as i64-y as i64)}));
        }
    }
    info["rank_changes"] = moves.into();
    let subject = if !term.is_empty() {
        Some(term)
    } else {
        b.entries
            .iter()
            .find(|e| e.counts.is_some() && l.contains_key(e.text.as_str()))
            .map(|e| e.text.as_str())
    };
    if let Some(word) = subject {
        let counts =
            |entry: Option<&&Entry>| entry.and_then(|e| e.counts.as_ref()).map(Counts::data);
        info["example"] =
            json!({"term":word,"left":counts(l.get(word)),"right":counts(r.get(word))});
    }
    (bounded, info)
}

fn clusters(root: &Path, run: &Value) -> (Option<i64>, &'static str) {
    let known = computed(run, CLUSTERS);
    if known == Some(false) {
        return (None, "未计算");
    }
    if known == Some(true)
        && let Some(count) = run["comparison_snapshot"][CLUSTERS].as_i64()
    {
        return (Some(count), "已计算");
    }
    let legacy = (|| {
        let mut csv = csv(root, run, CLUSTERS)?;
        let col = csv.headers().ok()?.iter().position(|v| v == "cluster_id")?;
        let mut ids = HashSet::new();
        for line in csv.records() {
            ids.insert(line.ok()?.get(col)?.to_owned());
        }
        Some(ids.len() as i64)
    })();
    (
        legacy,
        if legacy.is_some() {
            "历史 CSV"
        } else {
            "缺少可核对的归档"
        },
    )
}

pub(super) fn enrich(
    result: &mut Value,
    db: Option<&Connection>,
    root: &Path,
    left: &Value,
    right: &Value,
    limit: usize,
    term: &str,
) {
    for (key, top, info) in [
        (WORDS, "top_term_diff", "frequency_comparison"),
        (KEYS, "top_keyword_diff", "keyword_comparison"),
    ] {
        let a = load(db, root, left, key, limit);
        let b = load(db, root, right, key, limit);
        let (diff, meta) = compare(&a, &b, limit, term);
        result[top] = diff;
        result[info] = meta;
    }
    let ((a, ls), (b, rs)) = (clusters(root, left), clusters(root, right));
    result["cluster_count_diff"] = json!({"available":a.is_some()&&b.is_some(),"left":a,"right":b,
        "delta":a.zip(b).map(|(x,y)|y-x),"left_status":ls,"right_status":rs});
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use rusqlite::params;
    use std::io::Write;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE artifacts(artifact_id TEXT,run_id TEXT,node_id TEXT,kind TEXT,row_count INTEGER,payload_json_gz BLOB)").unwrap();
        db
    }
    fn save(db: &Connection, id: &str, key: &str, data: &[Value]) -> Value {
        let mut zip = GzEncoder::new(Vec::new(), Compression::fast());
        zip.write_all(&serde_json::to_vec(data).unwrap()).unwrap();
        let artifact = format!("artifact-{id}");
        db.execute(
            "INSERT INTO artifacts VALUES(?,?,'node','table',?,?)",
            params![artifact, id, data.len() as i64, zip.finish().unwrap()],
        )
        .unwrap();
        json!({"run_id":id,"processed_document_count":18,
            "artifacts":[{"artifact_id":artifact,"result_key":key,"run_id":id,"kind":"table","node_id":"node","row_count":data.len()}],
            "comparison_snapshot":{"keyword_result":["旧快照中的逐篇词"],"keyword_cluster_result":0},
            "node_runs":[{"output_ports":[key]}]})
    }
    #[test]
    fn mixed_legacy_lists_are_rebuilt_from_the_correct_run_and_project_rank() {
        let db = db();
        let dir = tempfile::tempdir().unwrap();
        let expected = [
            ("公共交通", 16, 7),
            ("数字图书馆", 22, 1),
            ("城市热岛", 25, 6),
            ("可达性", 8, 9),
            ("跨学科", 7, 5),
        ];
        let sample = |baseline: bool, reverse| {
            let mut docs = (1..=40)
                .map(|i| json!({"scope":"doc","rank":i,"keyword":format!("逐篇{i}")}))
                .collect::<Vec<_>>();
            if reverse {
                docs.reverse();
            }
            let mut others = (1..).map(|i| format!("词{i}"));
            let mut terms = (1..=31)
                .map(|rank| {
                    expected
                        .iter()
                        .find_map(|&(word, left, right)| {
                            ((if baseline { left } else { right }) == rank).then(|| word.to_owned())
                        })
                        .unwrap_or_else(|| others.next().unwrap())
                })
                .collect::<Vec<_>>();
            if !baseline {
                terms.swap(23, 29);
                terms[24] = "全新".into();
            }
            docs.extend(
                terms
                    .into_iter()
                    .enumerate()
                    .rev()
                    .map(|(i, word)| json!({"scope":"project","rank":i+1,"keyword":word})),
            );
            docs
        };
        let a = save(&db, "run-a", KEYS, &sample(true, false));
        let mut v = json!({});
        let mut previous = Value::Null;
        for (id, reversed) in [("run-b", false), ("run-c", true)] {
            let mut b = save(&db, id, KEYS, &sample(false, reversed));
            enrich(&mut v, Some(&db), dir.path(), &a, &b, 25, "公共交通");
            let bounds = &v["top_keyword_diff"];
            let meta = &v["keyword_comparison"];
            assert_eq!(bounds["added"], json!(["词25", "全新"]));
            for (word, left, right) in expected {
                assert!(
                    rows(&meta["rank_changes"]).contains(
                        &json!({"term":word,"left":left,"right":right,"delta":left-right})
                    )
                );
                assert!(!rows(&bounds["added"]).iter().any(|v| v == word));
            }
            assert_eq!(
                meta["rank_changes"][0],
                json!({"term":"公共交通","left":16,"right":7,"delta":9})
            );
            assert_eq!(meta["full_diff"]["added"], json!(["全新"]));
            assert_eq!(v["cluster_count_diff"]["left_status"], "未计算");
            if !previous.is_null() {
                assert_eq!(previous, *meta);
            }
            previous = meta.clone();
            b["artifacts"][0]["row_count"] = 1.into();
            enrich(&mut v, Some(&db), dir.path(), &a, &b, 25, "");
            assert_eq!(v["top_keyword_diff"]["available"], false);
            assert!(field(&v["keyword_comparison"]["right"], "source").contains("旧快照"));
        }
    }
    #[test]
    fn retained_tokens_are_not_the_sum_of_visible_rows_and_top_k_is_not_the_full_table() {
        let db = db();
        let sample =
            |n, total| {
                let mut data =
                    vec![json!({"term":"轨道交通","tf":17,"df":13,"ratio":17.0/total as f64})];
                data.extend((2..=n).map(
                    |i| json!({"term":format!("词{i}"),"tf":1,"df":1,"ratio":1.0/total as f64}),
                ));
                data
            };
        let a = save(&db, "run-a", WORDS, &sample(162, 282));
        let b = save(&db, "run-b", WORDS, &sample(20, 108));
        let mut v = json!({});
        let dir = tempfile::tempdir().unwrap();
        enrich(&mut v, Some(&db), dir.path(), &a, &b, 25, "");
        let meta = &v["frequency_comparison"];
        assert_eq!(meta["full_diff"]["removed_count"], 142);
        assert_eq!(rows(&v["top_term_diff"]["removed"]).len(), 5);
        for (side, total) in [("left", 282), ("right", 108)] {
            assert_eq!(
                meta["example"][side],
                json!({"tf":17,"df":13,"documents_in_scope":18,"retained_tokens":total})
            );
        }
        assert_eq!(retained_tokens(17, 0.0603, None), None);
    }
    #[test]
    fn scoped_csv_fallback_requires_ranks_and_bounded_snapshots_never_imply_absence() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("runs/run-a/outputs");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("keyword_result.csv");
        let a = json!({"run_id":"run-a"});
        let b = json!({"run_id":"run-b","comparison_snapshot":{"version":2,"keyword_count":30,"keyword_scope":"project",
            "keyword_result":(1..=25).map(|i|format!("词{i}")).collect::<Vec<_>>()}});
        std::fs::write(
            &path,
            "scope,keyword,rank\ndoc,词3,1\nproject,词2,2\nproject,词1,1\n",
        )
        .unwrap();
        let mut v = json!({});
        enrich(&mut v, None, dir.path(), &a, &b, 2, "");
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":[],"removed":[]})
        );
        assert!(v["keyword_comparison"]["full_diff"].is_null());
        enrich(&mut v, None, dir.path(), &a, &b, 30, "");
        assert_eq!(v["top_keyword_diff"]["available"], false);
        for broken in [
            "keyword\n词1\n",
            "scope,keyword,rank\ndoc,词1,1\n",
            "scope,keyword,rank\nproject,词1,1\n",
            "scope,keyword,rank\nproject,词1,2\n",
            "scope,keyword,rank\nproject,词2,1\nproject,词1,1\n",
        ] {
            std::fs::write(&path, broken).unwrap();
            enrich(&mut v, None, dir.path(), &a, &b, 2, "");
            assert_eq!(v["top_keyword_diff"]["available"], false);
        }
    }
}
