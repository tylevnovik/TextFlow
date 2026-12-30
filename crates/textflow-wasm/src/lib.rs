//! TextFlow table ABI v1. No WASI or host calls. Only the caller may provide
//! a compiled program. A saved request never points to a file or embeds code.
#![forbid(unsafe_code)]
mod contract;
pub use contract::{Column, ColumnKind, Contract, Role};
mod manifest;
mod output;
use anyhow::{Context, Result, ensure};
pub use manifest::{Kind, Manifest, Parameter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
};
use wasmi::{Engine, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

pub const MAX_ROWS: usize = 100_000;
pub const MAX_MODULE: usize = 4 << 20;
const MAX_MANIFEST: usize = 32 << 10;
const MAX_IO: usize = 8 << 20;
const MAX_COLUMNS: usize = 128;
const MEMORY: usize = 64 << 20;
const START_FUEL: u64 = 4_000_000;
const RUN_FUEL: u64 = 200_000_000;
pub fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut digest = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(digest, "{b:02x}").unwrap()
    }
    digest
}
pub fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|x| x.is_ascii_digit() || matches!(x, b'a'..=b'f'))
}
pub fn read(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_file(), "请选择单个 .wasm 文件");
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take((MAX_MODULE + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_MODULE, "插件文件超过 4 MiB");
    Ok(bytes)
}
struct VM {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    run: TypedFunc<(), i64>,
}
impl VM {
    fn open(engine: &Engine, module: &Module) -> Result<(Self, Manifest)> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY)
            .instances(1)
            .memories(1)
            .tables(1)
            .table_elements(16_384)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(engine, limits);
        store.limiter(|l| l);
        store.set_fuel(START_FUEL)?;
        let instance = wasmi::Linker::new(engine)
            .instantiate_and_start(&mut store, module)
            .context("初始化插件失败，请检查内存或计算限制")?;
        let memory = instance
            .get_memory(&store, "memory")
            .context("缺少导出 memory")?;
        let meta = instance
            .get_typed_func::<(), i64>(&store, "textflow_manifest_v1")
            .context("需要 TextFlow v1 插件，缺少 textflow_manifest_v1")?;
        let alloc = instance.get_typed_func::<i32, i32>(&store, "textflow_alloc")?;
        let run = instance.get_typed_func::<(), i64>(&store, "textflow_run")?;
        let slot = meta.call(&mut store, ()).context("读取插件说明失败")?;
        let this = Self {
            store,
            memory,
            alloc,
            run,
        };
        let spec: Manifest = serde_json::from_slice(this.bytes(slot, MAX_MANIFEST)?)
            .context("插件说明不符合 TextFlow v1 规范")?;
        spec.validate()?;
        Ok((this, spec))
    }
    fn bytes(&self, slot: i64, max: usize) -> Result<&[u8]> {
        let start = ((slot as u64) >> 32) as usize;
        let len = slot as u32 as usize;
        ensure!(
            (1..=max).contains(&len),
            "插件返回的字节数无效，允许 1 到 {max} 字节"
        );
        self.memory
            .data(&self.store)
            .get(start..start.saturating_add(len))
            .context("插件返回地址超出线性内存")
    }
    fn evaluate(&mut self, payload: &[u8]) -> Result<Vec<Value>> {
        self.store.set_fuel(RUN_FUEL)?;
        let ptr = self.alloc.call(&mut self.store, payload.len() as i32)? as u32 as usize;
        self.memory
            .write(&mut self.store, ptr, payload)
            .context("插件输入缓冲区越界")?;
        let slot = self
            .run
            .call(&mut self.store, ())
            .context("插件执行失败，可能超出计算或内存限制")?;
        output::decode(self.bytes(slot, MAX_IO)?)
    }
}

struct Buffer(Vec<u8>);
impl Write for Buffer {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.0.len() + b.len() > MAX_IO {
            return Err(io::Error::other("插件输入超过 8 MiB，请先筛选或汇总数据"));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Compiled code may be shared across nodes. Linear memory and fuel are reset
/// by starting a fresh instance for every execution.
#[derive(Clone)]
pub struct Plugin {
    engine: Engine,
    module: Module,
    pub manifest: Manifest,
    pub sha256: String,
}
impl std::fmt::Debug for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("sha256", &self.sha256)
            .finish_non_exhaustive()
    }
}
impl Plugin {
    pub fn compile(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_MODULE && bytes.starts_with(b"\0asm"),
            "需要 .wasm 二进制文件（不超过 4 MiB）"
        );
        let mut config = wasmi::Config::default();
        config
            .enforced_limits(wasmi::EnforcedLimits::strict())
            .consume_fuel(true)
            .wasm_multi_memory(false)
            .set_max_recursion_depth(256);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).context("无法编译 Wasm 模块")?;
        ensure!(
            module.imports().next().is_none(),
            "插件不能导入外部函数、WASI、内存或文件接口"
        );
        let (_, manifest) = VM::open(&engine, &module)?;
        Ok(Self {
            engine,
            module,
            manifest,
            sha256: digest(bytes),
        })
    }
    pub fn execute(&self, rows: &[Value], params: &Value) -> Result<Vec<Value>> {
        ensure!(rows.len() <= MAX_ROWS, "插件输入不可超过 {MAX_ROWS} 行");
        let config = self.manifest.configure(params)?;
        if let Some(schema) = &self.manifest.schema {
            schema.check_input(rows)?;
        }
        #[derive(Serialize)]
        struct Request<'a> {
            config: Value,
            rows: &'a [Value],
        }
        let mut payload = Buffer(vec![]);
        serde_json::to_writer(&mut payload, &Request { config, rows })?;
        let (mut vm, _) = VM::open(&self.engine, &self.module)?;
        let output = vm.evaluate(&payload.0)?;
        if let Some(schema) = &self.manifest.schema {
            schema.check_output(&output)?;
        }
        Ok(output)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub sha256: String,
    #[serde(default)]
    pub node_id: String,
    pub label: String,
    pub ordinal: usize,
    #[serde(default = "empty")]
    pub params: Value,
    #[serde(skip)]
    plugin: Option<Arc<Plugin>>,
}
fn empty() -> Value {
    json!({})
}
impl Step {
    pub fn new(sha256: String, label: String, ordinal: usize, params: Value) -> Result<Self> {
        let value = Self {
            sha256,
            label,
            ordinal,
            params,
            plugin: None,
            node_id: String::new(),
        };
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(valid_digest(&self.sha256), "插件编号格式不正确");
        ensure!(
            (1..=32).contains(&self.ordinal),
            "一个流程最多使用 32 个 Wasm 节点"
        );
        ensure!(
            !self.label.trim().is_empty() && self.label.len() <= 256,
            "请填写插件节点名称，最长 256 字节"
        );
        ensure!(self.params.is_object(), "插件设置必须是对象");
        Ok(())
    }
    pub fn bind(&mut self, plugin: Arc<Plugin>) -> Result<()> {
        self.validate()?;
        ensure!(
            self.sha256 == plugin.sha256,
            "插件文件与已保存工作流的 SHA-256 不匹配"
        );
        plugin.manifest.configure(&self.params)?;
        self.plugin = Some(plugin);
        Ok(())
    }
    pub fn program(&self) -> Result<&Plugin> {
        self.validate()?;
        let plugin = self.plugin.as_deref().with_context(|| {
            format!(
                "「{}」未加载插件 {}。请在设置中启用，或在 Compute 提供 --plugin 文件。",
                self.label, self.sha256
            )
        })?;
        ensure!(self.sha256 == plugin.sha256, "插件内容与工作流不符");
        Ok(plugin)
    }
}

#[cfg(test)]
mod tests;
