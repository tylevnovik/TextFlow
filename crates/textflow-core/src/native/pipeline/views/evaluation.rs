//! One pass in topological order, independent of editor order. Table references
//! identify concrete outputs. An empty successful table is different from a
//! missing output, so no lookup ever substitutes an earlier run's latest table.
use super::*;
use std::{collections::BTreeMap, sync::Arc};
use textflow_compute::{Tables, frame};

#[derive(Default, Debug, Clone)]
pub(in crate::native::pipeline) struct Problems(BTreeMap<String, (&'static str, String)>);
impl Problems {
    pub(in crate::native::pipeline) fn contains(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }
    pub(in crate::native::pipeline) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(in crate::native::pipeline) fn mark(
        &mut self,
        node: &Node,
        status: &'static str,
        why: String,
    ) {
        self.0.insert(node.node_id.clone(), (status, why));
    }
    pub(in crate::native::pipeline) fn annotate(&self, run: &mut Value) {
        if self.is_empty() {
            return;
        }
        run["status"] = "partial".into();
        let mut errors = vec![];
        let mut pending = false;
        if let Some(records) = run["node_runs"].as_array_mut() {
            for record in records {
                if let Some((state, why)) = self.0.get(field(record, "node_id")) {
                    record["status"] = (*state).into();
                    record["error_message"] = why.clone().into();
                    record["output_summary"] = why.clone().into();
                    record["output_previews"] = json!({});
                    record["output_ports"] = json!([]);
                    record["cache_hit"] = false.into();
                    pending |= *state == "awaiting_confirmation";
                    if *state == "failed" {
                        errors.push(format!("{} · {why}", field(record, "label")));
                    }
                }
            }
        }
        let message = format!(
            "部分完成，{} 个节点失败。{}",
            errors.len(),
            if pending {
                "完整报告等待确认。"
            } else {
                "请检查失败节点，其他分支的结果可用。"
            }
        );
        run["errors"] = json!(errors);
        run["output_summary"] = format!("{message} {}", field(run, "output_summary")).into();
        run["execution_plan"]["problems"] = json!(self.0);
        run["report_pending"] = pending.into();
        let time = run["ended_at"].clone();
        if let Some(logs) = run["logs"].as_array_mut() {
            logs.push(
                json!({"timestamp":time,"level":"warning","step":"工作流","message":message}),
            );
        }
    }
}

pub(in crate::native::pipeline) mod inputs;
#[derive(Debug, Clone)]
pub(in crate::native::pipeline) struct View {
    pub(super) node: String,
    method: &'static str,
    input_count: usize,
    pub(super) key: String,
    pub(super) label: String,
    pub(super) frame: Arc<Frame>,
    pub(super) elapsed: f64,
    inputs: Vec<String>,
    identity: Option<super::checkpoints::Identity>,
    decision: &'static str,
    source: Option<String>,
}
impl View {
    pub(super) fn operation(&self) -> textflow_compute::StageRun {
        let mut details = self.frame.audit.clone();
        details["timing_scope"] = "node".into();
        if let Some(id) = &self.identity {
            details["checkpoint_key"] = id.key.clone().into();
            details["checkpoint_input"] = id.input.clone().into();
            details["checkpoint_calculation"] = id.calculation.clone().into();
            details["checkpoint_decision"] = self.decision.into();
            if let Some(style) = &id.style {
                details["checkpoint_style"] = style.clone().into();
            }
        }
        if let Some(id) = &self.source {
            details["checkpoint_source"] = id.clone().into();
        }
        details["result_key"] = self.key.clone().into();
        details["input_tables"] = json!(self.inputs);
        details["columns"] = json!(self.frame.columns);
        textflow_compute::StageRun {
            method: self.method,
            duration_ms: self.elapsed,
            input_count: self.input_count,
            output_count: self.frame.rows.len(),
            details,
            samples: vec![],
        }
    }
    pub(in crate::native::pipeline) fn record(&self, report: &mut textflow_compute::Report) {
        report
            .operations
            .entry(format!("@{}", self.node))
            .or_insert_with(|| self.operation());
    }
    pub(in crate::native::pipeline) fn study_note(&self) -> Option<String> {
        self.frame.audit["study_note"]
            .as_str()
            .map(|msg| format!("{} · {msg}", self.label))
    }
    pub(in crate::native::pipeline) fn sheet(&self) -> Result<Sheet<'_>> {
        let mut sheet = Sheet::json(&self.key, &self.label, &self.frame.rows)?;
        if sheet.fields != self.frame.columns {
            sheet.fields = self.frame.columns.clone();
            sheet.measures = textflow_files::metrics::known(sheet.key, &sheet.fields).into();
        }
        Ok(sheet)
    }
}
#[derive(Default)]
pub(in crate::native::pipeline) struct Evaluation {
    pub(in crate::native::pipeline) views: Vec<View>,
    pub(in crate::native::pipeline) problems: Problems,
}
impl Evaluation {
    /// Path references retain the content digest and preview, not a duplicate
    /// full input. Explicit exports can still write their requested files.
    pub(in crate::native::pipeline) fn archive<'a>(&self, sheets: &[Sheet<'a>]) -> Vec<Sheet<'a>> {
        sheets
            .iter()
            .filter(|s| {
                !self
                    .views
                    .iter()
                    .any(|v| v.key == s.key && v.frame.audit["storage"] == "reference")
            })
            .cloned()
            .collect()
    }
    pub(in crate::native::pipeline) fn attach(&self, tables: &mut [history::Table]) -> Result<()> {
        for v in &self.views {
            if v.frame.audit["storage"] == "reference" {
                continue;
            }
            let table = tables
                .iter_mut()
                .find(|t| t.key == v.key)
                .context("缺少表格快照")?;
            if !v.frame.origins.is_empty() {
                table.attach(&v.inputs, &v.frame.origins)?;
            }
        }
        Ok(())
    }
}

struct Flow<'a> {
    checkpoints: Checkpoints,
    plan: &'a Plan,
    db: &'a Connection,
    tables: Option<&'a Tables>,
    control: &'a RunControl,
    available: HashMap<String, Arc<Frame>>,
}
impl Flow<'_> {
    fn read(&mut self, key: &str) -> Result<Arc<Frame>> {
        if let Some(frame) = self.available.get(key) {
            return Ok(frame.clone());
        }
        let t = self
            .tables
            .with_context(|| format!("没有可读取的上游表「{key}」"))?;
        let (len, _) = t.view(key, 0)?;
        frame::capacity(len, 1)?;
        let rows = t.view(key, len)?.1;
        let fields = if let Some(declared) = t.declared_columns.get(key) {
            declared.clone()
        } else if rows.is_empty() {
            frame::columns(key).iter().map(|s| s.to_string()).collect()
        } else {
            vec![]
        };
        let f = Arc::new(Frame::new(fields, rows)?);
        self.available.insert(key.into(), f.clone());
        Ok(f)
    }
    fn apply(&mut self, n: &Node) -> Result<Vec<View>> {
        let start = Instant::now();
        let c = &n.config;
        let kind = n.node_type.as_str();
        let plan = self.plan;
        let step = plan.after.get(&n.node_id);
        let ports: &[&str] = if let Some(step) = step {
            step.frame_ports()
        } else if kind == "table_input" {
            &[]
        } else if matches!(kind, "word_cloud" | "ranking_chart") {
            &["terms_in"]
        } else {
            super::frame_ports(plan, n)
        };
        let inputs = if kind == "compose_report" {
            plan.inputs(n)
                .map(|(s, k, _)| plan.result_key(s, k))
                .collect::<Vec<_>>()
        } else {
            ports
                .iter()
                .map(|port| {
                    if let Some(s) = step {
                        s.input_key(port)
                            .map(str::to_owned)
                            .with_context(|| format!("缺少输入 {port}"))
                    } else {
                        let (src, key, _) = plan
                            .inputs(n)
                            .find(|v| v.2 == *port)
                            .with_context(|| format!("缺少输入 {port}"))?;
                        Ok(plan.result_key(src, key))
                    }
                })
                .collect::<Result<Vec<String>>>()?
        };
        let args = inputs
            .iter()
            .map(|key| self.read(key))
            .collect::<Result<Vec<_>>>()?;
        let input_count = args.iter().map(|f| f.rows.len()).sum::<usize>();
        let title = field(c, "view_title").trim();
        let label = if title.is_empty() { &n.label } else { title };
        let control = self.control;
        let method = crate::views::NODES
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|v| v.1)
            .unwrap_or_else(|| match kind {
                "result_gate" => "按指标阈值判定",
                "conditional_router" => "按表格字段分流",
                "manual_review_gate" => "按复核任务快照判定",
                "join_results" => "多键哈希连接",
                _ => "Wasm · 表格插件",
            });
        let second = args.get(1).map(Arc::as_ref);
        let identity = self.checkpoints.identity(n, &inputs, &args);
        let prior = identity
            .as_ref()
            .and_then(|id| self.checkpoints.read(&id.key, &args, control));
        let mut source = None;
        let mut decision = "";
        control.check()?;
        let outputs = if let Some((run, mut frame)) = prior {
            decision = if super::presentation::refresh(n, label, &mut frame, control)? {
                "restyled"
            } else {
                "reused"
            };
            source = Some(run);
            vec![(n.outputs[0].port_id.as_str(), frame)]
        } else if let Some(step) = step {
            step.apply_frames(&args[0], second, control)?
        } else {
            let data = match kind {
                "table_input" if crate::native::table_source::is_input(field(c, "artifact_id")) => {
                    let (workspace, project) =
                        plan.access.as_ref().context("需要打开表格所属项目")?;
                    crate::native::table_source::read(
                        self.db,
                        workspace,
                        project,
                        field(c, "artifact_id"),
                        control,
                    )?
                }
                "table_input" => {
                    let names = if field(c, "artifact_id").is_empty() {
                        crate::views::pasted_columns(field(c, "table_text"))?
                    } else {
                        plan.history_headers
                            .get(field(c, "artifact_id"))
                            .map(|s| s.columns.clone())
                            .unwrap_or_default()
                    };
                    let mut data = super::source(self.db, c)?;
                    anyhow::ensure!(
                        !data.is_empty() || !names.is_empty(),
                        "这张历史表没有行，也未记录列名。请改选带列名的表。"
                    );
                    let available = data.len();
                    let subset = crate::views::history_indices(c)?;
                    if let Some(indices) = &subset {
                        data = indices
                            .iter()
                            .map(|&i| {
                                data.get_mut(i)
                                    .map(Value::take)
                                    .context("历史行号超出归档表")
                            })
                            .collect::<Result<_>>()?;
                    }
                    let mut f = Frame::new(names, data)?;
                    f.audit = json!({"artifact_id":field(c,"artifact_id"),"source":if field(c,"artifact_id").is_empty(){"paste"}else{"history"},
                        "history_rows":subset,"available_rows":available,"excluded_count":available-f.rows.len()});
                    f
                }
                "apply_review" => {
                    let ready = plan
                        .review_sets
                        .get(field(c, "review_set"))
                        .context("没有核定版本")?
                        .as_ref()
                        .map_err(|msg| anyhow::anyhow!("{msg}"))?;
                    frame::transform(kind, c, &args[0], Some(ready), control)?
                }
                "map_terms" => map_frame(&args[0], c, control)?,
                "compose_report" => panels::compose(plan, n, label, &inputs, &args, control)?,
                "ranking_chart" | "word_cloud" => {
                    let input = &args[0];
                    let limit = c["view_limit"].as_u64().context("请设置数量")? as usize;
                    let mut f = input.project(0..limit.min(input.rows.len()), control)?;
                    f.columns.extend([
                        "palette".into(),
                        "view_title".into(),
                        "view_spec".into(),
                        "layout_status".into(),
                    ]);
                    if kind == "word_cloud" {
                        f.columns.push("cloud_layout".into());
                    }
                    super::presentation::terms(&mut f, c, label)?;
                    let stats =
                        crate::figure::mark_term_layout(&n.outputs[0].port_id, &mut f.rows)?;
                    f.audit = json!({"limit":limit,"excluded_count":input.rows.len()-f.rows.len(),
                        "layout_count":stats.placed,"layout_omitted":f.rows.len()-stats.placed,
                        "layout_unmeasured":stats.unmeasured,"layout_no_room":stats.no_room});
                    f
                }
                _ => frame::transform(kind, c, &args[0], second, control)?,
            };
            vec![(n.outputs[0].port_id.as_str(), data)]
        };
        let mut views = vec![];
        for (base, frame) in outputs {
            let port = n
                .outputs
                .iter()
                .find(|p| super::super::plan::key(&p.port_id) == base)
                .with_context(|| format!("输出端口不存在 {base}"))?;
            let key = plan.result_key(n, &port.port_id);
            let label = if n.outputs.len() > 1 {
                format!("{label} · {}", port.label)
            } else {
                label.to_owned()
            };
            if source.is_none()
                && let Some(id) = &identity
            {
                control.check()?;
                // A checkpoint write failure must not fail the operation.
                decision = if self.checkpoints.save(&id.key, &frame).is_err() {
                    "transient"
                } else if self.checkpoints.incremental {
                    "computed"
                } else {
                    "full"
                };
            }
            let frame = Arc::new(frame);
            ensure!(!self.available.contains_key(&key), "表名冲突 {key}");
            views.push(View {
                node: n.node_id.clone(),
                method,
                input_count,
                key,
                label,
                frame,
                inputs: inputs.clone(),
                identity: identity.clone(),
                decision,
                source: source.clone(),
                elapsed: history::ms(start.elapsed().as_secs_f64() * 1000.),
            });
        }
        Ok(views)
    }
}

pub(in crate::native::pipeline) fn evaluate(
    plan: &Plan,
    db: &Connection,
    tables: Option<&Tables>,
    control: &RunControl,
    checkpoints: Checkpoints,
) -> Result<Evaluation> {
    let mut flow = Flow {
        checkpoints,
        plan,
        db,
        tables,
        control,
        available: HashMap::new(),
    };
    let mut out = Evaluation::default();
    if let Some(partial) = &plan.partial {
        out.problems = partial.problems.clone();
    }
    let mut success = false;
    let mut retained_cells = 0usize;
    for n in plan.ordered().filter(|n| plan.post(n)) {
        control.check_memory_now()?;
        if let Some((s, _, _)) = plan
            .inputs(n)
            .find(|(s, _, _)| out.problems.contains(&s.node_id))
        {
            out.problems.mark(
                n,
                "blocked",
                format!("依赖的「{}」未完成，未执行这一步。", s.label),
            );
            continue;
        }
        let prepared = plan.prerequisites.materialized.get(&n.node_id);
        let attempted = prepared
            .map_or_else(|| flow.apply(n), |v| Ok(v.clone()))
            .and_then(|list| {
                let cells = list
                    .iter()
                    .map(|v| v.frame.rows.len() * v.frame.columns.len())
                    .sum::<usize>();
                ensure!(
                    retained_cells.saturating_add(cells) <= 16_000_000,
                    "本次中间表累计超过 1600 万格，请先选列或按目标运行"
                );
                retained_cells += cells;
                Ok(list)
            });
        match attempted {
            Ok(views) => {
                for view in views {
                    flow.available.insert(view.key.clone(), view.frame.clone());
                    out.views.push(view);
                }
                success |= n.node_type != "table_input"
                    || !plan.graph.edges.iter().any(|e| e.from_node == n.node_id)
                    || plan.ordered().any(|s| {
                        SINKS.contains(&s.node_type.as_str())
                            && outputs::enabled(s)
                            && plan
                                .inputs(s)
                                .any(|(source, _, _)| source.node_id == n.node_id)
                    });
            }
            Err(e) => {
                // Stops and memory pressure concern the whole run.
                control.check_memory_now()?;
                out.problems.mark(n, "failed", format!("{e:#}"));
            }
        }
    }
    if !out.problems.is_empty() {
        if tables.is_none() && !success {
            let (id, (_, why)) = out
                .problems
                .0
                .iter()
                .find(|(_, v)| v.0 == "failed")
                .context("没有可执行的表格分支")?;
            let n = plan.graph.node(id).context("未找到失败节点")?;
            return Err(check::failure(n, why.clone()));
        }
        for n in plan
            .ordered()
            .filter(|n| SINKS.contains(&n.node_type.as_str()) && outputs::enabled(n))
        {
            if n.node_type == "save_html_report" {
                out.problems.mark(
                    n,
                    "awaiting_confirmation",
                    "部分分支未完成。核对可用结果并确认后，再生成报告。".into(),
                );
            } else if plan
                .inputs(n)
                .any(|(s, _, _)| out.problems.contains(&s.node_id))
            {
                out.problems
                    .mark(n, "blocked", "上游未完成，跳过本次导出。".into());
            }
        }
    }
    Ok(out)
}
