//! Compiled corpus branches. Read-only consumers share their parent, the last
//! consumer may take ownership. Never apply a sample or metadata edit on the
//! other side of a route.
use super::{
    CorpusStep, Document, StageRun, Tables, lookup,
    partitions::{Split, TimeBucket},
};
use crate::Condition;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Wire {
    pub node: String,
    #[serde(default)]
    pub unmatched: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Merge {
    strategy: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", content = "config", rename_all = "snake_case")]
pub enum Operation {
    Process(CorpusStep),
    ConditionalRouter(Condition),
    MergeCorpora(Merge),
    BucketByTime(TimeBucket),
    SplitCorpus(Split),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instruction {
    pub id: String,
    pub inputs: Vec<Wire>,
    pub action: Operation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub root: String,
    pub stages: Vec<Instruction>,
    pub output: Wire,
}

#[derive(Default)]
struct Streams {
    uses: HashMap<Wire, usize>,
    data: HashMap<Wire, Arc<Vec<Document>>>,
}
impl Streams {
    fn publish(&mut self, node: &str, unmatched: bool, docs: Vec<Document>) {
        let wire = Wire {
            node: node.to_string(),
            unmatched,
        };
        if self.uses.contains_key(&wire) {
            self.data.insert(wire, Arc::new(docs));
        }
    }
    fn read(&mut self, wire: &Wire) -> Result<Arc<Vec<Document>>> {
        let n = self.uses.get_mut(wire).context("语料端口未连接")?;
        *n -= 1;
        if *n == 0 {
            self.data.remove(wire)
        } else {
            self.data.get(wire).cloned()
        }
        .with_context(|| format!("上游语料 {} 尚未生成或端口不正确", wire.node))
    }
}
fn sample(docs: &[Document]) -> Vec<Value> {
    docs.iter().take(5).map(|d|json!({"doc_id":d.doc_id,"title":d.title,"year":d.year,"institution":d.institution})).collect()
}
impl Program {
    pub(crate) fn run(
        &self,
        docs: &mut Vec<Document>,
        t: &mut Tables,
        ops: &mut BTreeMap<String, StageRun>,
        preview: bool,
    ) -> Result<()> {
        let mut streams = Streams::default();
        for w in self
            .stages
            .iter()
            .flat_map(|s| &s.inputs)
            .chain(std::iter::once(&self.output))
        {
            *streams.uses.entry(w.clone()).or_default() += 1;
        }
        let mut ids = HashSet::from([self.root.as_str()]);
        streams.publish(&self.root, false, std::mem::take(docs));
        for node in &self.stages {
            ensure!(ids.insert(&node.id), "语料分支节点编号重复");
            ensure!(
                !node.inputs.is_empty()
                    && (node.inputs.len() == 1
                        || matches!(node.action, Operation::MergeCorpora(_))),
                "请检查语料分支的输入数量"
            );
            let clock = Instant::now();
            let input = streams.read(&node.inputs[0])?;
            let n = input.len();
            let op = match &node.action {
                Operation::Process(step) => {
                    let mut seq = Arc::unwrap_or_clone(input);
                    let mut trace = BTreeMap::new();
                    super::apply(std::slice::from_ref(step), &mut seq, t, &mut trace, preview)?;
                    streams.publish(&node.id, false, seq);
                    trace.pop_first().context("缺少处理记录")?.1
                }
                Operation::ConditionalRouter(cfg) => {
                    let predicate = cfg.compile()?;
                    let (hit, miss): (Vec<_>, Vec<_>) = Arc::unwrap_or_clone(input)
                        .into_iter()
                        .partition(|d| predicate.matches(&lookup(d, cfg.field.trim())));
                    let summary = cfg.summary(&predicate, hit.len(), miss.len(), true);
                    let mut run = StageRun::elapsed(clock, "按语料字段分流", n, hit.len());
                    run.details = summary.clone();
                    if preview {
                        run.samples = sample(&hit);
                        run.details["unmatched_preview"] = Value::Array(sample(&miss));
                    }
                    t.extra.insert("conditional_route_summary", vec![summary]);
                    streams.publish(&node.id, false, hit);
                    streams.publish(&node.id, true, miss);
                    run
                }
                Operation::MergeCorpora(cfg) => {
                    ensure!(
                        matches!(cfg.strategy.as_str(), "" | "append" | "dedupe"),
                        "未知语料合并策略"
                    );
                    let mut out = Arc::unwrap_or_clone(input);
                    for base in &node.inputs[1..] {
                        out.extend(Arc::unwrap_or_clone(streams.read(base)?));
                    }
                    let total = out.len();
                    let mut seen = HashSet::new();
                    out.retain(|d| seen.insert(d.doc_id.clone()));
                    ensure!(
                        cfg.strategy == "dedupe" || out.len() == total,
                        "合并后有重复文档编号，请选择去重追加或先区分来源"
                    );
                    let mut run = StageRun::elapsed(clock, "按连线顺序合并语料", total, out.len());
                    run.details = json!({"strategy":cfg.strategy,"inputs":node.inputs.len(),"removed":total-out.len()});
                    if preview {
                        run.samples = sample(&out);
                    }
                    streams.publish(&node.id, false, out);
                    run
                }
                op => {
                    let (key, method, rows) = match op {
                        Operation::BucketByTime(cfg) => {
                            ("time_bucket_assignments", "时间分桶", cfg.assign(&input)?)
                        }
                        Operation::SplitCorpus(cfg) => {
                            ("split_assignments", cfg.method(), cfg.assign(&input)?)
                        }
                        _ => unreachable!(),
                    };
                    ensure!(!t.extra.contains_key(key), "重复的数据表 {key}");
                    let mut run = StageRun::elapsed(clock, method, n, rows.len());
                    if preview {
                        run.samples = rows.iter().take(5).cloned().collect();
                    }
                    t.extra.insert(key, rows);
                    run
                }
            };
            ops.insert(format!("@{}", node.id), op);
        }
        *docs = Arc::unwrap_or_clone(streams.read(&self.output)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parallel_branches_routing_and_merge_use_their_actual_upstream() -> Result<()> {
        let mut graph = json!({"root":"a","stages":[
            {"id":"r","inputs":[{"node":"a"}],"action":{"step":"conditional_router","config":{"field":"year","operator":"gte","value":2020}}},
            {"id":"s","inputs":[{"node":"r"}],"action":{"step":"process","config":{"step":"sample_corpus","config":{"sample_size":1}}}},
            {"id":"m","inputs":[{"node":"s"},{"node":"r","unmatched":true}],"action":{"step":"merge_corpora","config":{"strategy":"append"}}},
            {"id":"b","inputs":[{"node":"m"}],"action":{"step":"bucket_by_time","config":{"field":"year"}}},
            {"id":"t","inputs":[{"node":"a"}],"action":{"step":"split_corpus","config":{}}}],
            "output":{"node":"m"}});
        let source = (0..12)
            .map(|i| Document {
                doc_id: i.to_string(),
                year: Some(2016 + i),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut out = source.clone();
        let (mut tables, mut trace) = (Tables::default(), BTreeMap::new());
        let program: Program = serde_json::from_value(graph.clone())?;
        program.run(&mut out, &mut tables, &mut trace, true)?;
        assert_eq!(out.len(), 5);
        assert_eq!(out[1].year, Some(2016));
        assert_eq!(tables.extra["split_assignments"].len(), 12);
        assert_eq!(tables.extra["time_bucket_assignments"].len(), 5);
        assert_eq!(trace["@r"].details["unmatched_count"], 4);
        graph["stages"][2]["inputs"][1] = json!({"node":"a"});
        let program: Program = serde_json::from_value(graph.clone())?;
        assert!(
            program
                .run(
                    &mut source.clone(),
                    &mut Tables::default(),
                    &mut BTreeMap::new(),
                    false
                )
                .is_err()
        );
        graph["stages"][2]["action"]["config"]["strategy"] = "dedupe".into();
        let program: Program = serde_json::from_value(graph)?;
        let mut out = source.clone();
        program.run(
            &mut out,
            &mut Tables::default(),
            &mut BTreeMap::new(),
            false,
        )?;
        assert_eq!(out.len(), source.len());
        Ok(())
    }
}
