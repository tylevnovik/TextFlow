//! Pure Rust guest interface for the TextFlow table ABI. Build as a
//! wasm32-unknown-unknown cdylib. The host owns no pointers into Rust objects.
pub use serde_json::{Value, json};
use std::sync::Mutex;
pub type Table = Vec<Value>;
pub type Result = std::result::Result<Table, String>;
static BUFFER: Mutex<Vec<u8>> = Mutex::new(Vec::new());

#[doc(hidden)]
pub fn buffer(bytes: Vec<u8>) -> u64 {
    let slot = ((bytes.as_ptr() as usize as u64) << 32) | bytes.len() as u64;
    *BUFFER.lock().unwrap() = bytes;
    slot
}
#[doc(hidden)]
pub fn describe(manifest: Value) -> u64 {
    buffer(serde_json::to_vec(&manifest).unwrap())
}
#[doc(hidden)]
pub fn process(run: fn(&[Value], &Value) -> Result) -> u64 {
    let raw = std::mem::take(&mut *BUFFER.lock().unwrap());
    let value: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return describe(json!({"error":"输入 JSON 格式不正确"})),
    };
    drop(raw);
    let Some(rows) = value["rows"].as_array() else {
        return describe(json!({"error":"输入需要 rows 数组"}));
    };
    match run(rows, &value["config"]) {
        Ok(output) => buffer(serde_json::to_vec(&output).unwrap()),
        Err(error) => describe(json!({"error":error})),
    }
}

/// Export exactly one manifest and one table transform per Wasm module.
#[macro_export]
macro_rules! table_plugin {
    ($manifest:expr,$run:path $(,)?) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn textflow_manifest_v1() -> u64 {
            $crate::describe($manifest)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn textflow_alloc(len: u32) -> u32 {
            ($crate::buffer(vec![0; len as usize]) >> 32) as u32
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn textflow_run() -> u64 {
            $crate::process($run)
        }
    };
}
