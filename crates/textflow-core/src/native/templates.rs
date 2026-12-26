use super::{dictionary, projects, store};
use crate::{engine::Action, model::field, repository::file, workflow::Workflow};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn root(workspace: &Path, project: bool) -> Result<PathBuf> {
    store::directory(
        &store::directory(workspace, "templates")?,
        if project {
            "project_templates"
        } else {
            "import_templates"
        },
    )
}
pub(super) fn load(workspace: &Path, key: &str, project: bool) -> Result<Value> {
    let record = file(&store::child(
        &root(workspace, project)?,
        &format!("{key}.json"),
    )?)?;
    ensure!(record["id"] == key, "模板编号不匹配");
    Ok(record)
}
fn list(workspace: &Path, project: bool) -> Result<Value> {
    let mut records = vec![];
    for entry in fs::read_dir(root(workspace, project)?)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|s| s == "json") {
            let mut t = file(&entry.path())?;
            if !t.is_object() {
                continue;
            }
            if project {
                t.as_object_mut().unwrap().remove("dictionary_set");
            }
            records.push(t);
        }
    }
    records.sort_by(|a, b| {
        field(b, "updated_at")
            .cmp(field(a, "updated_at"))
            .then_with(|| field(b, "name").cmp(field(a, "name")))
    });
    Ok(Value::Array(records))
}
pub(super) fn execute(
    workspace: &Path,
    projects: &Path,
    action: Action,
    p: &Value,
) -> Result<Value> {
    use Action::*;
    let project = matches!(action, ListProjectTemplates | SaveProjectTemplate);
    if matches!(action, ListProjectTemplates | ListImportTemplates) {
        return list(workspace, project);
    }
    if action == LoadImportTemplate {
        return load(workspace, field(p, "template_id"), false);
    }
    let key = p["template_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map_or_else(
            || {
                store::id(if project {
                    "project-template"
                } else {
                    "import-template"
                })
            },
            str::to_owned,
        );
    let mut t = if project || !p["template"].is_object() {
        let dir = projects::find(projects, field(p, "project_id"))?;
        let mut m = file(&dir.join("project.json"))?;
        if project {
            let mut t = json!({"source_profile":m["import_template"]["source_profile"]});
            t["dictionary_set"] = dictionary::template(&dir, &m)?;
            for k in [
                "settings",
                "workflow_definitions",
                "active_workflow_id",
                "import_template",
                "name",
                "description",
            ] {
                t[k] = m[k].take();
            }
            t
        } else {
            m["import_template"].take()
        }
    } else {
        p["template"].clone()
    };
    for k in ["name", "description"] {
        if let Some(v) = p.get(k) {
            t[k] = v.clone();
        }
    }
    ensure!(!field(&t, "name").trim().is_empty(), "请填写模板名称");
    t["id"] = key.clone().into();
    t["updated_at"] = store::now()?.into();
    t["created_at"] = t["updated_at"].clone();
    let path = store::child(&root(workspace, project)?, &format!("{key}.json"))?;
    store::save_new(&path, &t)?;
    if project {
        t.as_object_mut().unwrap().remove("dictionary_set");
    }
    Ok(t)
}

pub(super) fn apply(dir: &Path, m: &mut Value, t: &Value) -> Result<()> {
    let workflows: Vec<Workflow> =
        serde_json::from_value(t["workflow_definitions"].clone()).context("模板工作流无效")?;
    ensure!(
        workflows
            .iter()
            .any(|w| t["active_workflow_id"] == w.workflow_id),
        "找不到模板工作流"
    );
    ensure!(t["import_template"].is_object(), "找不到字段映射");
    for key in [
        "settings",
        "workflow_definitions",
        "active_workflow_id",
        "import_template",
    ] {
        if !t[key].is_null() {
            m[key] = t[key].clone();
        }
    }
    if field(m, "description").is_empty() {
        m["description"] = field(t, "description").into();
    }
    dictionary::apply_template(dir, m, &t["dictionary_set"])
}
