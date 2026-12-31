//! Plan cache hits first, then choose common intermediates and at most
//! one overlapping pair. Publish independent outputs in request order.
use super::publish;
use crate::{
    Options, StageRun,
    branches::Pending,
    features, prepare,
    projection::{Computed, Execution, Rows, plan::can_pair},
};
use anyhow::Result;
use std::time::Instant;
use textflow_kernels::runtime;

impl Execution<'_> {
    fn project_at(
        &self,
        index: usize,
        input: Rows<'_>,
        plan: Pending<'_>,
        matrix: Option<&features::Shared<'_>>,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        self.calculate(input, plan, matrix, progress)
            .map_err(|mut e| {
                if let Some(scope) = e.downcast_mut::<crate::AnalysisFailure>() {
                    scope.pass = index;
                }
                e
            })
    }

    pub fn analyze(
        &self,
        docs: &mut [prepare::Prepared],
        options: &Options,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        if options.analysis_passes.is_empty() {
            let plan = self.lookup(options, docs)?;
            return self.calculate(Rows::Unique(docs), plan, None, progress);
        }
        let (first, rest) = options.analysis_passes.split_first().unwrap();
        progress(0.51, "核对分析分支与共享输入");
        let main = self.lookup(options, docs)?;
        let second = self.lookup(&first.options, docs)?;
        let later = rest
            .iter()
            .map(|p| self.lookup(&p.options, docs))
            .collect::<Result<Vec<_>>>()?;
        let pending = [&main, &second]
            .into_iter()
            .chain(&later)
            .filter_map(Pending::needs);
        let built = Instant::now();
        let shared = features::Shared::compile(docs, pending, self.control)?;
        let millis = built.elapsed().as_secs_f64() * 1000.;
        let matrix = shared.as_ref();
        let docs = &*docs;
        // A caller already inside Rayon must stay available to its pool.
        // Blocking that worker to pump progress from the same pool can
        // deadlock several concurrent requests. Kernels still parallelize.
        let parallel = self.parallelism > 1
            && rayon::current_thread_index().is_none()
            && self.control.parallel_branches(self.token_count, 1_000_000)
            && main.needs().is_some()
            && second.needs().is_some()
            && can_pair(options, &first.options);
        // Only the coordinator may invoke progress (it can borrow a DB
        // connection). Each projection reports 0.50..0.92 in its own space.
        let weight = 0.38 / (2 + rest.len()) as f32;
        let fraction = |step: f32| ((step - 0.50) / 0.42).clamp(0., 1.);
        let mut relay = |work: f32, msg| progress((0.54 + weight * work).min(0.92), msg);
        let (mut primary, other) = if parallel {
            // Bound speculation to two projections. Nested kernels use the
            // same Rayon pool, and only small progress messages leave it.
            relay(0., "并行计算独立分析分支");
            let (a, b) = std::thread::scope(|scope| -> Result<_> {
                let (send, recv) = std::sync::mpsc::channel();
                let job = std::thread::Builder::new()
                    .name("textflow-projections".to_owned())
                    .spawn_scoped(
                        scope,
                        runtime::bind_pool(move || {
                            runtime::install(|| {
                                let run = |index: usize, plan: Pending<'_>| {
                                    self.project_at(
                                        index + 1,
                                        Rows::Shared(docs),
                                        plan,
                                        matrix,
                                        &mut |step, msg| {
                                            let _ = send.send((index, step, msg));
                                        },
                                    )
                                };
                                rayon::join(|| run(0, main), || run(1, second))
                            })
                        }),
                    )?;
                let mut work = [0.; 2];
                for (index, step, msg) in recv {
                    work[index] = fraction(step);
                    relay(work[0] + work[1], msg);
                }
                job.join()
                    .map_err(|_| anyhow::anyhow!("分析分支工作线程异常退出"))
            })?;
            self.control.check()?;
            let mut primary = a?;
            primary.parallel_branches = true;
            primary.batches.push("parallel_analysis");
            (primary, b?)
        } else {
            relay(0., "分析共用语料上的各条分支");
            let primary =
                self.project_at(1, Rows::Shared(docs), main, matrix, &mut |step, msg| {
                    relay(fraction(step), msg)
                })?;
            relay(1., "处理第二条分析分支");
            let other =
                self.project_at(2, Rows::Shared(docs), second, matrix, &mut |step, msg| {
                    relay(1. + fraction(step), msg)
                })?;
            (primary, other)
        };
        publish(&mut primary, first, other, docs.len(), 2)?;
        if parallel {
            relay(2., "并行分析分支已完成");
        }
        for (i, (pass, plan)) in rest.iter().zip(later).enumerate() {
            self.control.check()?;
            let before = (2 + i) as f32;
            relay(before, "处理其余分析分支");
            let other =
                self.project_at(i + 3, Rows::Shared(docs), plan, matrix, &mut |step, msg| {
                    relay(before + fraction(step), msg)
                })?;
            publish(&mut primary, pass, other, docs.len(), i + 3)?;
        }
        if let Some(matrix) = matrix {
            primary.batches.push("shared_tfidf");
            primary.operations.insert(
                "shared_tfidf".into(),
                StageRun {
                    method: "共享稀疏 TF-IDF",
                    duration_ms: millis,
                    input_count: docs.len(),
                    output_count: docs.len(),
                    samples: vec![],
                    details: serde_json::json!({"readers":matrix.readers}),
                },
            );
        }
        primary.batches.push("shared_token_stream");
        Ok(primary)
    }
}
