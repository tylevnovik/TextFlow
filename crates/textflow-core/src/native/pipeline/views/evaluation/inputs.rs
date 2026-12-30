//! Materialize acyclic table prerequisites once, before the query snapshot.
//! Keep the actual frames, including their row origins. Later consumers and
//! the archive must see those exact bytes, even if a referenced file changes.
use super::*;
use crate::native::pipeline::{self as pipeline, recovery::failed_node};
use std::collections::HashSet;
use textflow_compute::{CorpusOperation, Options};

#[derive(Default, Debug)]
pub(in crate::native::pipeline) struct Inputs {
    pub(in crate::native::pipeline) required: HashSet<String>,
    pub(super) materialized: HashMap<String, Vec<View>>,
}

pub(in crate::native::pipeline) fn prerequisites(plan: &Plan) -> Result<Inputs> {
    let mut inputs = Inputs::default();
    let needed = &mut inputs.required;
    let mut visit = Vec::new();
    for n in plan.ordered() {
        let source = match n.node_type.as_str() {
            "select_documents" => plan.producer_of(n, "table_in"),
            "focus_terms" => plan
                .producer_of(n, "term_table_in")
                .filter(|(s, _)| s.node_type == "term_set"),
            _ => None,
        };
        if let Some((table, _)) = source {
            visit.push((n, table));
        }
    }
    while let Some((target, n)) = visit.pop() {
        if needed.insert(n.node_id.clone()) {
            if n.bypassed() || !is_view(&n.node_type) && !pipeline::plan::is_table_step(n) {
                return Err(check::failure(
                    target,
                    format!(
                        "「{}」需要先确定本次语料或候选词。请从文件、粘贴表格或历史结果接入上游表。若要使用「{}」的本次结果，可先运行到该表，再用数据表输入选择这次产物。",
                        target.label, n.label
                    ),
                ));
            }
            for (parent, _, _) in plan.inputs(n) {
                visit.push((target, parent));
            }
        }
    }
    Ok(inputs)
}

pub(in crate::native::pipeline) fn prepare(
    plan: &mut Plan,
    db: &Connection,
    control: &RunControl,
    checkpoints: Checkpoints,
) -> Result<()> {
    let mut flow = Flow {
        checkpoints,
        plan,
        db,
        tables: None,
        control,
        available: HashMap::new(),
    };
    let mut materialized = HashMap::new();
    let mut cells = 0;
    for n in plan
        .ordered()
        .filter(|n| plan.prerequisites.required.contains(&n.node_id))
    {
        control.check_memory_now()?;
        let views = flow
            .apply(n)
            .and_then(|views| {
                for v in &views {
                    cells += v.frame.rows.len() * v.frame.columns.len();
                    ensure!(
                        cells <= 16_000_000,
                        "分析前的表格合计超过 1600 万格，请先筛选或选列"
                    );
                    flow.available.insert(v.key.clone(), v.frame.clone());
                }
                Ok(views)
            })
            .map_err(|e| failed_node(n, e))?;
        materialized.insert(n.node_id.clone(), views);
    }
    // A compiled route may use different local output ordinals. Look up by
    // the canvas node id once, then share the same immutable list across passes.
    let mut terms = HashMap::<String, Arc<[String]>>::new();
    for n in plan
        .ordered()
        .filter(|n| n.node_type == "term_set" && plan.prerequisites.required.contains(&n.node_id))
    {
        let t = &materialized[&n.node_id][0].frame;
        let words = t
            .rows
            .iter()
            .map(|r| {
                r["term"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .context("候选词集合格式有误")
            })
            .collect::<Result<Vec<_>>>()?;
        terms.insert(n.node_id.clone(), words.into());
    }
    let mut by_id = HashMap::<String, Arc<[String]>>::new();
    if let Some(program) = &plan.options.corpus_graph {
        for step in &program.stages {
            if let CorpusOperation::SelectDocuments(cfg) = &step.action {
                let n = plan.graph.node(&step.id).context("回选步骤不存在")?;
                let (src, port) = plan.producer_of(n, "table_in").context("请先连接编号表")?;
                let key = plan.result_key(src, port);
                let t = flow.available.get(&key).context("未生成文档编号表")?;
                by_id.insert(
                    step.id.clone(),
                    cfg.bind(t, control).map_err(|e| failed_node(n, e))?,
                );
            }
        }
    }
    fn bind(
        o: &mut Options,
        terms: &HashMap<String, Arc<[String]>>,
        by_id: &HashMap<String, Arc<[String]>>,
    ) -> Result<()> {
        if let Some(set) = o.focus.as_mut().and_then(|f| f.term_set.as_mut()) {
            set.terms = Some(
                terms
                    .get(set.source_node.as_str())
                    .context("缺少候选词集合")?
                    .clone(),
            );
        }
        if let Some(program) = &mut o.corpus_graph {
            for step in &mut program.stages {
                if let CorpusOperation::SelectDocuments(cfg) = &mut step.action {
                    cfg.ids = Some(by_id.get(&step.id).context("缺少文档编号集合")?.clone());
                }
            }
        }
        for pass in &mut o.analysis_passes {
            bind(&mut pass.options, terms, by_id)?;
        }
        for route in &mut o.text_routes {
            bind(&mut route.options, terms, by_id)?;
        }
        Ok(())
    }
    drop(flow);
    bind(&mut plan.options, &terms, &by_id)?;
    plan.prerequisites.materialized = materialized;
    Ok(())
}
