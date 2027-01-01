//! Plan cache hits and common intermediates first. Run bounded pairs and
//! publish in request order, including when a later calculation finishes first.
use super::publish;
use crate::{
    Options, StageRun,
    branches::{Common, Pending},
    features, prepare,
    projection::{Computed, Execution, Rows, plan::can_pair},
};
use anyhow::Result;
use std::time::Instant;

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
        progress(0.51, "核对分析分支与共享输入");
        let requests = std::iter::once(options)
            .chain(options.analysis_passes.iter().map(|pass| &pass.options))
            .collect::<Vec<_>>();
        let mut plans = requests
            .iter()
            .map(|o| self.lookup(o, docs))
            .collect::<Result<Vec<_>>>()?;
        let mut common = Common::factor(&mut plans)?;
        let pending = plans.iter().filter_map(Pending::needs);
        let built = Instant::now();
        let shared = features::Shared::compile(docs, pending, self.control)?;
        let millis = built.elapsed().as_secs_f64() * 1000.;
        let matrix = shared.as_ref();
        let docs = &*docs;
        // A caller already inside Rayon must stay available to its pool.
        // Blocking that worker to pump progress from the same pool can
        // deadlock several concurrent requests. Kernels still parallelize.
        let concurrent = self.parallelism > 1
            && rayon::current_thread_index().is_none()
            && self.control.parallel_branches(self.token_count, 1_000_000);
        let weight = 0.38 / plans.len() as f32;
        let mut primary = Computed::default();
        let mut plans = plans.into_iter().enumerate().peekable();
        while let Some((i, plan)) = plans.next() {
            self.control.check()?;
            let parallel = concurrent
                && i % 2 == 0
                && plan.needs().is_some()
                && plans.peek().is_some_and(|(j, next)| {
                    next.needs().is_some() && can_pair(requests[i], requests[*j])
                });
            let mut relay =
                |work: f32, msg| progress((0.54 + weight * (i as f32 + work)).min(0.92), msg);
            let (left, right) = if parallel {
                let (j, next) = plans.next().unwrap();
                relay(0., "并行计算独立分析分支");
                let (a, b) = crate::projection::pair(
                    |emit| self.project_at(i + 1, Rows::Shared(docs), plan, matrix, emit),
                    |emit| self.project_at(j + 1, Rows::Shared(docs), next, matrix, emit),
                    &mut relay,
                )?;
                (a, Some(b))
            } else {
                relay(0., "分析共用语料上的各条分支");
                let result =
                    self.project_at(i + 1, Rows::Shared(docs), plan, matrix, &mut |step, msg| {
                        relay(((step - 0.50) / 0.42).clamp(0., 1.), msg)
                    });
                (result, None)
            };
            self.control.check()?;
            for (index, result) in (i..).zip(std::iter::once(left).chain(right)) {
                let mut output = result?;
                common.publish(index, requests[index], &mut output, self.control)?;
                let local = !output.shared.is_empty();
                if index == 0 {
                    primary = output;
                } else {
                    publish(
                        &mut primary,
                        &options.analysis_passes[index - 1],
                        output,
                        docs.len(),
                        index + 1,
                    )?;
                }
                if local && !primary.batches.contains(&"shared_operators") {
                    primary.batches.push("shared_operators");
                }
            }
            if parallel {
                primary.parallel_branches = true;
                if !primary.batches.contains(&"parallel_analysis") {
                    primary.batches.push("parallel_analysis");
                }
                relay(2., "并行分析分支已完成");
            }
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
