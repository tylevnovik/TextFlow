//! Common end of a text or table run. This is still inside the transaction:
//! the caller alone renames the staging directory and commits SQLite.
use super::{history, memo, outputs, store, views};
use crate::model::rows;
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::Instant;

/// Borrow the already packed artifacts. Never re-encode the result tables
/// just to prepare the durable record or the short worker reply.
pub(super) struct RunRecord<'a> {
    pub plan: &'a super::Plan,
    pub dir: &'a std::path::Path,
    pub tables: &'a [history::Table],
    pub exports: &'a [outputs::Export],
    pub problems: &'a views::Problems,
    pub variant: &'a Value,
    pub clock: Instant,
    pub saving: Instant,
}

impl RunRecord<'_> {
    pub(super) fn stage(
        self,
        db: &Connection,
        manifest: &mut Value,
        mut run: Value,
        before_write: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let plan = self.plan;
        attach_variant(&mut run, self.variant);
        plan.omitted_records(&mut run);
        self.problems.annotate(&mut run);
        memo::record_reuse(&mut run, rows(&manifest["run_history"]));
        plan.describe_scope(&mut run);

        // The text path closes the stop window before building the previews.
        // Table workflows remain stoppable until their summaries are ready.
        before_write()?;
        history::persist(db, manifest, &mut run, plan, self.tables, self.exports)?;
        run["ended_at"] = store::now()?.into();
        run["execution_plan"]["io"]["persist_ms"] =
            history::ms(self.saving.elapsed().as_secs_f64() * 1000.).into();
        run["execution_plan"]["elapsed_ms"] =
            history::ms(self.clock.elapsed().as_secs_f64() * 1000.).into();
        history::save_logs(self.dir, &run)?;

        let reply = json!({
            "run_id": run["run_id"], "project_id": run["project_id"],
            "processed_document_count": run["processed_document_count"],
            "status": run["status"], "targeted": plan.target.is_some()
        });
        manifest["run_history"]
            .as_array_mut()
            .context("找不到运行记录")?
            .push(run);
        manifest["incremental_state"] = json!({});
        Ok(reply)
    }
}

fn attach_variant(run: &mut Value, variant: &Value) {
    for name in [
        "experiment_id",
        "experiment_name",
        "variant_label",
        "variant_index",
        "variant_overrides",
    ] {
        if let Some(value) = variant.get(name) {
            run[name] = value.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_experiment_metadata_can_cross_the_variant_boundary() {
        let mut run = json!({"run_id":"actual","status":"partial"});
        let original = run.clone();
        attach_variant(&mut run, &Value::Null);
        assert_eq!(run, original);
        attach_variant(
            &mut run,
            &json!({
                "run_id":"wrong","status":"completed","node_runs":[],
                "experiment_id":"exp","experiment_name":"contrast","variant_label":"a",
                "variant_index":0,"variant_overrides":{"k":2}
            }),
        );
        assert_eq!(
            run,
            json!({
                "run_id":"actual","status":"partial",
                "experiment_id":"exp","experiment_name":"contrast","variant_label":"a",
                "variant_index":0,"variant_overrides":{"k":2}
            })
        );
    }
}
