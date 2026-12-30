//! The application owns this registry. Project directories and imported
//! archives never supply plugin code or paths to the runtime.
use super::store;
use crate::{
    engine::Action,
    model::{Workspace, field},
    workflow::CatalogEntry,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
use textflow_compute::wasm::{self, Kind, Manifest, Plugin};

const DIR: &str = "wasm-plugins";
const INDEX: &str = "index.json";
const MAX_ENTRIES: usize = 128;

#[derive(Serialize, Deserialize, Debug)]
struct Entry {
    sha256: String,
    manifest: Manifest,
    enabled: bool,
}
impl Entry {
    fn definition(&self) -> Value {
        let spec = &self.manifest;
        let params=spec.params.iter().map(|p|json!({
            "param_id":p.key,"label":p.label,"kind":match p.kind {Kind::Bool=>"boolean",Kind::Text=>"string",Kind::Number=>"number"},"default_value":p.default
        })).collect::<Vec<_>>();
        let mut def = json!({
            "type":format!("wasm_{}",self.sha256),
            "title":spec.name,"category":"analysis",
            "description":format!("Wasm · {} v{} · {}   {}",spec.id,spec.version,&self.sha256[..8],spec.description),
            "inputs":[{"port_id":"table_in","port_type":"AnyTable","label":"输入表"}],
            "outputs":[{"port_id":"wasm_table","port_type":"AnyTable","label":"插件结果","result_bundle_key":"wasm_table","artifact_kind":"table"}],
            "params":params,"runtime":{"step_id":"analysis","executor":"wasm.table"},
            "graph":{"size":{"width":320,"height":180},"toolbox_order":399}
        });
        if let Some(schema) = &spec.schema {
            def["inputs"][0]["columns"] = json!(schema.input);
            def["outputs"][0]["columns"] = json!(schema.output);
            def["runtime"]["table_contract"] = json!(schema);
        }
        def
    }
}
fn index(root: &Path) -> Result<Vec<Entry>> {
    ensure!(!root.as_os_str().is_empty(), "未指定本机插件目录");
    let path = store::child(&store::child(root, DIR)?, INDEX)?;
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let reader = std::fs::File::open(path)?.take(8 << 20);
    let entries: Vec<Entry> =
        serde_json::from_reader(reader).context("请检查本地 Wasm 插件索引")?;
    let mut seen = std::collections::BTreeSet::new();
    ensure!(entries.len() <= MAX_ENTRIES, "插件过多");
    for e in &entries {
        ensure!(
            wasm::valid_digest(&e.sha256) && seen.insert(&e.sha256),
            "插件索引的内容摘要无效或重复"
        );
        e.manifest.validate()?;
    }
    Ok(entries)
}
pub(crate) fn extend_catalog(root: &Path, catalog: &mut Value) -> Result<()> {
    let entries = index(root)?;
    let definitions = catalog["node_definitions"]
        .as_array_mut()
        .context("无法读取节点目录")?;
    for entry in &entries {
        if entry.enabled {
            let def = entry.definition();
            ensure!(
                !definitions.iter().any(|d| d["type"] == def["type"]),
                "Wasm 节点与目录冲突"
            );
            definitions.push(def)
        }
    }
    catalog["wasm_plugins"] = serde_json::to_value(entries)?;
    Ok(())
}

pub(crate) fn extend(root: &Path, workspace: &mut Workspace) {
    let fill = || -> Result<()> {
        for entry in index(root)? {
            if entry.enabled {
                let definition: CatalogEntry =
                    serde_json::from_value(entry.definition()).context("无法读取插件节点定义")?;
                ensure!(
                    !workspace
                        .node_definitions
                        .iter()
                        .any(|n| n.kind == definition.kind),
                    "Wasm 节点与目录冲突"
                );
                workspace.node_definitions.to_mut().push(definition);
            }
            workspace.wasm_plugins.push(serde_json::to_value(entry)?);
        }
        Ok(())
    };
    let mut fill = fill;
    if let Err(e) = fill() {
        workspace
            .index_warnings
            .push(format!("无法载入 Wasm 插件：{e:#}"))
    }
}
/// Experiment preflight checks parameter types against the same registry the
/// editor used. It never loads module code. Actual execution always goes
/// through `load`, including the content and enabled-state checks.
pub(super) fn experiment_manifests(
    root: &Path,
    graph: &crate::workflow::Workflow,
) -> Result<std::collections::HashMap<String, Manifest>> {
    let mut needed = graph
        .nodes
        .iter()
        .filter(|n| !n.bypassed())
        .filter_map(|n| n.node_type.strip_prefix("wasm_"))
        .filter(|hash| wasm::valid_digest(hash))
        .collect::<std::collections::BTreeSet<_>>();
    let mut manifests = std::collections::HashMap::new();
    if !needed.is_empty() {
        for entry in index(root)? {
            if needed.remove(entry.sha256.as_str()) {
                ensure!(
                    entry.enabled,
                    "插件「{}」已停用，请在设置中启用",
                    entry.manifest.name
                );
                manifests.insert(format!("wasm_{}", entry.sha256), entry.manifest);
            }
        }
        if let Some(hash) = needed.first() {
            anyhow::bail!("请在设置中安装原插件（SHA-256 {hash}）");
        }
    }
    Ok(manifests)
}

// Reuse compiled code across repeated runs/experiment variants. The registry
// and the actual bytes are always checked *before* looking up a cache hit.
// No instance or guest memory survives an invocation.
#[derive(Default)]
pub(super) struct Programs(std::collections::VecDeque<Arc<Plugin>>);

impl Programs {
    pub(super) fn load(&mut self, root: &Path, hash: &str) -> Result<Arc<Plugin>> {
        let entry = index(root)?
            .into_iter()
            .find(|e| e.sha256 == hash)
            .with_context(|| format!("请在设置中安装原插件（SHA-256 {hash}）"))?;
        ensure!(
            entry.enabled,
            "插件「{}」已停用，请在设置中启用",
            entry.manifest.name
        );
        let module = store::child(&store::child(root, DIR)?, &format!("{hash}.wasm"))?;
        let bytes = wasm::read(&module)?;
        ensure!(
            wasm::digest(&bytes) == hash,
            "已安装的插件被修改，请重新安装原文件"
        );
        let plugin = if let Some(i) = self.0.iter().position(|p| p.sha256 == hash) {
            self.0.remove(i).unwrap()
        } else {
            Arc::new(Plugin::compile(&bytes)?)
        };
        ensure!(
            plugin.manifest == entry.manifest,
            "插件说明已改变，请重新安装原文件"
        );
        // Cap retained modules, and never cache a large program.
        if bytes.len() <= 1 << 20 {
            self.0.push_front(plugin.clone());
            self.0.truncate(3);
        }
        Ok(plugin)
    }
}

pub(crate) fn command(root: &Path, action: Action, p: &Value) -> Result<Value> {
    let hash = field(p, "sha256");
    let file = Path::new(field(p, "path"));
    if action == Action::InspectPlugin {
        let bytes = wasm::read(file)?;
        let plugin = Plugin::compile(&bytes)?;
        return Ok(
            json!({"sha256":plugin.sha256,"manifest":plugin.manifest,"path":file,"size":bytes.len()}),
        );
    }
    let _guard = store::lock(root)?;
    ensure!(wasm::valid_digest(hash), "插件摘要不正确，请重新选择文件");
    let mut entries = index(root)?;
    let folder = store::directory(root, DIR)?;
    let path = store::child(&folder, &format!("{hash}.wasm"))?;
    if action == Action::InstallPlugin {
        let bytes = wasm::read(file)?;
        ensure!(
            wasm::digest(&bytes) == hash,
            "文件在确认后已改变，请重新检查"
        );
        let plugin = Plugin::compile(&bytes)?;
        entries.retain(|e| e.sha256 != hash);
        ensure!(entries.len() < MAX_ENTRIES, "插件数达到上限");
        entries.push(Entry {
            manifest: plugin.manifest,
            sha256: hash.to_owned(),
            enabled: true,
        });
        let mut tmp = tempfile::NamedTempFile::new_in(&folder)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&path)?;
    } else {
        ensure!(action == Action::SetPluginEnabled, "未知插件操作");
        let entry = entries
            .iter_mut()
            .find(|e| e.sha256 == hash)
            .context("未安装该插件")?;
        entry.enabled = p["enabled"].as_bool().context("需要启用状态")?;
        if entry.enabled {
            let bytes = wasm::read(&path)?;
            ensure!(
                wasm::digest(&bytes) == hash,
                "文件已被修改，请重新安装原插件"
            );
            ensure!(
                Plugin::compile(&bytes)?.manifest == entry.manifest,
                "插件与目录不一致"
            );
        }
    }
    store::atomic(
        &store::child(&folder, INDEX)?,
        &serde_json::to_value(&entries)?,
    )?;
    Ok(json!({"sha256":hash,"enabled":action==Action::InstallPlugin || p["enabled"]==true}))
}
