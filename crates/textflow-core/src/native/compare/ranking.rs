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
    source: String,
    complete: bool,
    comparable: bool,
    origin: Option<Origin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    result_key: String,
    node_id: Option<String>,
    node_label: Option<String>,
    method: Option<String>,
}

impl Ranking {
    fn missing(reason: impl Into<String>) -> Self {
        Self {
            entries: vec![],
            total: None,
            source: reason.into(),
            complete: false,
            comparable: false,
            origin: None,
        }
    }
    fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = Some(origin);
        self
    }
    fn meta(&self, limit: usize) -> Value {
        let mut info = json!({"total":self.total,"source":self.source,"complete":self.complete,"available":self.comparable,
            "shown":self.entries.len().min(limit)});
        if let Some(o) = &self.origin {
            info["result_key"] = json!(o.result_key);
            info["node_id"] = json!(o.node_id);
            info["node_label"] = json!(o.node_label);
            info["method"] = json!(o.method);
        }
        info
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
        let entry = if is_keyword(self.key) {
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
        if is_keyword(self.key) {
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
            source: source.to_owned(),
            complete: true,
            comparable: true,
            origin: None,
        })
    }
}

fn archived(db: &Connection, run: &Value, a: &Value, key: &str) -> Option<Ranking> {
    let mut out = Reader::new(key, run);
    super::archive::read(db, run, a, |r| out.push(r))?;
    out.finish(None, "完整归档")
}

fn artifact_run(a: &Value, run: &Value) -> bool {
    match (a["run_id"].as_str(), run["run_id"].as_str()) {
        (Some(r), Some(id)) => r.is_empty() || id.is_empty() || r == id,
        _ => true,
    }
}

fn is_keyword(key: &str) -> bool {
    key == KEYS || family_key(KEYS, key)
}

fn is_words(key: &str) -> bool {
    key == WORDS || family_key(WORDS, key)
}

fn family_key(base: &str, key: &str) -> bool {
    key == base
        || key
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix("__"))
            .is_some_and(|n| {
                !n.is_empty()
                    && !n.starts_with('0')
                    && n.bytes().all(|b| b.is_ascii_digit())
                    && n.parse::<usize>().is_ok_and(|v| v > 1)
            })
}

fn ordinal(base: &str, key: &str) -> usize {
    if key == base {
        1
    } else {
        key.strip_prefix(base)
            .and_then(|rest| rest.strip_prefix("__"))
            .and_then(|n| n.parse().ok())
            .unwrap_or(usize::MAX)
    }
}

#[derive(Clone, Debug)]
struct Instance {
    key: String,
    node_id: Option<String>,
    label: Option<String>,
    method: Option<String>,
}
impl Instance {
    fn origin(&self) -> Origin {
        Origin {
            result_key: self.key.clone(),
            node_id: self.node_id.clone(),
            node_label: self.label.clone(),
            method: self.method.clone(),
        }
    }
    fn info(&self) -> Value {
        json!({"result_key":self.key,"node_id":self.node_id,"node_label":self.label,"method":self.method})
    }
}

fn method(run: &Value, node: &str) -> Option<String> {
    let plan = &run["execution_plan"];
    plan["algorithms"][node]["method"]
        .as_str()
        .or_else(|| plan["operations"][format!("@{node}")]["method"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn node_label(run: &Value, node: &str) -> Option<String> {
    rows(&run["node_runs"])
        .iter()
        .find(|n| n["node_id"] == node)
        .and_then(|n| n["label"].as_str().map(str::trim))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn discover(run: &Value, base: &str) -> Vec<Instance> {
    let mut list: Vec<Instance> = Vec::new();
    let mut merge = |key: &str, node: Option<&str>, label: Option<&str>| {
        if !family_key(base, key) {
            return;
        }
        let node = node.map(str::trim).filter(|s| !s.is_empty());
        if let Some(existing) = list.iter_mut().find(|i| i.key == key) {
            if existing.node_id.is_none() {
                existing.node_id = node.map(str::to_owned);
                existing.method = node.and_then(|n| method(run, n));
            }
            if existing.label.is_none() {
                existing.label = label.map(str::to_owned);
            }
            return;
        }
        list.push(Instance {
            key: key.to_owned(),
            node_id: node.map(str::to_owned),
            label: label.map(str::to_owned),
            method: node.and_then(|n| method(run, n)),
        });
    };
    if let Some(outputs) = run["execution_plan"]["analysis_outputs"].as_object() {
        for (key, info) in outputs {
            if !family_key(base, key) {
                continue;
            }
            let node = info["node_id"].as_str();
            let label = info["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| node.and_then(|n| node_label(run, n)));
            merge(key, node, label.as_deref());
        }
    }
    for a in rows(&run["artifacts"]) {
        if a["kind"] != "table" || !artifact_run(a, run) {
            continue;
        }
        let key = field(a, "result_key");
        if !family_key(base, key) {
            continue;
        }
        let node = a["node_id"].as_str();
        let label = node.and_then(|n| node_label(run, n));
        merge(key, node, label.as_deref());
    }
    if list.is_empty() {
        // Old runs and snapshots carry only the base result key and no producer id.
        list.push(Instance {
            key: base.to_owned(),
            node_id: None,
            label: None,
            method: None,
        });
    }
    list.sort_by_key(|i| ordinal(base, &i.key));
    list
}

fn find_instance<'a>(list: &'a [Instance], selected: &str) -> Option<&'a Instance> {
    list.iter()
        .find(|i| i.node_id.as_deref() == Some(selected))
        .or_else(|| list.iter().find(|i| i.key == selected))
}

struct Pick {
    instance: Option<Instance>,
    reason: Option<String>,
}
impl Pick {
    fn selected(instance: &Instance) -> Self {
        Self {
            instance: Some(instance.clone()),
            reason: None,
        }
    }
    fn missing(reason: impl Into<String>) -> Self {
        Self {
            instance: None,
            reason: Some(reason.into()),
        }
    }
}

fn explicit(list: &[Instance], selected: &str, side: &str) -> Pick {
    match find_instance(list, selected) {
        Some(i) => Pick::selected(i),
        None => Pick::missing(format!("{side}运行中没有所选实例（{selected}）")),
    }
}

fn bind_explicit(found: &Instance, other: &[Instance], side: &str) -> Pick {
    if let Some(node) = found.node_id.as_deref()
        && let Some(i) = other.iter().find(|i| i.node_id.as_deref() == Some(node))
    {
        return Pick::selected(i);
    }
    if let Some(i) = other
        .iter()
        .find(|i| i.key == found.key && i.node_id.is_none())
    {
        return Pick::selected(i);
    }
    if found.node_id.is_none()
        && let Some(i) = other.iter().find(|i| i.key == found.key)
    {
        return Pick::selected(i);
    }
    Pick::missing(format!("{side}运行中没有所选实例（{}）", found.key))
}

fn default_left(list: &[Instance], base: &str) -> Pick {
    if let Some(i) = list.iter().find(|i| i.key == base) {
        return Pick::selected(i);
    }
    if list.len() == 1 {
        return Pick::selected(&list[0]);
    }
    Pick::missing("基准运行有多个同类实例，请选择要对比的实例")
}

fn resolve_default(left: &[Instance], right: &[Instance], base: &str) -> (Pick, Pick) {
    let lp = default_left(left, base);
    let Some(chosen) = &lp.instance else {
        return (lp, Pick::missing("存在多个同类实例，请选择要对比的实例"));
    };
    // One producer on each side keeps old single-instance projects comparable
    // even if a node was rebuilt with a new id.
    if left.len() == 1 && right.len() == 1 {
        return (Pick::selected(&left[0]), Pick::selected(&right[0]));
    }
    if let Some(node) = chosen.node_id.as_deref()
        && let Some(i) = right.iter().find(|i| i.node_id.as_deref() == Some(node))
    {
        return (Pick::selected(chosen), Pick::selected(i));
    }
    if let Some(i) = right
        .iter()
        .find(|i| i.key == chosen.key && i.node_id.is_none())
    {
        return (Pick::selected(chosen), Pick::selected(i));
    }
    if chosen.node_id.is_none()
        && let Some(i) = right.iter().find(|i| i.key == chosen.key)
    {
        return (Pick::selected(chosen), Pick::selected(i));
    }
    (
        Pick::selected(chosen),
        Pick::missing("对照运行中没有同一节点的同类实例，请选择要对比的实例"),
    )
}

fn resolve(
    base: &str,
    left: &Value,
    right: &Value,
    choice: &Choice,
) -> (Pick, Pick, Vec<Instance>, Vec<Instance>) {
    let l = discover(left, base);
    let r = discover(right, base);
    let l_sel = choice.left.trim();
    let r_sel = choice.right.trim();
    let (lp, rp) = match (!l_sel.is_empty(), !r_sel.is_empty()) {
        (true, true) => (explicit(&l, l_sel, "基准"), explicit(&r, r_sel, "对照")),
        (true, false) => {
            let lp = explicit(&l, l_sel, "基准");
            let rp = match &lp.instance {
                Some(found) => bind_explicit(found, &r, "对照"),
                None => explicit(&r, l_sel, "对照"),
            };
            (lp, rp)
        }
        (false, true) => {
            let rp = explicit(&r, r_sel, "对照");
            let lp = match &rp.instance {
                Some(found) => bind_explicit(found, &l, "基准"),
                None => explicit(&l, r_sel, "基准"),
            };
            (lp, rp)
        }
        (false, false) => resolve_default(&l, &r, base),
    };
    (lp, rp, l, r)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Choice<'a> {
    pub left: &'a str,
    pub right: &'a str,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Selections<'a> {
    pub frequency: Choice<'a>,
    pub keyword: Choice<'a>,
}

impl<'a> Selections<'a> {
    pub fn from_request(p: &'a Value) -> Self {
        let pair = |left: &str, right: &str| Choice {
            left: field(p, left).trim(),
            right: field(p, right).trim(),
        };
        Self {
            frequency: pair("left_frequency", "right_frequency"),
            keyword: pair("left_keyword", "right_keyword"),
        }
    }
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
    let required: &[&str] = if is_keyword(key) {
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
        if is_words(key) && expected.is_none() && !seen.insert(r.term.clone()) {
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

fn load(
    db: Option<&Connection>,
    root: &Path,
    run: &Value,
    instance: &Instance,
    base: &str,
    limit: usize,
) -> Ranking {
    let origin = instance.origin();
    let key = instance.key.as_str();
    if computed(run, key) == Some(false) {
        // Keep the shared "未计算" grouping for modules neither run executed.
        return Ranking::missing("未计算");
    }
    let mut artifacts = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["result_key"] == key && a["kind"] == "table" && artifact_run(a, run));
    let artifact = artifacts.next();
    if artifacts.next().is_none() {
        if let (Some(a), Some(db)) = (artifact, db)
            && let Some(saved) = archived(db, run, a, key)
        {
            return saved.with_origin(origin);
        }
        let n = artifact
            .and_then(|a| a["row_count"].as_u64())
            .and_then(|n| usize::try_from(n).ok());
        if (artifact.is_none() || n.is_some())
            && let Some(mut saved) = legacy(root, run, key, n)
        {
            // Without an independent row count, a legacy CSV may end
            // early. Its ranked prefix is still usable up to that point.
            if n.is_none() && is_keyword(key) {
                if saved.entries.len() < limit {
                    return Ranking::missing("历史 CSV 不足所选项数，且缺少完整行数记录")
                        .with_origin(origin);
                }
                saved.complete = false;
                saved.total = None;
                saved.source = "历史 CSV · 仅核对前几项".into();
            }
            return saved.with_origin(origin);
        }
    }
    if key != base {
        // A snapshot only stores the base ranking; never substitute it or
        // the latest result table for another instance.
        return Ranking::missing("所选实例缺少完整归档或历史 CSV").with_origin(origin);
    }
    let s = &run["comparison_snapshot"];
    if key == KEYS && s[key].is_array() && (s["version"] != 2 || s["keyword_scope"] != "project") {
        return Ranking::missing("旧快照未区分逐篇与项目，缺少可核对的项目榜").with_origin(origin);
    }
    let Some(items) = s[key].as_array() else {
        return Ranking::missing("缺少完整归档或有效快照").with_origin(origin);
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
            return Ranking::missing("快照损坏").with_origin(origin);
        };
        entries.push(Entry {
            text: text.into(),
            rank: i + 1,
            counts: None,
        });
    }
    if total.is_some_and(|n| n.min(SNAPSHOT_LIMIT) != entries.len()) {
        return Ranking::missing("快照与保存的结果数量不符").with_origin(origin);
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
        }
        .into(),
        origin: Some(origin),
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

#[allow(clippy::too_many_arguments)]
pub(super) fn enrich(
    result: &mut Value,
    db: Option<&Connection>,
    root: &Path,
    left: &Value,
    right: &Value,
    limit: usize,
    term: &str,
    selections: &Selections,
) {
    for (key, top, info, choice) in [
        (
            WORDS,
            "top_term_diff",
            "frequency_comparison",
            &selections.frequency,
        ),
        (
            KEYS,
            "top_keyword_diff",
            "keyword_comparison",
            &selections.keyword,
        ),
    ] {
        let (lp, rp, left_instances, right_instances) = resolve(key, left, right, choice);
        let a = match &lp.instance {
            Some(i) => load(db, root, left, i, key, limit),
            None => Ranking::missing(lp.reason.clone().unwrap_or_else(|| "请选择实例".into())),
        };
        let b = match &rp.instance {
            Some(i) => load(db, root, right, i, key, limit),
            None => Ranking::missing(rp.reason.clone().unwrap_or_else(|| "请选择实例".into())),
        };
        let (diff, mut meta) = compare(&a, &b, limit, term);
        let list = |items: &[Instance]| items.iter().map(Instance::info).collect::<Vec<_>>();
        meta["left"]["instances"] = json!(list(&left_instances));
        meta["right"]["instances"] = json!(list(&right_instances));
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
            enrich(
                &mut v,
                Some(&db),
                dir.path(),
                &a,
                &b,
                25,
                "公共交通",
                &Selections::default(),
            );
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
            enrich(
                &mut v,
                Some(&db),
                dir.path(),
                &a,
                &b,
                25,
                "",
                &Selections::default(),
            );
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
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &a,
            &b,
            25,
            "",
            &Selections::default(),
        );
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
        enrich(
            &mut v,
            None,
            dir.path(),
            &a,
            &b,
            2,
            "",
            &Selections::default(),
        );
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":[],"removed":[]})
        );
        assert!(v["keyword_comparison"]["full_diff"].is_null());
        enrich(
            &mut v,
            None,
            dir.path(),
            &a,
            &b,
            30,
            "",
            &Selections::default(),
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        for broken in [
            "keyword\n词1\n",
            "scope,keyword,rank\ndoc,词1,1\n",
            "scope,keyword,rank\nproject,词1,1\n",
            "scope,keyword,rank\nproject,词1,2\n",
            "scope,keyword,rank\nproject,词2,1\nproject,词1,1\n",
        ] {
            std::fs::write(&path, broken).unwrap();
            enrich(
                &mut v,
                None,
                dir.path(),
                &a,
                &b,
                2,
                "",
                &Selections::default(),
            );
            assert_eq!(v["top_keyword_diff"]["available"], false);
        }
    }

    fn keywords(words: &[&str]) -> Vec<Value> {
        words
            .iter()
            .enumerate()
            .map(|(i, word)| json!({"scope":"project","rank":i+1,"keyword":word}))
            .collect()
    }
    fn words(terms: &[&str]) -> Vec<Value> {
        terms
            .iter()
            .map(|term| json!({"term":term,"tf":1,"df":1}))
            .collect()
    }
    fn instance_run(
        db: &Connection,
        id: &str,
        nodes: &[(&str, &str, &str, &str, Vec<Value>)],
    ) -> Value {
        let mut artifacts = vec![];
        let mut outputs = serde_json::Map::new();
        let mut algorithms = serde_json::Map::new();
        let mut node_runs = vec![];
        for (node, label, method, key, data) in nodes {
            let mut zip = GzEncoder::new(Vec::new(), Compression::fast());
            zip.write_all(&serde_json::to_vec(data).unwrap()).unwrap();
            let artifact = format!("artifact-{id}-{node}-{key}");
            db.execute(
                "INSERT INTO artifacts VALUES(?,?,?,?,?,?)",
                params![
                    artifact,
                    id,
                    node,
                    "table",
                    data.len() as i64,
                    zip.finish().unwrap()
                ],
            )
            .unwrap();
            artifacts.push(json!({"artifact_id":artifact,"result_key":key,"run_id":id,
                "node_id":node,"kind":"table","row_count":data.len()}));
            outputs.insert(key.to_string(), json!({"node_id":node,"label":label}));
            algorithms.insert(node.to_string(), json!({"backend":"rust","method":method}));
            node_runs.push(json!({"node_id":node,"label":label,"output_ports":["keyword_table"]}));
        }
        json!({"run_id":id,"status":"completed","processed_document_count":18,
            "artifacts":artifacts,
            "execution_plan":{"analysis_outputs":outputs,"algorithms":algorithms},
            "node_runs":node_runs,
            "comparison_snapshot":{"version":2,"keyword_scope":"project",
                "keyword_result":["旧快照词"],"keyword_count":1,"keyword_cluster_result":0}})
    }
    fn pick_keywords(left: &'static str, right: &'static str) -> Selections<'static> {
        Selections {
            keyword: Choice { left, right },
            ..Default::default()
        }
    }
    fn pick_frequency(left: &'static str, right: &'static str) -> Selections<'static> {
        Selections {
            frequency: Choice { left, right },
            ..Default::default()
        }
    }

    #[test]
    fn multi_instance_keyword_rankings_follow_node_identity_across_reorder_and_insertion() {
        let db = db();
        let dir = tempfile::tempdir().unwrap();
        let left = instance_run(
            &db,
            "left",
            &[
                (
                    "node-a",
                    "方案 1",
                    "TF-IDF",
                    "keyword_result",
                    keywords(&["甲", "乙"]),
                ),
                (
                    "node-b",
                    "方案 2",
                    "TF-IDF",
                    "keyword_result__2",
                    keywords(&["乙", "丙"]),
                ),
            ],
        );
        let right = instance_run(
            &db,
            "right",
            &[
                (
                    "node-c",
                    "方案 0",
                    "RAKE",
                    "keyword_result",
                    keywords(&["插入", "词"]),
                ),
                (
                    "node-b",
                    "方案 2",
                    "RAKE",
                    "keyword_result__2",
                    keywords(&["乙", "全新"]),
                ),
                (
                    "node-a",
                    "方案 1",
                    "TF-IDF",
                    "keyword_result__3",
                    keywords(&["甲", "乙"]),
                ),
            ],
        );
        let mut v = json!({});
        // Default: the base instance's producing node follows its own archive,
        // not the new keyword_result now owned by an inserted sibling.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &Selections::default(),
        );
        let meta = &v["keyword_comparison"];
        assert_eq!(meta["available"], true);
        assert_eq!(meta["left"]["node_id"], "node-a");
        assert_eq!(meta["left"]["node_label"], "方案 1");
        assert_eq!(meta["left"]["method"], "TF-IDF");
        assert_eq!(meta["left"]["result_key"], "keyword_result");
        assert_eq!(meta["right"]["node_id"], "node-a");
        assert_eq!(meta["right"]["result_key"], "keyword_result__3");
        assert_eq!(meta["right"]["method"], "TF-IDF");
        assert_eq!(meta["right"]["node_label"], "方案 1");
        assert_eq!(meta["right"]["instances"].as_array().unwrap().len(), 3);
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":[],"removed":[]})
        );
        assert_eq!(meta["full_diff"]["added_count"], 0);
        assert_eq!(meta["full_diff"]["removed_count"], 0);

        // The second instance can be inspected separately by node id alone.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("node-b", ""),
        );
        let meta = &v["keyword_comparison"];
        assert_eq!(meta["available"], true);
        assert_eq!(meta["left"]["node_id"], "node-b");
        assert_eq!(meta["left"]["result_key"], "keyword_result__2");
        assert_eq!(meta["left"]["method"], "TF-IDF");
        assert_eq!(meta["right"]["node_id"], "node-b");
        assert_eq!(meta["right"]["result_key"], "keyword_result__2");
        assert_eq!(meta["right"]["method"], "RAKE");
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":["全新"],"removed":["丙"]})
        );
        assert_eq!(
            meta["full_diff"],
            json!({"added_count":1,"removed_count":1,"added":["全新"],"removed":["丙"]})
        );

        // The full result key is also accepted and resolves the node identity.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("keyword_result__2", "node-b"),
        );
        assert_eq!(v["keyword_comparison"]["left"]["node_id"], "node-b");
        assert_eq!(v["top_keyword_diff"]["added"], json!(["全新"]));

        // A node that exists on only one side reports the missing side.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("node-c", ""),
        );
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":false,"added":[],"removed":[]})
        );
        assert!(
            field(&v["keyword_comparison"]["left"], "source").contains("基准运行中没有所选实例")
        );
        assert_eq!(v["keyword_comparison"]["right"]["node_id"], "node-c");
        assert_eq!(
            v["keyword_comparison"]["right"]["result_key"],
            "keyword_result"
        );

        // Pairing two different sides explicitly remains the user's choice.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("node-a", "node-b"),
        );
        assert_eq!(v["keyword_comparison"]["available"], true);
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":["全新"],"removed":["甲"]})
        );
    }

    #[test]
    fn frequency_instances_follow_node_identity_and_keep_empty_tables_distinct() {
        let db = db();
        let dir = tempfile::tempdir().unwrap();
        let left = instance_run(
            &db,
            "fl",
            &[
                (
                    "f-a",
                    "词频 A",
                    "词频统计",
                    "frequency_table",
                    words(&["甲", "乙"]),
                ),
                (
                    "f-b",
                    "词频 B",
                    "词频统计",
                    "frequency_table__2",
                    words(&["乙", "丙"]),
                ),
            ],
        );
        let right = instance_run(
            &db,
            "fr",
            &[
                (
                    "f-b",
                    "词频 B",
                    "词频统计",
                    "frequency_table",
                    words(&["乙", "全新"]),
                ),
                (
                    "f-a",
                    "词频 A",
                    "词频统计",
                    "frequency_table__2",
                    words(&["甲", "乙"]),
                ),
            ],
        );
        let mut v = json!({});
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &Selections::default(),
        );
        let meta = &v["frequency_comparison"];
        assert_eq!(meta["available"], true);
        assert_eq!(meta["left"]["node_id"], "f-a");
        assert_eq!(meta["left"]["result_key"], "frequency_table");
        assert_eq!(meta["right"]["node_id"], "f-a");
        assert_eq!(meta["right"]["result_key"], "frequency_table__2");
        assert_eq!(
            v["top_term_diff"],
            json!({"available":true,"added":[],"removed":[]})
        );
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_frequency("f-b", ""),
        );
        assert_eq!(
            v["top_term_diff"],
            json!({"available":true,"added":["全新"],"removed":["丙"]})
        );
        assert_eq!(v["frequency_comparison"]["right"]["node_id"], "f-b");
        assert_eq!(
            v["frequency_comparison"]["right"]["result_key"],
            "frequency_table"
        );

        // An intentionally empty table stays a complete zero-row ranking and
        // does not borrow another instance or the old snapshot.
        let empty = instance_run(
            &db,
            "fe",
            &[("f-a", "词频 A", "词频统计", "frequency_table", vec![])],
        );
        let single = instance_run(
            &db,
            "fs",
            &[(
                "f-a",
                "词频 A",
                "词频统计",
                "frequency_table",
                words(&["甲"]),
            )],
        );
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &single,
            &empty,
            25,
            "",
            &Selections::default(),
        );
        let meta = &v["frequency_comparison"];
        assert_eq!(meta["available"], true);
        assert_eq!(meta["right"]["total"], 0);
        assert_eq!(meta["right"]["source"], "完整归档");
        assert_eq!(
            v["top_term_diff"],
            json!({"available":true,"added":[],"removed":["甲"]})
        );
        assert_eq!(meta["full_diff"]["removed_count"], 1);
    }

    #[test]
    fn missing_partial_and_crossed_instances_never_borrow_a_sibling_or_snapshot() {
        let db = db();
        let dir = tempfile::tempdir().unwrap();
        let left = instance_run(
            &db,
            "left",
            &[
                (
                    "node-a",
                    "方案 1",
                    "C-Value",
                    "keyword_result",
                    keywords(&["甲", "乙"]),
                ),
                (
                    "node-b",
                    "方案 2",
                    "TF-IDF",
                    "keyword_result__2",
                    keywords(&["丙", "丁"]),
                ),
            ],
        );
        let right = instance_run(
            &db,
            "right",
            &[(
                "node-b",
                "方案 2",
                "RAKE",
                "keyword_result",
                keywords(&["全新"]),
            )],
        );
        let mut v = json!({});
        // The baseline base node was removed on the other side. Do not match it
        // to the only remaining sibling, even though that sibling owns the base key.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &Selections::default(),
        );
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":false,"added":[],"removed":[]})
        );
        assert_eq!(v["keyword_comparison"]["left"]["node_id"], "node-a");
        assert!(
            field(&v["keyword_comparison"]["right"], "source").contains("对照运行中没有同一节点")
        );
        assert!(v["keyword_comparison"]["right"]["result_key"].is_null());
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("node-a", ""),
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert!(
            field(&v["keyword_comparison"]["right"], "source").contains("对照运行中没有所选实例")
        );
        eligible_pair(&mut v, &db, dir.path(), &left, &right);

        // Explicitly selecting a side that did not archive that instance fails
        // closed instead of falling back to its sibling, snapshot or latest table.
        let mut partial = instance_run(
            &db,
            "partial",
            &[
                (
                    "node-a",
                    "方案 1",
                    "C-Value",
                    "keyword_result",
                    keywords(&["甲", "乙"]),
                ),
                (
                    "node-b",
                    "方案 2",
                    "RAKE",
                    "keyword_result__2",
                    keywords(&["乙", "全新"]),
                ),
            ],
        );
        partial["status"] = "partial".into();
        partial["artifacts"]
            .as_array_mut()
            .unwrap()
            .retain(|a| a["node_id"] != "node-b");
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &partial,
            25,
            "",
            &pick_keywords("node-b", ""),
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert!(
            field(&v["keyword_comparison"]["right"], "source").contains("所选实例缺少完整归档")
        );
        assert_eq!(
            v["keyword_comparison"]["right"]["result_key"],
            "keyword_result__2"
        );
        assert_eq!(v["keyword_comparison"]["right"]["node_id"], "node-b");

        // A record pointing at another run's artifact cannot supply its rows.
        let mut crossed = instance_run(
            &db,
            "crossed",
            &[
                (
                    "node-a",
                    "方案 1",
                    "C-Value",
                    "keyword_result",
                    keywords(&["甲", "乙"]),
                ),
                (
                    "node-b",
                    "方案 2",
                    "TF-IDF",
                    "keyword_result__2",
                    keywords(&["戊", "己"]),
                ),
            ],
        );
        crossed["artifacts"][1]["artifact_id"] = "artifact-right-node-b-keyword_result".into();
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &crossed,
            &right,
            25,
            "",
            &pick_keywords("node-b", ""),
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert!(field(&v["keyword_comparison"]["left"], "source").contains("所选实例缺少完整归档"));
        assert!(!v["keyword_comparison"]["full_diff"].is_object());

        // Unknown selections name the side rather than comparing something else.
        enrich(
            &mut v,
            Some(&db),
            dir.path(),
            &left,
            &right,
            25,
            "",
            &pick_keywords("ghost", ""),
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert!(
            field(&v["keyword_comparison"]["left"], "source").contains("基准运行中没有所选实例")
        );
        assert!(
            field(&v["keyword_comparison"]["right"], "source").contains("对照运行中没有所选实例")
        );
    }

    fn eligible_pair(v: &mut Value, db: &Connection, root: &Path, left: &Value, right: &Value) {
        enrich(
            v,
            Some(db),
            root,
            left,
            right,
            25,
            "",
            &pick_keywords("node-a", "node-b"),
        );
        assert_eq!(v["keyword_comparison"]["available"], true);
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":["全新"],"removed":["甲","乙"]})
        );
    }

    #[test]
    fn old_single_instance_snapshots_keep_their_existing_behavior() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = |words: &[&str]| {
            json!({"run_id":"legacy","comparison_snapshot":{"version":2,"keyword_scope":"project",
                "keyword_count":words.len(),"keyword_result":words}})
        };
        let a = snapshot(&["甲", "乙"]);
        let b = snapshot(&["甲", "丙"]);
        let mut v = json!({});
        enrich(
            &mut v,
            None,
            dir.path(),
            &a,
            &b,
            25,
            "",
            &Selections::default(),
        );
        let meta = &v["keyword_comparison"];
        assert_eq!(meta["available"], true);
        assert_eq!(meta["left"]["source"], "仅有榜单快照");
        assert_eq!(meta["left"]["result_key"], "keyword_result");
        assert_eq!(meta["right"]["result_key"], "keyword_result");
        assert!(meta["left"]["node_id"].is_null());
        assert_eq!(
            v["top_keyword_diff"],
            json!({"available":true,"added":["丙"],"removed":["乙"]})
        );
        let absent = json!({"run_id":"absent","comparison_snapshot":{"version":2,"keyword_cluster_result":0}});
        enrich(
            &mut v,
            None,
            dir.path(),
            &absent,
            &absent,
            25,
            "",
            &Selections::default(),
        );
        assert_eq!(v["keyword_comparison"]["left"]["source"], "未计算");
        assert!(v["keyword_comparison"]["left"]["result_key"].is_null());
        assert_eq!(v["top_keyword_diff"]["available"], false);
    }
}
