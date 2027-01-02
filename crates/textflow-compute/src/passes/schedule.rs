//! Plan cache hits and common intermediates first. Run bounded pairs and
//! publish in request order, including when a later calculation finishes first.
use super::publish;
use crate::{
    Options, StageRun,
    branches::{Common, Pending},
    features, prepare,
    projection::{Computed, Execution, Rows, plan::plan_pairs},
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
        let eligible: Vec<bool> = plans
            .iter()
            .map(|p| concurrent && p.needs().is_some())
            .collect();
        let waves = plan_pairs(&requests, &eligible);
        let mut slots: Vec<Option<Pending<'_>>> = plans.into_iter().map(Some).collect();
        let mut results: Vec<Option<Computed>> = (0..slots.len()).map(|_| None).collect();
        let mut next_publish = 0usize;
        let mut done_count = 0usize;
        let mut any_parallel = false;
        let weight = 0.38 / slots.len() as f32;
        let mut primary = Computed::default();
        for (i, partner) in waves {
            self.control.check()?;
            let plan = slots[i].take().expect("wave index visited once");
            let start = done_count;
            let mut relay =
                |work: f32, msg| progress((0.54 + weight * (start as f32 + work)).min(0.92), msg);
            if let Some(j) = partner {
                let next = slots[j].take().expect("partner index visited once");
                relay(0., "并行计算独立分析分支");
                let (a, b) = crate::projection::pair(
                    |emit| self.project_at(i + 1, Rows::Shared(docs), plan, matrix, emit),
                    |emit| self.project_at(j + 1, Rows::Shared(docs), next, matrix, emit),
                    &mut relay,
                )?;
                results[i] = Some(a?);
                results[j] = Some(b?);
                any_parallel = true;
                done_count += 2;
                relay(2., "并行分析分支已完成");
            } else {
                relay(0., "分析共用语料上的各条分支");
                let result =
                    self.project_at(i + 1, Rows::Shared(docs), plan, matrix, &mut |step, msg| {
                        relay(((step - 0.50) / 0.42).clamp(0., 1.), msg)
                    })?;
                results[i] = Some(result);
                done_count += 1;
            }
            self.control.check()?;
            while next_publish < results.len()
                && let Some(mut output) = results[next_publish].take()
            {
                let index = next_publish;
                next_publish += 1;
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
        }
        if any_parallel {
            primary.parallel_branches = true;
            if !primary.batches.contains(&"parallel_analysis") {
                primary.batches.push("parallel_analysis");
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
