use super::store;
use crate::{engine::Action, model::field};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) fn view(m: &mut Value, action: Action, p: &Value) -> Result<Value> {
    let views = m["corpus_views"].as_array_mut().context("缺少视图列表")?;
    let patch = &p["view"];
    let key = if action == Action::DeleteCorpusView {
        field(p, "view_id")
    } else {
        field(patch, "id")
    };
    let index = views.iter().position(|v| v["id"] == key);
    if action == Action::DeleteCorpusView {
        return Ok(views.remove(index.context("视图已不存在")?));
    }
    let mut v = if action == Action::CreateCorpusView {
        json!({"id":store::id("view"),"created_at":store::now()?,"resource_ids":[],"doc_ids":[],"filter_spec":{}})
    } else {
        views[index.context("视图已不存在")?].clone()
    };
    for k in ["name", "resource_ids", "doc_ids", "filter_spec"] {
        if let Some(item) = patch.get(k) {
            v[k] = item.clone();
        }
    }
    ensure!(
        !field(&v, "name").trim().is_empty()
            && v["filter_spec"].is_object()
            && v["doc_ids"].is_array()
            && v["resource_ids"].is_array(),
        "请检查视图名称和筛选条件"
    );
    v["updated_at"] = store::now()?.into();
    if action == Action::CreateCorpusView {
        views.push(v.clone())
    } else {
        views[index.unwrap()] = v.clone();
    }
    Ok(v)
}

pub(super) fn spec(m: &mut Value, p: &Value) -> Result<Value> {
    let specs = m["ingestion_specs"]
        .as_array_mut()
        .context("缺少导入规格列表")?;
    let key = field(p, "id");
    let index = specs.iter().position(|s| s["id"] == key);
    let mut base = if let Some(i) = index {
        specs[i].clone()
    } else {
        json!({"id":if key.is_empty(){store::id("ingestion")}else{key.to_string()},"created_at":store::now()?})
    };
    let mut rule = json!({"source_profile":"generic","field_mappings":[],"text_build":{},"dedupe_rules":{},"metadata_normalization_rules":{}});
    for (k, v) in rule.as_object_mut().unwrap() {
        if let Some(new) = p.get(k).or_else(|| base.get(k)) {
            *v = new.clone();
        }
    }
    ensure!(
        rule["field_mappings"].is_array() && rule["text_build"].is_object(),
        "字段映射或正文配置无效"
    );
    base["spec_hash"] = store::digest(&rule)?.into();
    base["name"] = p["name"].clone();
    ensure!(!field(&base, "name").trim().is_empty(), "请填写规格名称");
    base["updated_at"] = store::now()?.into();
    base.as_object_mut()
        .unwrap()
        .append(rule.as_object_mut().unwrap());
    if let Some(i) = index {
        specs[i] = base.clone()
    } else {
        specs.push(base.clone())
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_view_and_stable_ingestion_identity() -> Result<()> {
        let mut m = json!({"corpus_views":[],"ingestion_specs":[]});
        let mut v = view(
            &mut m,
            Action::CreateCorpusView,
            &json!({"view":{"name":"view","doc_ids":["A"],"filter_spec":{"year":2022}}}),
        )?;
        v["name"] = json!("new");
        view(&mut m, Action::UpdateCorpusView, &json!({"view":v}))?;
        assert_eq!(m["corpus_views"][0]["name"], "new");
        view(
            &mut m,
            Action::DeleteCorpusView,
            &json!({"view_id":v["id"]}),
        )?;
        let a = spec(
            &mut m,
            &json!({"name":"初稿","text_build":{"delimiter":" ","fields":["A"]}}),
        )?;
        let b = spec(
            &mut m,
            &json!({"id":a["id"],"name":"修改名称","text_build":{"fields":["A"],"delimiter":" "}}),
        )?;
        assert_eq!(a["spec_hash"], b["spec_hash"]);
        assert_eq!(m["ingestion_specs"].as_array().unwrap().len(), 1);
        Ok(())
    }
}
