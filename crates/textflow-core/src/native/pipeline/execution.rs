//! Resolve an identical result or execute the current compiled plan. Both
//! paths return a complete product awaiting the same publication boundary.
use super::{
    cache, history,
    memo::{Product, Saved},
    notify,
    outputs::{self, Delivery},
};
use crate::model::Progress;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
use textflow_compute::{AnalysisEvent, Report, RowCache, Snapshot, exchange};
use textflow_kernels::runtime;

pub(super) struct Job<'a> {
    pub root: &'a Path,
    pub key: &'a str,
    pub incremental: bool,
    pub forecast: &'a crate::resources::Decision,
    pub target: Delivery<'a>,
}
pub(super) struct Completed {
    pub product: Product,
    pub source: Option<String>,
    pub analysis_source: Option<String>,
    pub cache: Option<cache::Cache>,
    reused_tables: usize,
    package_ms: f64,
}

impl super::Plan {
    /// Secondary passes carry their own labels in the Compute bindings.
    /// A primary pass has no binding, so retain the name from this run's
    /// compiled graph before both the report and the history are published.
    pub(super) fn label_primary_methods(&self, report: &mut Report) {
        for node in self.ordered() {
            let kind = node.node_type.as_str();
            if let Some(base) = textflow_compute::analysis_outputs(kind).first()
                && self.pass(node) == 1
                && self.stream_of(node) == 1
                && !exchange::is_default_branch_label(base, &node.label, 1)
                && let Some(op) = report.operations.get_mut(kind)
                && op.details.is_object()
            {
                op.details["output_label"] = node.label.as_str().into();
            }
        }
    }
}

impl Job<'_> {
    pub fn run(
        &self,
        db: &Connection,
        request: Snapshot,
        prior: Option<Box<Saved>>,
        archive: &mut history::ArchiveCache,
        rules: &mut super::session::Rules,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<Completed> {
        let plan = self.target.plan;
        let control = self.target.control;
        if let Some(saved) = prior {
            let gate = saved
                .forecast(self.forecast)
                .decide(control.memory_budget()?);
            if gate.mode != crate::resources::Mode::Blocked {
                emit(Progress::admission(0.20, &gate));
                notify(
                    emit,
                    0.22,
                    "输入和工作流未变，核验上次计算并生成新文件",
                    plan,
                );
                control.check()?;
                let start = Instant::now();
                if let Some((mut product, source)) = gate.run(|| saved.reissue(db, &self.target))? {
                    product.report.parallelism = gate.estimate.threads;
                    product.report.resources = Some(gate);
                    notify(emit, 0.72, "已复用相同输入的结果，准备独立存档", plan);
                    control.check()?;
                    return Ok(Completed {
                        reused_tables: product.tables.len(),
                        product,
                        source: Some(source),
                        analysis_source: None,
                        cache: None,
                        package_ms: start.elapsed().as_secs_f64() * 1000.,
                    });
                }
            }
        }
        // Recheck after writing the request or probing an evicted cache.
        // Do not let a cheap cache check authorize a cold computation.
        let cold = crate::resources::Forecast::loaded(
            self.forecast.estimate.input,
            &plan.options,
            control.memory_budget()?,
        );
        if cold.mode == crate::resources::Mode::Blocked {
            emit(Progress::admission(0.22, &cold));
            cold.ensure_allowed()?;
        }
        if cold.mode == crate::resources::Mode::Normal
            && !cold.tight()
            && cold.estimate.threads > 1
            && (plan.has("save_png") || plan.has("save_svg") || plan.has("save_html_report"))
        {
            runtime::install(|| {
                rayon::spawn(|| {
                    let _ = std::panic::catch_unwind(textflow_files::warm_fonts);
                })
            });
        }
        if let Some(available) = rules.analysis.take()
            && self.incremental
            && super::memo::Analysis::safe(plan)
            && available.report.input_sha256 == request.input_sha256()
        {
            emit(Progress::admission(0.22, &cold));
            notify(
                emit,
                0.70,
                "语料、规则和分析参数未变，核对下游表格与图表",
                plan,
            );
            control.check_memory_now()?;
            drop(request);
            let start = Instant::now();
            let mut report = available.report;
            report.parallelism = cold.estimate.threads;
            report.resources = Some(cold.clone());
            plan.label_primary_methods(&mut report);
            let product = cold.run(|| self.package(db, report, archive))?;
            return Ok(Completed {
                product,
                cache: None,
                source: None,
                analysis_source: Some(available.source),
                reused_tables: archive.hits,
                package_ms: start.elapsed().as_secs_f64() * 1000.,
            });
        }
        let programs = &mut rules.programs;
        let mut cache = cache::Cache::open(
            self.root,
            &plan.graph.workflow_id,
            self.incremental,
            !plan.options.text_routes.is_empty(),
        )
        .ok();
        if let Some(store) = &mut cache {
            store.programs = std::mem::take(programs);
        }
        let active = if cold.tight() {
            control.clone()
        } else {
            control
                .clone()
                .with_branch_cache(&rules.branches, self.target.run, self.incremental)
        };
        let mut report = request.analyze_monitored(
            cache.as_mut().map(|s| s as &mut dyn RowCache),
            &active,
            |event| match event {
                AnalysisEvent::Admission(gate) => emit(Progress::admission(0.22, gate)),
                AnalysisEvent::Progress(step, message) => {
                    notify(emit, 0.22 + 0.49 * step, message, plan)
                }
            },
        )?;
        if let Some(store) = &mut cache {
            *programs = std::mem::take(&mut store.programs);
        }
        plan.label_primary_methods(&mut report);
        notify(emit, 0.72, "打包统计结果，生成图表和报告", plan);
        control.check()?;
        let start = Instant::now();
        let gate = report.resources.clone().unwrap_or(cold);
        let product = gate.run(|| self.package(db, report, archive))?;
        Ok(Completed {
            product,
            cache,
            source: None,
            analysis_source: None,
            reused_tables: archive.hits,
            package_ms: start.elapsed().as_secs_f64() * 1000.,
        })
    }

    fn package(
        &self,
        db: &Connection,
        mut report: Report,
        archive: &mut history::ArchiveCache,
    ) -> Result<Product> {
        let target = &self.target;
        let check = || target.control.check();
        let checkpoints = super::views::Checkpoints::new(
            self.root,
            target.run,
            self.incremental,
            target.plan.ordered().any(|n| target.plan.post(n)),
        );
        let evaluated = super::views::evaluate(
            target.plan,
            db,
            Some(&report.tables),
            target.control,
            checkpoints,
        )?;
        let views = &evaluated.views;
        for view in views {
            view.record(&mut report);
        }
        let scopes = target.plan.keyword_scopes(&report.tables)?;
        let mut files = exchange::analysis_report(&report, target.title)?;
        scopes.write(&report.tables, &mut files.sheets)?;
        if target.plan.target.is_some() {
            let producers = target.plan.owners();
            files
                .sheets
                .retain(|sheet| producers.contains_key(sheet.key));
        }
        for view in views {
            files.sheets.push(view.sheet()?);
            files.notes.extend(view.study_note());
        }
        target.plan.name_measures(&mut files.sheets);
        for table in &mut files.sheets {
            table.set_checkpoint(&check);
        }
        let workers = runtime::threads();
        let parallel = workers > 1
            && report
                .resources
                .as_ref()
                .is_none_or(|g| !g.estimate.sequential_branches)
            && outputs::can_overlap(
                target.plan,
                &files,
                report.token_count,
                workers,
                target.control.memory_budget()?.usable_bytes,
            );
        let keep = evaluated.archive(&files.sheets);
        let mut pack = || archive.pack(self.key, self.incremental, &keep);
        let write = || outputs::write(target, &files, parallel, &evaluated.problems);
        let (packed, written) = if parallel {
            runtime::install(|| rayon::join(pack, write))
        } else {
            let packed = pack();
            check()?;
            let tables = packed?;
            (Ok(tables), write())
        };
        // Serializers can wrap a stop as an I/O error. Prefer the typed stop
        // before any output can be published.
        check()?;
        let (mut tables, exports) = (packed?, written?);
        evaluated.attach(&mut tables)?;
        scopes.attach(&report.tables, &mut tables)?;
        history::groups::attach(target.plan, &report.tables, &mut tables, target.control)?;
        // Keep the exact method/convergence notes even after the memo drops
        // the full tables. A later engine version may explain them differently.
        let report_notes = std::mem::take(&mut files.notes);
        drop(files);
        drop(keep);
        for (i, changes) in report.tables.document_changes.iter().enumerate() {
            check()?;
            tables.push(history::Table::changes(target.plan, i, changes)?);
        }
        let comparison = history::comparison(&report, target.plan);
        Ok(Product {
            keyword_previews: scopes.previews,
            report,
            problems: evaluated.problems,
            tables,
            exports,
            comparison,
            report_notes,
        })
    }
}

impl Completed {
    pub fn timings(
        &self,
        input_ms: f64,
        snapshot_ms: f64,
        rules_reused: bool,
        request_reused: bool,
    ) -> Value {
        let mut output_times = json!({});
        let mut reused = 0;
        for op in &self.product.exports {
            let total = output_times[op.format].as_f64().unwrap_or_default();
            output_times[op.format] = history::ms(total + op.elapsed).into();
            reused += op.reused;
        }
        json!({
            "rules_reused":rules_reused, "request_reused":request_reused,
            "program_reused":self.product.report.reuse.as_ref().is_some_and(|r|r.program_reused),
            "input_ms":history::ms(input_ms), "snapshot_ms":history::ms(snapshot_ms),
            "prepared_cache_ms":history::ms(self.cache.as_ref().map_or(0.,cache::Cache::elapsed_ms)),
            "export_ms":output_times,"reused_tables":self.reused_tables,
            "reused_files":reused,"package_ms":history::ms(self.package_ms)
        })
    }
}
