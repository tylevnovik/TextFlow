//! Compiled corpus branches. Read-only consumers share their parent, the last
//! consumer may take ownership. Never apply a sample or metadata edit on the
//! other side of a route.
use super::{
    CorpusStep, Document, StageRun, Tables, lookup,
    partitions::{Split, TimeBucket},
    selection::{Assignment, Selection},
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
    DocumentMetadata(super::metadata::MetadataTable),
    SelectDocuments(super::keys::ByDocumentId),
    SelectPartition(Selection),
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

/// Preserve the document operator identity across analysis routes. A stream
/// failure stops one tokenizer, not another consumer of the same partition.
#[derive(Debug)]
pub enum CorpusFailure {
    Node(String),
    Stream(usize),
}
impl std::fmt::Display for CorpusFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Node(_) => write!(f, "未能处理此语料分支"),
            Self::Stream(n) => write!(f, "第 {n} 条分词路径没有可用文档"),
        }
    }
}

#[derive(Default)]
struct Streams<'a> {
    assignments: HashMap<&'a str, Assignment<'a>>,
    ordinals: HashMap<&'static str, usize>,
    uses: HashMap<Wire, usize>,
    data: HashMap<Wire, Arc<Vec<Document>>>,
}
impl Streams<'_> {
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
        control: &crate::RunControl,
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
            let prior = t.document_changes.len();
            let op = node
                .apply(&mut streams, t, preview, control)
                .with_context(|| CorpusFailure::Node(node.id.clone()))?;
            for group in &mut t.document_changes[prior..] {
                group.node = Some(node.id.clone());
            }
            ops.insert(format!("@{}", node.id), op);
        }
        *docs = Arc::unwrap_or_clone(streams.read(&self.output)?);
        Ok(())
    }
}

impl Instruction {
    fn apply<'a>(
        &'a self,
        streams: &mut Streams<'a>,
        t: &mut Tables,
        preview: bool,
        control: &crate::RunControl,
    ) -> Result<StageRun> {
        control.check()?;
        let clock = Instant::now();
        let input = streams.read(&self.inputs[0])?;
        let n = input.len();
        let op = match &self.action {
            Operation::Process(step) => {
                let mut seq = Arc::unwrap_or_clone(input);
                let mut trace = BTreeMap::new();
                super::apply(std::slice::from_ref(step), &mut seq, t, &mut trace, preview)?;
                streams.publish(&self.id, false, seq);
                trace.pop_first().context("缺少处理记录")?.1
            }
            Operation::ConditionalRouter(cfg) => {
                let predicate = cfg.compile()?;
                let (hit, miss): (Vec<_>, Vec<_>) = Arc::unwrap_or_clone(input)
                    .into_iter()
                    .partition(|d| predicate.matches(&lookup(d, cfg.field.trim())));
                let summary = cfg.summary(&predicate, hit.len(), miss.len(), true);
                if preview {
                    let mut audit = super::Log::new(true);
                    for d in &miss {
                        audit.push(d, "转入不匹配出口，仍可由另一分支使用");
                    }
                    audit.finish(t, "conditional_router");
                }
                let mut run = StageRun::elapsed(clock, "按语料字段分流", n, hit.len());
                run.details = summary.clone();
                if preview {
                    run.samples = sample(&hit);
                    run.details["unmatched_preview"] = Value::Array(sample(&miss));
                }
                t.extra.insert("conditional_route_summary", vec![summary]);
                streams.publish(&self.id, false, hit);
                streams.publish(&self.id, true, miss);
                run
            }
            Operation::MergeCorpora(cfg) => {
                ensure!(
                    matches!(cfg.strategy.as_str(), "" | "append" | "dedupe"),
                    "未知语料合并策略"
                );
                let mut out = Arc::unwrap_or_clone(input);
                for base in &self.inputs[1..] {
                    out.extend(Arc::unwrap_or_clone(streams.read(base)?));
                }
                let total = out.len();
                let mut seen = HashSet::new();
                let mut audit = super::Log::new(preview);
                out.retain(|d| {
                    let keep = seen.insert(d.doc_id.clone());
                    if !keep {
                        audit.push(d, "多个输入包含同一篇，保留先到达的副本");
                    }
                    keep
                });
                audit.finish(t, "merge_corpora");
                ensure!(
                    cfg.strategy == "dedupe" || out.len() == total,
                    "合并后有重复文档编号，请选择去重追加或先区分来源"
                );
                let mut run = StageRun::elapsed(clock, "按连线顺序合并语料", total, out.len());
                run.details = json!({"strategy":cfg.strategy,"inputs":self.inputs.len(),"removed":total-out.len()});
                if preview {
                    run.samples = sample(&out);
                }
                streams.publish(&self.id, false, out);
                run
            }
            Operation::SelectDocuments(cfg) => {
                let mut audit = super::Log::new(preview);
                let (out, details) = cfg.apply(Arc::unwrap_or_clone(input), &mut audit, control)?;
                audit.finish(t, "select_documents");
                let mut run = StageRun::elapsed(clock, "按表中编号回选文档", n, out.len());
                run.details = details;
                if preview {
                    run.samples = sample(&out);
                }
                streams.publish(&self.id, false, out);
                run
            }
            Operation::SelectPartition(cfg) => {
                let link = streams
                    .assignments
                    .get(cfg.assignment.as_str())
                    .context("请连接已生成的分配表")?;
                let mut audit = super::Log::new(preview);
                let (out, details) = cfg.apply(
                    &self.inputs[0],
                    link,
                    t,
                    Arc::unwrap_or_clone(input),
                    &mut audit,
                )?;
                audit.finish(t, "select_partition");
                let mut run = StageRun::elapsed(
                    clock,
                    if details["metadata_field"].is_string() {
                        "按编号写入分组字段"
                    } else {
                        "按编号回选文档"
                    },
                    n,
                    out.len(),
                );
                run.details = details;
                if preview {
                    run.samples = sample(&out);
                }
                streams.publish(&self.id, false, out);
                run
            }
            op => {
                let mut projection = None;
                let (key, column, method, rows) = match op {
                    Operation::DocumentMetadata(cfg) => {
                        let out = cfg.read(&input, control)?;
                        projection = Some((out.columns, out.details));
                        (
                            "document_fields",
                            "doc_id",
                            "按当前语料提取文档字段",
                            out.rows,
                        )
                    }
                    Operation::BucketByTime(cfg) => (
                        "time_bucket_assignments",
                        "time_bucket",
                        "时间分桶",
                        cfg.assign(&input)?,
                    ),
                    Operation::SplitCorpus(cfg) => (
                        "split_assignments",
                        "split_name",
                        cfg.method(),
                        cfg.assign(&input)?,
                    ),
                    _ => unreachable!(),
                };
                let ordinal = streams.ordinals.entry(key).or_insert(0);
                *ordinal += 1;
                let instance = crate::result_key(key, *ordinal);
                let mut run = StageRun::elapsed(clock, method, n, rows.len());
                if preview {
                    run.samples = rows.iter().take(5).cloned().collect();
                }
                if let Some((columns, details)) = projection {
                    run.details = details;
                    t.declared_columns.insert(instance.clone(), columns);
                } else {
                    run.details = json!({"assigned":rows.len(),"unassigned":n-rows.len(),"field":column,
                    "unassigned_reason":if n==rows.len(){""}else{"未填写年份或无法读为整数"}});
                    streams.assignments.insert(
                        self.id.as_str(),
                        Assignment {
                            source: &self.inputs[0],
                            base: key,
                            key: instance.clone(),
                            column,
                        },
                    );
                }
                if *ordinal == 1 {
                    ensure!(
                        t.extra.insert(key, rows).is_none(),
                        "重复的数据表 {instance}"
                    );
                } else {
                    let mut table = Box::<Tables>::default();
                    table.extra.insert(key, rows);
                    let label = format!("{} · {}", crate::exchange::table_label(key), ordinal);
                    ensure!(
                        t.instances
                            .insert(
                                instance,
                                crate::Instance {
                                    label,
                                    base: key,
                                    rows: table
                                }
                            )
                            .is_none(),
                        "分配表编号重复"
                    );
                }
                run
            }
        };
        Ok(op)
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
        program.run(&mut out, &mut tables, &mut trace, true, &Default::default())?;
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
                    false,
                    &Default::default()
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
            &Default::default(),
        )?;
        assert_eq!(out.len(), source.len());
        Ok(())
    }
}
