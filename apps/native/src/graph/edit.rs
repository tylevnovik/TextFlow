//! Draft edits shared by the canvas, node library and command search.
use super::{Graph, Studio, Workspace};
use crate::{Question, Window, shell::Confirm};
use anyhow::{Context, Result, ensure};
use textflow_core::{semantic::Backend, workflow::CatalogEntry};

impl Studio {
    pub(crate) fn request_discard(&mut self, w: &mut Window, cx: &mut crate::Context<Self>) {
        if self.graph.dirty {
            self.ask(
                Question::new("放弃未保存的修改？", "恢复到上次保存的流程。", "放弃修改")
                    .destructive(),
                Confirm::Discard,
                w,
                cx,
            );
        }
    }
}

pub(super) fn editable(s: &Studio) -> Result<()> {
    ensure!(
        s.busy.is_none() && !s.graph.saving && s.graph.drag.is_none(),
        "请等当前任务完成或结束拖动后再修改工作流"
    );
    Ok(())
}

// All definitions must resolve before the gesture starts a single undo entry.
pub(super) fn insert(graph: &mut Graph, ws: &Workspace, defs: &[&CatalogEntry]) -> String {
    graph.start_edit();
    // A command can run before the first paint of a newly opened canvas.
    if graph.camera.z <= 0. {
        graph.camera.z = 1.;
    }
    let mut id = String::new();
    for def in defs {
        let pos = graph.new_location(super::card_height(def.inputs.len(), def.outputs.len()));
        id = graph.draft.add_for_corpus(def, pos, &ws.corpus);
    }
    graph.space_rows();
    graph.center(&id);
    graph.tree.scroll_to_bottom();
    id
}

fn new_node_backend(def: &CatalogEntry, preferred: Backend) -> Option<Backend> {
    if def.runtime["executor"] != "rust.semantic" {
        return None;
    }
    let param = def.parameter("backend")?;
    [preferred, Backend::Rten].into_iter().find(|engine| {
        param
            .options
            .iter()
            .any(|option| option["value"] == engine.name())
    })
}

pub(crate) fn add(s: &mut Studio, kind: &str) -> Result<String> {
    editable(s)?;
    let def = s.ws.definition(kind).context("节点定义不可用")?;
    let preferred =
        if def.runtime["executor"] == "rust.semantic" && def.parameter("backend").is_some() {
            Some(s.prefs.inference_backend.selected()?)
        } else {
            None
        };
    let id = insert(&mut s.graph, &s.ws, &[def]);
    // Only this entry point creates a fresh node without an explicit config.
    // Copies, saved graphs and templates retain their own engine choices.
    if let Some(preferred) = preferred
        && let Some(engine) = new_node_backend(def, preferred)
    {
        let node = s.graph.draft.node_mut(&id).expect("just inserted");
        node.config["backend"] = engine.name().into();
        if engine != preferred {
            s.notice
                .attention("此节点不支持所选默认引擎，已使用 RTen CPU。");
        }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_model_nodes_only_accept_declared_backends() {
        let mut def = CatalogEntry {
            kind: "semantic_embedding".into(),
            runtime: json!({"executor":"rust.semantic"}),
            ..Default::default()
        };
        let selected = Backend::RtenParallel;
        assert_eq!(new_node_backend(&def, selected), None);
        def.params.push(
            serde_json::from_value(json!({
                "param_id":"backend", "label":"推理引擎", "kind":"enum",
                "default_value":"inherit", "options":[{"value":"inherit"}]
            }))
            .unwrap(),
        );
        assert_eq!(new_node_backend(&def, selected), None);
        def.params[0].options.push(json!({"value":"rten"}));
        assert_eq!(new_node_backend(&def, selected), Some(Backend::Rten));
        def.params[0].options.push(json!({"value":"rten_parallel"}));
        assert_eq!(new_node_backend(&def, selected), Some(selected));
        assert_eq!(def.params[0].default_value, "inherit");
        def.runtime = json!({"executor":"wasm"});
        assert_eq!(new_node_backend(&def, selected), None);
    }

    #[test]
    fn insertion_before_first_paint_is_a_single_undoable_edit() {
        let first = CatalogEntry {
            kind: "first".into(),
            ..Default::default()
        };
        let last = CatalogEntry {
            kind: "last".into(),
            ..Default::default()
        };
        let mut graph = Graph::default();
        graph.camera.z = 0.;
        let original = graph.draft.clone();
        let id = insert(&mut graph, &Workspace::default(), &[&first, &last]);
        assert_eq!(graph.camera.z, 1.);
        assert_eq!(graph.selected, id);
        assert_eq!(graph.draft.nodes.len(), 2);
        assert_eq!(graph.undo.len(), 1);
        let added = graph.draft.clone();
        graph.history(false);
        assert_eq!(graph.draft, original);
        graph.history(true);
        assert_eq!(graph.draft, added);
    }
}
