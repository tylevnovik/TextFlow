//! Metadata bound for one inspection or one transaction. The compiler knows
//! table selectors, never file grants or review decisions. A new binding
//! replaces the whole previous set, including missing or invalid versions.
use super::{CheckedGraph, Plan};
use crate::{
    model::{field, rows},
    native::table_source::Description,
    views::Schema,
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use textflow_compute::{Transform, frame::Frame};

#[derive(Debug)]
enum Origin {
    Source(Description),
    History(String),
}

#[derive(Debug)]
struct BoundTable {
    schema: Schema,
    origin: Origin,
}

#[derive(Debug, Default)]
pub(in crate::native::pipeline) struct ProjectBindings {
    tables: HashMap<String, BoundTable>,
    review_sets: HashMap<String, Result<Frame, String>>,
    access: Option<(PathBuf, String)>,
}

impl ProjectBindings {
    /// Metadata-only preview. Never reads rows or grants filesystem access.
    fn sources<'a>(graph: &'a CheckedGraph, sources: &[Value]) -> (Self, HashSet<&'a str>) {
        let mut bound = Self::default();
        let mut wanted = graph
            .ordered()
            .filter(|n| n.node_type == "table_input")
            .map(|n| field(&n.config, "artifact_id"))
            .filter(|id| !id.is_empty())
            .collect::<HashSet<_>>();
        for src in sources {
            if wanted.is_empty() {
                break;
            }
            let id = field(src, "id");
            if wanted.remove(id) {
                bound.tables.insert(
                    id.into(),
                    BoundTable {
                        schema: Schema::archive(src),
                        origin: Origin::Source(Description::read(src)),
                    },
                );
            }
        }
        (bound, wanted)
    }

    fn read(graph: &CheckedGraph, m: &Value, workspace: &Path, key: &str) -> Self {
        let (mut bound, mut wanted) = Self::sources(graph, rows(&m["table_sources"]));
        bound.access = Some((workspace.to_owned(), key.to_owned()));
        // Only resolve requested ids. A zero-row input still has a schema.
        for run in rows(&m["run_history"]).iter().rev() {
            if wanted.is_empty() {
                break;
            }
            for artifact in rows(&run["artifacts"]) {
                let id = field(artifact, "artifact_id");
                if artifact["kind"] == "table" && wanted.remove(id) {
                    bound.tables.insert(
                        id.into(),
                        BoundTable {
                            schema: Schema::archive(artifact),
                            origin: Origin::History(field(artifact, "run_id").into()),
                        },
                    );
                    if wanted.is_empty() {
                        break;
                    }
                }
            }
        }
        // Keep failures beside their selectors. Only a consumer of the
        // affected version should be rejected by table evaluation.
        for node in graph.ordered().filter(|n| n.node_type == "apply_review") {
            let version = field(&node.config, "review_set");
            bound
                .review_sets
                .entry(version.to_owned())
                .or_insert_with(|| {
                    crate::views::reviews::bind(m, version).map_err(|e| format!("{e:#}"))
                });
        }
        bound
    }

    pub(in crate::native::pipeline) fn access(&self) -> Option<(&Path, &str)> {
        self.access
            .as_ref()
            .map(|(root, id)| (root.as_path(), id.as_str()))
    }
    pub(in crate::native::pipeline) fn schema(&self, id: &str) -> Option<&Schema> {
        self.tables.get(id).map(|table| &table.schema)
    }
    pub(in crate::native::pipeline) fn source(&self, id: &str) -> Option<&Description> {
        match &self.tables.get(id)?.origin {
            Origin::Source(source) => Some(source),
            Origin::History(_) => None,
        }
    }
    pub(in crate::native::pipeline) fn history_run(&self, id: &str) -> Option<&str> {
        match &self.tables.get(id)?.origin {
            Origin::History(run) => Some(run),
            Origin::Source(_) => None,
        }
    }
    pub(in crate::native::pipeline) fn review(&self, version: &str) -> Result<&Frame> {
        self.review_sets
            .get(version)
            .context("没有核定版本")?
            .as_ref()
            .map_err(|msg| anyhow::anyhow!("{msg}"))
    }
}

impl Plan {
    pub(in crate::native::pipeline) fn project(&self) -> &ProjectBindings {
        &self.project
    }

    pub(in crate::native::pipeline) fn describe_sources(&mut self, sources: &[Value]) {
        self.project = ProjectBindings::sources(&self.checked, sources).0;
    }

    /// Bind decisions to both native and deferred steps. A status copied from
    /// the canvas cannot authorize a run when a current project task is absent.
    pub(in crate::native::pipeline) fn bind_project_inputs(
        &mut self,
        m: &Value,
        workspace: &Path,
        key: &str,
    ) {
        self.project = ProjectBindings::read(&self.checked, m, workspace, key);
        for task in self
            .options
            .table_steps
            .iter_mut()
            .chain(self.after.values_mut())
        {
            if let Transform::ManualReviewGate(ref mut review) = task.action {
                let id = review.review_id.trim();
                review.status = rows(&m["review_tasks"])
                    .iter()
                    .find(|r| !id.is_empty() && (r["review_id"] == id || r["id"] == id))
                    .and_then(|r| r["status"].as_str())
                    .map(|s| s.trim().to_lowercase());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{Workflow, registry};
    use serde_json::json;

    #[test]
    fn inspection_grants_nothing_and_rebinding_drops_absent_history_and_approvals() -> Result<()> {
        let r = registry();
        let mut g = Workflow::default();
        let src = g.add(r.get("table_input").unwrap(), Default::default());
        let history = g.add(r.get("table_input").unwrap(), Default::default());
        let gate = g.add(r.get("manual_review_gate").unwrap(), Default::default());
        g.node_mut(&src).unwrap().config = json!({"artifact_id":"table-src-local"});
        g.node_mut(&history).unwrap().config = json!({"artifact_id":"frozen"});
        g.node_mut(&gate).unwrap().config = json!({"review_id":"check", "status":"resolved"});
        g.connect(
            &history,
            "source_rows",
            &gate,
            "payload_in",
            &r.compatibility,
        )?;
        let mut plan = Plan::compile(g.clone())?;
        let manifest = json!({
            "table_sources":[{"id":"table-src-local","columns":["a"],"storage":"snapshot","row_count":0},
                             {"id":"unused","columns":["b"]}],
            "run_history":[{"run_id":"old","artifacts":[
                {"kind":"table","run_id":"old","artifact_id":"frozen","columns":["term","n"],"row_count":0}
            ]}],
            "review_tasks":[{"review_id":"check","status":" Resolved "}]
        });
        plan.describe_sources(rows(&manifest["table_sources"]));
        assert!(plan.project().access().is_none());
        assert_eq!(
            plan.project().source("table-src-local").unwrap().rows,
            Some(0)
        );
        assert!(plan.project().schema("unused").is_none());
        assert!(plan.project().history_run("frozen").is_none());
        plan.bind_project_inputs(&manifest, Path::new("local"), "one");
        assert_eq!(plan.project().access(), Some((Path::new("local"), "one")));
        assert_eq!(plan.project().history_run("frozen"), Some("old"));
        assert_eq!(
            plan.project().schema("frozen").unwrap().columns,
            ["term", "n"]
        );
        assert!(plan.project().source("frozen").is_none());
        let status = |plan: &Plan| match &plan.after[&gate].action {
            Transform::ManualReviewGate(r) => r.status.clone(),
            _ => panic!("expected manual gate"),
        };
        assert_eq!(status(&plan).as_deref(), Some("resolved"));
        plan.bind_project_inputs(&json!({}), Path::new("other"), "two");
        assert_eq!(status(&plan), None);
        assert_eq!(plan.project().access(), Some((Path::new("other"), "two")));
        assert!(plan.project().schema("frozen").is_none());
        assert!(plan.project().source("table-src-local").is_none());
        assert_eq!(plan.graph, g);
        Ok(())
    }
}
