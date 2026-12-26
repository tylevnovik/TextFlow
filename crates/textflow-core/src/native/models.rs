//! Local model management runs on the same cancellable worker as native imports.
//! It needs no open project. A response only replaces the small model inventory.
use crate::{
    engine::{Action, RunControl},
    model::{Progress, Workspace, field},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use textflow_models::{ModelStore, model};

pub(super) fn store(workspace: &Path) -> Result<ModelStore> {
    Ok(ModelStore::new(textflow_models::workspace_root(workspace)?))
}

pub(crate) fn attach(workspace: &Path, ws: &mut Workspace) {
    let local = match store(workspace) {
        Ok(local) => local,
        Err(error) => {
            ws.index_warnings
                .push(format!("无法解析模型目录 · {error:#}"));
            return;
        }
    };
    ws.model_root = local.root().to_owned();
    ws.model_space = local.free_bytes();
    match local.inventory() {
        Ok(inventory) => ws.models = inventory,
        Err(error) => ws
            .index_warnings
            .push(format!("无法读取模型目录 · {error:#}")),
    }
}

pub(crate) fn command(
    workspace: &Path,
    action: Action,
    payload: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &RunControl,
) -> Result<Value> {
    let current = store(workspace)?;
    if action == Action::SetModelRoot {
        check_location(&current, payload)?;
        let requested = match payload.get("path") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(Path::new(s)),
            _ => bail!("未确认目标模型库"),
        };
        let next = textflow_models::set_workspace_root(workspace, requested)?;
        return execute(&next, Action::ListModels, payload, emit, control);
    }
    execute(&current, action, payload, emit, control)
}

fn check_location(store: &ModelStore, payload: &Value) -> Result<()> {
    ensure!(
        Path::new(field(payload, "root")) == store.root(),
        "模型库位置已变化，请按 F5 刷新后再试。"
    );
    Ok(())
}

fn execute(
    store: &ModelStore,
    action: Action,
    payload: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &RunControl,
) -> Result<Value> {
    let respond = |id: &str| -> Result<Value> {
        Ok(
            json!({"model_id":id,"root":store.root(),"available":store.free_bytes(),"models":store.inventory()?}),
        )
    };
    if action == Action::ListModels {
        return respond("");
    }
    let spec = model(field(payload, "model_id"))?;
    if matches!(action, Action::InstallModel | Action::RemoveModel) {
        check_location(store, payload)?;
        ensure!(
            field(payload, "fingerprint") == spec.fingerprint(),
            "模型版本已变化，请重新确认。"
        );
    }
    let path = match action {
        Action::InstallModel => match field(payload, "source") {
            "download" if payload["path"].is_null() => None,
            "offline" => Some(Path::new(
                payload["path"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("请选择本地模型文件")?,
            )),
            _ => bail!("请明确选择在线下载或离线导入。"),
        },
        Action::VerifyModel => None,
        Action::RemoveModel => {
            store.remove(&spec.id)?;
            return respond(&spec.id);
        }
        _ => bail!("未知模型管理操作"),
    };
    let verb = if action == Action::VerifyModel {
        "校验"
    } else if path.is_some() {
        "导入"
    } else {
        "下载"
    };
    control.start();
    let mut progress = |p: textflow_models::Progress| {
        let percent = (p.done as f64 / p.total.max(1) as f64) as f32;
        emit(Progress {
            progress: percent * 0.98,
            message: format!(
                "{verb} {:.1} / {:.1} MB  ·  {}",
                p.done as f64 / 1e6,
                p.total as f64 / 1e6,
                p.file
            ),
            detail: Some(json!({"model_id":spec.id,"file":p.file,"done":p.done,"total":p.total})),
        });
    };
    let cancel = || control.is_stopping();
    let result = if action == Action::InstallModel {
        store.install_with_publish(&spec.id, path, &mut progress, &cancel, &|| {
            control.publish()
        })
    } else {
        store.verify(&spec.id, &mut progress, &cancel)
    };
    // Convert the package-agnostic cancellation into the same stopped event as a workflow.
    control.check()?;
    result?;
    if action == Action::VerifyModel {
        control.publish()?;
    }
    respond(&spec.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_does_not_require_a_project_or_teaching_resources() -> Result<()> {
        use crate::engine::{Config, Session};
        let tmp = tempfile::tempdir()?;
        let mut s = Session::new(Config {
            workspace: tmp.path().to_owned(),
            resources: tmp.path().join("not-installed"),
        });
        let answer = s.execute(Action::ListModels, &json!({}), |_| {})?;
        assert!(answer.workspace.is_none());
        assert_eq!(
            answer.value["models"].as_array().unwrap().len(),
            textflow_models::catalog().len()
        );
        assert!(!tmp.path().join("projects").exists());
        Ok(())
    }

    #[test]
    fn requires_explicit_source_and_pinned_confirmation_before_writing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("model");
        let store = ModelStore::new(&source);
        let id = "chinese-ner";
        let fingerprint = model(id)?.fingerprint();
        for mut payload in [
            json!({"model_id":id,"fingerprint":fingerprint}),
            json!({"model_id":id,"fingerprint":"stale","source":"download"}),
            json!({"model_id":id,"fingerprint":fingerprint,"source":"offline"}),
            json!({"model_id":id,"fingerprint":fingerprint,"source":"download","path":"ignored"}),
        ] {
            payload["root"] = json!(source);
            assert!(
                execute(
                    &store,
                    Action::InstallModel,
                    &payload,
                    &mut |_| {},
                    &RunControl::default()
                )
                .is_err()
            );
        }
        assert!(
            execute(
                &store,
                Action::RemoveModel,
                &json!({"model_id":id}),
                &mut |_| {},
                &RunControl::default()
            )
            .is_err()
        );
        assert!(!source.exists());
        Ok(())
    }

    #[test]
    fn destructive_commands_reject_a_stale_location() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("new-model-store");
        let local = ModelStore::new(&path);
        let spec = model("chinese-ner")?;
        for op in [Action::InstallModel, Action::RemoveModel] {
            let err = execute(
                &local,
                op,
                &json!({
                    "model_id":spec.id,
                    "fingerprint":spec.fingerprint(),
                    "root":tmp.path().join("old-model-store"),
                    "source":"offline",
                    "path":tmp.path()
                }),
                &mut |_| {},
                &RunControl::default(),
            )
            .unwrap_err();
            assert!(err.to_string().contains("位置已变化"));
        }
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn stopping_at_first_file_publishes_nothing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = ModelStore::new(tmp.path());
        let spec = model("chinese-ner")?;
        let control = RunControl::watched();
        let p = json!({"model_id":spec.id,"fingerprint":spec.fingerprint(),"source":"offline","path":tmp.path(),"root":tmp.path()});
        let err = execute(
            &store,
            Action::InstallModel,
            &p,
            &mut |msg| {
                assert_eq!(msg.progress, 0.);
                assert_eq!(msg.detail.unwrap()["model_id"], spec.id);
                assert!(control.request_stop());
            },
            &control,
        )
        .unwrap_err();
        assert!(err.is::<textflow_compute::Stopped>());
        assert!(!store.path(&spec.id)?.exists());
        Ok(())
    }
}
