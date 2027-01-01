//! One analytical projection of a prepared token stream. The common case
//! can still consume owned tokens. Additional projections borrow the same
//! corpus and get their own typed tables, vector axes and timing information.
use super::*;
mod counts;
pub(crate) mod plan;
mod vector_audit;
use plan::PassNeeds;

/// A precise operator address within a Compute request. Indices count
/// from one within the current route. The app resolves them to node IDs.
#[derive(Debug)]
pub struct AnalysisFailure {
    pub operator: &'static str,
    pub route: usize,
    pub pass: usize,
    message: String,
}
impl std::fmt::Display for AnalysisFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
pub(super) fn at(kind: &'static str) -> impl FnOnce(anyhow::Error) -> anyhow::Error {
    move |e| {
        let message = e.to_string();
        e.context(AnalysisFailure {
            operator: kind,
            route: 1,
            pass: 1,
            message,
        })
    }
}

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Computed {
    #[serde(skip)]
    pub shared: Vec<&'static str>,
    pub checkpoints: std::collections::BTreeMap<String, String>,
    pub tables: Tables,
    pub operations: std::collections::BTreeMap<String, StageRun>,
    pub clusters: Clusters,
    pub batches: Vec<&'static str>,
    pub statistics_ms: f64,
    pub vectors_ms: f64,
    pub parallel_branches: bool,
}

pub(super) enum Rows<'a> {
    Unique(&'a mut [prepare::Prepared]),
    Shared(&'a [prepare::Prepared]),
}
impl Rows<'_> {
    fn view(&self) -> &[prepare::Prepared] {
        match self {
            Self::Unique(rows) => rows,
            Self::Shared(rows) => rows,
        }
    }
}

pub(super) struct Execution<'a> {
    pub stream: Option<String>,
    pub sources: &'a language::Sources,
    pub token_count: usize,
    pub parallelism: usize,
    pub labels: &'a contrast::Labels,
    pub control: &'a RunControl,
}
/// Callbacks may borrow a SQLite transaction. Only the coordinator emits
/// progress, and all spawned work is joined before returning any error.
pub(super) fn pair<A: Send, B: Send>(
    left: impl FnOnce(&mut dyn FnMut(f32, &'static str)) -> A + Send,
    right: impl FnOnce(&mut dyn FnMut(f32, &'static str)) -> B + Send,
    report: &mut dyn FnMut(f32, &'static str),
) -> Result<(A, B)> {
    std::thread::scope(|scope| {
        let (send, recv) = std::sync::mpsc::channel();
        let job = std::thread::Builder::new()
            .name("textflow-projections".to_owned())
            .spawn_scoped(
                scope,
                runtime::bind_pool(move || {
                    runtime::install(|| {
                        rayon::join(
                            || {
                                left(&mut |step, msg| {
                                    let _ = send.send((0usize, step, msg));
                                })
                            },
                            || {
                                right(&mut |step, msg| {
                                    let _ = send.send((1usize, step, msg));
                                })
                            },
                        )
                    })
                }),
            )?;
        let mut work = [0f32; 2];
        for (index, step, msg) in recv {
            work[index] = work[index].max(((step - 0.50) / 0.42).clamp(0., 1.));
            report(work[0] + work[1], msg);
        }
        job.join()
            .map_err(|_| anyhow::anyhow!("分析分支工作线程异常退出"))
    })
}

impl Execution<'_> {
    fn inference(
        &self,
        spec: &semantic::Plan,
        docs: &[prepare::Prepared],
        emit: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        let timer = Instant::now();
        let mut out = Computed::default();
        self.sources
            .project(
                spec,
                docs,
                self.control,
                &mut out.tables,
                &mut out.operations,
                emit,
            )
            .map_err(|e| {
                if let Some(failure) = e.downcast_ref::<crate::semantic::ConsumerFailure>() {
                    at(failure.operator)(e)
                } else {
                    e
                }
            })?;
        out.vectors_ms = timer.elapsed().as_secs_f64() * 1000.;
        Ok(out)
    }

    pub(super) fn fresh(
        &self,
        mut input: Rows<'_>,
        needs: PassNeeds<'_>,
        matrix: Option<&features::Shared<'_>>,
        report: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        let options = needs.options;
        let Execution {
            stream: _,
            sources,
            token_count,
            parallelism,
            labels,
            control,
        } = *self;
        if let Some(spec) = options.semantic.as_deref()
            && plan::gpu(options)
            && (options.uses_vectors()
                || counts::Plan::new(options).has_raw()
                || options.group_compare.is_some()
                || options.keyness.is_some())
            && parallelism > 1
            && rayon::current_thread_index().is_none()
            && control.parallel_branches(token_count, 1_000_000)
        {
            let docs = input.view();
            let mut classic = options.clone();
            classic.semantic = None;
            let (cpu, gpu) = pair(
                |emit| self.fresh(Rows::Shared(docs), needs.remaining(&classic), matrix, emit),
                |emit| self.inference(spec, docs, emit),
                &mut |work, msg| report(0.50 + work * 0.21, msg),
            )?;
            control.check()?;
            let mut out = cpu?;
            out.attach_inference(gpu?);
            out.parallel_branches = true;
            out.batches.push("parallel_inference");
            return Ok(out);
        }
        // Keep the last 26 percentage points for language inference, which
        // follows *all* statistics, including late network/technology steps.
        // Some independent classical analyses have overlapping milestones.
        let mut last = 0.50_f32;
        let mut emit = |fraction: f32, message| {
            last = last.max(fraction.min(0.92));
            report(last, message);
        };
        let mut progress = |fraction: f32, message| {
            let fraction = if options.semantic.is_some() {
                0.50 + (fraction - 0.50) * (0.16 / 0.42)
            } else {
                fraction
            };
            emit(fraction, message);
        };
        let docs = input.view();
        let mut result = Computed::default();
        let mut statistics_ms = 0.;
        control.check()?;
        let counts = counts::Plan::new(options);
        let raw_counts = counts.has_raw();
        let mut statistics = None;
        if options.uses_vectors() {
            let overlap =
                parallelism > 1 && raw_counts && control.parallel_branches(token_count, 2_000_000);
            progress(
                0.56,
                match (overlap, needs.keywords.is_some()) {
                    (true, true) => "并行统计词项与提取关键词",
                    (true, false) => "并行统计词项与 TF-IDF 特征",
                    (false, true) => "提取关键词与术语",
                    (false, false) => "计算 TF-IDF 特征与文档关联",
                },
            );
            control.check()?;
            let mut vectors = |mut notify: &mut dyn FnMut(f32, &'static str)| -> Result<()> {
                let start = Instant::now();
                let parallel = features::project(
                    (docs, matrix, control),
                    needs,
                    &mut result.tables,
                    &mut result.clusters,
                    &mut result.operations,
                    &mut notify,
                )?;
                result.vectors_ms = start.elapsed().as_secs_f64() * 1000.;
                result.parallel_branches = overlap || parallel;
                Ok(())
            };
            if overlap {
                // Only the coordinator can borrow the caller's progress callback.
                let (projected, outputs) = runtime::install(|| {
                    rayon::join(
                        || vectors(&mut |_, _| {}),
                        || {
                            let start = Instant::now();
                            let rows = counts.borrowed(docs);
                            statistics_ms = start.elapsed().as_secs_f64() * 1000.;
                            rows
                        },
                    )
                });
                projected?;
                statistics = Some(outputs);
            } else {
                vectors(&mut progress)?;
            }
            result.record_vectors(needs, docs.len());
        }
        let Computed {
            mut tables,
            mut operations,
            mut batches,
            clusters,
            vectors_ms,
            parallel_branches,
            ..
        } = result;
        if options.cluster_evaluation {
            batches.push("cluster_evaluation");
        }
        if options.group_compare.is_some() || options.keyness.is_some() {
            progress(0.75, "计算分组词频与关键性");
            control.check()?;
            labels.run(docs, None, options, &mut tables, &mut operations);
            batches.push("group_statistics");
        }
        if raw_counts && statistics.is_none() {
            progress(0.78, "统计词频、文档、年份和共现");
            control.check()?;
            let start = Instant::now();
            statistics = Some(counts.scan(&mut input));
            statistics_ms = start.elapsed().as_secs_f64() * 1000.;
        }
        let docs = input.view();
        let mut frequency_total = token_count;
        if let (Some(cfg), Some(req)) = (&options.focus, counts.focused) {
            progress(0.84, "按候选词聚焦和统计");
            control.check()?;
            let output = cfg.run(docs, &mut tables, req, &mut operations, options, labels);
            let all = statistics.get_or_insert_with(Default::default);
            if req.frequency {
                all.0 = output.rows.0;
                frequency_total = output.total;
            }
            if req.by_document {
                all.1 = output.rows.1;
            }
            if req.by_year {
                all.2 = output.rows.2;
            }
            batches.push("focus_terms");
        }
        if let Some(rows) = statistics {
            counts::publish(rows, docs, frequency_total, &options.tuning, &mut tables);
            batches.push("token_statistics");
        }
        if options.cooccurrence {
            progress(0.86, "汇总词对、覆盖篇数和关联强度");
            let info = associations::project(docs, sources, options, &mut tables, control)
                .map_err(at("cooccurrence_analysis"))?;
            if info.details["focused"] == true
                && let Some(run) = operations.get_mut("focused_statistics")
            {
                run.output_count += info.output_count;
                run.duration_ms += info.duration_ms;
            }
            statistics_ms += info.duration_ms;
            operations.insert("cooccurrence_analysis".into(), info);
            if !batches.contains(&"token_statistics") {
                batches.push("token_statistics");
            }
        }
        if let Some(network) = &options.network {
            progress(0.88, "分析网络与社群");
            control.check()?;
            network.run(&mut tables, &mut operations, control, &options.tuning);
            control.check()?;
            batches.push("network");
        }
        if let Some(tech) = &options.technology {
            progress(0.92, "计算技术指标与分类依据");
            control.check()?;
            tech.run(&mut tables, &mut operations, &options.tuning)
                .map_err(at("technology_indicators"))?;
            batches.push("technology");
        }

        let inference = options
            .semantic
            .as_deref()
            .map(|spec| self.inference(spec, docs, &mut emit))
            .transpose()?;
        let mut out = Computed {
            shared: Vec::new(),
            checkpoints: Default::default(),
            tables,
            operations,
            clusters,
            batches,
            parallel_branches,
            statistics_ms,
            vectors_ms,
        };
        if let Some(inference) = inference {
            out.attach_inference(inference);
        }
        Ok(out)
    }
}

impl Computed {
    fn attach_inference(&mut self, mut result: Self) {
        result.tables.split_projection(&mut self.tables, |_| true);
        self.operations.append(&mut result.operations);
        self.batches.push("semantic_inference");
        self.vectors_ms += result.vectors_ms;
    }
}
