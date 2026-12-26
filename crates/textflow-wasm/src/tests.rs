use super::*;

const META: &str = r#"{"id":"example.table","name":"测试","version":"1.0","params":[
    {"key":"n","label":"数量","kind":"number","default":2},
    {"key":"enabled","label":"启用","kind":"bool","default":true},
    {"key":"text","label":"文字","kind":"text","default":"河"}
]}"#;
const DATA: &str = r#"[{"词":"河","频次":2,"占比":0.5,"可见":true,"备注":null}]"#;
const OUTPUT: u32 = 32768;

fn escaped(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in bytes {
        write!(&mut out, "\\{byte:02x}").unwrap();
    }
    out
}

fn slot(ptr: u32, len: usize) -> String {
    format!("i64.const {}", (u64::from(ptr) << 32 | len as u64) as i64)
}

// Keep fixtures independent of the host compiler, SDK and any installed plugins.
fn guest(meta: &str, output: &str) -> String {
    format!(
        r#"(module
        (memory (export "memory") 1)
        (data (i32.const 0) "{}")
        (data (i32.const {OUTPUT}) "{}")
        (func (export "textflow_manifest_v1") (result i64) {})
        (func (export "textflow_alloc") (param i32) (result i32) i32.const 16384)
        (func (export "textflow_run") (result i64) {})
    )"#,
        escaped(meta.as_bytes()),
        escaped(output.as_bytes()),
        slot(0, meta.len()),
        slot(OUTPUT, output.len())
    )
}

fn compile(wat: &str) -> Result<Plugin> {
    Plugin::compile(&wat::parse_str(wat).expect("valid WAT fixture"))
}

fn rejects<T: std::fmt::Debug>(result: Result<T>, reason: &str) {
    let message = format!("{:#}", result.expect_err("an invalid plugin should fail"));
    assert!(
        message.contains(reason),
        "expected {reason:?} in {message:?}"
    );
}

#[test]
fn invalid_modules_or_unsupported_abi_never_run() {
    for bytes in [b"not wasm".as_slice(), b"\0asm", b"\0asm\x02\0\0\0"] {
        assert!(Plugin::compile(bytes).is_err());
    }
    let mut huge = wat::parse_str(guest(META, DATA)).unwrap();
    huge.resize(MAX_MODULE + 1, 0);
    rejects(Plugin::compile(&huge), "4 MiB");

    let src = guest(META, DATA);
    for field in [
        "memory",
        "textflow_alloc",
        "textflow_manifest_v1",
        "textflow_run",
    ] {
        assert!(
            compile(&src.replace(&format!("\"{field}\""), "\"other\"")).is_err(),
            "{field}"
        );
    }
    assert!(compile(&src.replace("(param i32)", "(param i64)")).is_err());
}

#[test]
fn host_functions_memory_and_wasi_are_unavailable() {
    for import in [
        r#"(import "host" "log" (func (param i32)))"#,
        r#"(import "wasi_snapshot_preview1" "fd_write" (func))"#,
        r#"(import "env" "flag" (global i32))"#,
        r#"(import "env" "table" (table 1 funcref))"#,
    ] {
        let src = guest(META, DATA).replace("(module", &format!("(module {import}"));
        rejects(compile(&src), "导入");
    }
    let src = guest(META, DATA).replace(
        r#"(memory (export "memory") 1)"#,
        r#"(import "env" "mem" (memory 1)) (export "memory" (memory 0))"#,
    );
    rejects(compile(&src), "导入");
}

#[test]
fn fresh_memory_and_globals_for_every_call() {
    // A second call in the same instance would see a stale flag or modified byte.
    let src = guest(META, DATA)
        .replace("(module", "(module (global $used (mut i32) (i32.const 0))")
        .replace(
            &slot(OUTPUT, DATA.len()),
            &format!(
                r#"
            global.get $used
            i32.const 8192 i32.load8_u
            i32.or if unreachable end
            i32.const 1 global.set $used
            i32.const 8192 i32.const 1 i32.store8
            {}"#,
                slot(OUTPUT, DATA.len())
            ),
        );
    let plugin = compile(&src).unwrap();
    let expected: Vec<Value> = serde_json::from_str(DATA).unwrap();
    for n in 0..3 {
        assert_eq!(
            plugin.execute(&[json!({"a":n})], &json!({})).unwrap(),
            expected
        );
    }
}

// wasmi meters bulk copies by length. Finite loops also terminate quickly
// if metering is accidentally disabled during development.
const BURN: &str = "(local $left i32) i32.const 500000 local.set $left
    (loop
        i32.const 0 i32.const 0 i32.const 65536 memory.copy
        local.get $left i32.const 1 i32.sub local.tee $left br_if 0
    )";

#[test]
fn start_and_manifest_have_a_bounded_fuel_budget() {
    let src = guest(META, DATA);
    let on_start = src.replace(
        "(module",
        &format!("(module (func $start {BURN}) (start $start)"),
    );
    rejects(compile(&on_start), "fuel");
    let meta = slot(0, META.len());
    let on_meta = src.replace(&meta, &format!("{BURN} {meta}"));
    rejects(compile(&on_meta), "fuel");
}

#[test]
fn run_is_metered_independently() {
    let end = slot(OUTPUT, DATA.len());
    let src = guest(META, DATA).replace(&end, &format!("{BURN} {end}"));
    let plugin = compile(&src).unwrap();
    rejects(plugin.execute(&[], &json!({})), "fuel");
}

#[test]
fn memory_limits_apply_to_initial_allocation_and_growth() {
    let src = guest(META, DATA);
    let pages = MEMORY / 65536;
    assert!(
        compile(&src.replace(
            r#"(export "memory") 1"#,
            &format!(r#"(export "memory") {}"#, pages + 1)
        ))
        .is_err()
    );
    assert!(compile(&src.replace("(module", "(module (table 16385 funcref)")).is_err());
    let end = slot(OUTPUT, DATA.len());
    let grow = src.replace(&end, &format!("i32.const {pages} memory.grow drop {end}"));
    assert!(compile(&grow).unwrap().execute(&[], &json!({})).is_err());
}

#[test]
fn forged_pointers_and_lengths_cannot_escape_the_guest() {
    let src = guest(META, DATA);
    for ptr in [u32::MAX, 65535] {
        rejects(
            compile(&src.replace(&slot(0, META.len()), &slot(ptr, 2))),
            "线性内存",
        );
        let alloc = src.replace("i32.const 16384", &format!("i32.const {}", ptr as i32));
        rejects(
            compile(&alloc).unwrap().execute(&[], &json!({})),
            "输入缓冲区",
        );
        let ret = src.replace(&slot(OUTPUT, DATA.len()), &slot(ptr, 2));
        rejects(compile(&ret).unwrap().execute(&[], &json!({})), "线性内存");
    }
    for n in [0, MAX_MANIFEST + 1] {
        rejects(
            compile(&src.replace(&slot(0, META.len()), &slot(0, n))),
            "字节数",
        );
    }
    for n in [0, MAX_IO + 1] {
        let ret = src.replace(&slot(OUTPUT, DATA.len()), &slot(0, n));
        rejects(compile(&ret).unwrap().execute(&[], &json!({})), "字节数");
    }
}

#[test]
fn manifest_and_parameter_validation_precede_execution() {
    let plugin = compile(&guest(META, DATA)).unwrap();
    let manifest = &plugin.manifest;
    let defaults = json!({"n":2,"enabled":true,"text":"河"});
    assert_eq!(manifest.configure(&json!({})).unwrap(), defaults);
    assert_eq!(
        manifest
            .configure(&json!({"n":1.25,"enabled":false}))
            .unwrap(),
        json!({"n":1.25,"enabled":false,"text":"河"})
    );
    for bad in [
        json!(false),
        json!({"extra":"1"}),
        json!({"n":"2"}),
        json!({"enabled":1}),
        json!({"text":null}),
        json!({"text":"a".repeat(4097)}),
    ] {
        assert!(plugin.execute(&[], &bad).is_err(), "{bad}");
    }
    for bad in [
        META.replace("example.table", "../foo"),
        META.replace("测试", "\\n"),
        META.replace("1.0", "1/2"),
        META.replace("\"text\",\"label\"", "\"n\",\"label\""),
        META.replace("\"default\":2", "\"default\":true"),
        META.replace("\"id\":", "\"path\":\"x\", \"id\":"),
        META.replace("\"number\"", "\"file\""),
        "{".into(),
    ] {
        assert!(compile(&guest(&bad, DATA)).is_err(), "{bad}");
    }
}

#[test]
fn workflow_requires_explicit_binding_of_the_exact_plugin() {
    let bytes = wat::parse_str(guest(META, DATA)).unwrap();
    let plugin = Arc::new(Plugin::compile(&bytes).unwrap());
    let other = Arc::new(compile(&guest(META, "[]")).unwrap());
    let hash = plugin.sha256.clone();
    assert_eq!(hash, digest(&bytes));
    assert_eq!(
        digest(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    for bad in [hash[..63].to_owned(), "X".repeat(64), "A".repeat(64)] {
        assert!(Step::new(bad, "demo".into(), 1, json!({})).is_err());
    }
    for ordinal in [0, 33] {
        assert!(Step::new(hash.clone(), "demo".into(), ordinal, json!({})).is_err());
    }
    let mut step = Step::new(hash.clone(), "demo".into(), 1, json!({})).unwrap();
    assert!(step.program().is_err());
    assert!(step.bind(other.clone()).is_err());
    step.params = json!({"enabled":null});
    assert!(step.bind(plugin.clone()).is_err());
    step.params = json!({"enabled":false});
    step.bind(plugin).unwrap();
    assert_eq!(step.program().unwrap().sha256, hash);

    let mut encoded = serde_json::to_value(&step).unwrap();
    assert!(encoded.get("plugin").is_none());
    let restored: Step = serde_json::from_value(encoded.clone()).unwrap();
    assert!(restored.program().is_err());
    encoded["plugin"] = json!("demo.wasm");
    assert!(serde_json::from_value::<Step>(encoded).is_err());
    step.sha256 = other.sha256.clone();
    assert!(step.program().is_err());
}

fn execute_output(output: &str) -> Result<Vec<Value>> {
    compile(&guest(META, output))
        .unwrap()
        .execute(&[], &json!({}))
}

#[test]
fn table_rows_must_have_named_scalar_columns() {
    assert!(execute_output("[]").unwrap().is_empty());
    rejects(execute_output(r#"{"error":"参数不合法"}"#), "参数不合法");
    rejects(execute_output(r#"[{"a":1,"a":2}]"#), "重复列名");
    for output in [
        "null",
        "{}",
        "not JSON",
        "[] trailing",
        "[1]",
        "[{}]",
        "[[],{}]",
        r#"[{"name":"ok"},null]"#,
        r#"[{"a":[] }]"#,
        r#"[{"a":{} }]"#,
        r#"[{" ":1}]"#,
        r#"[{"a\n":1}]"#,
        r#"[{"n":1e999}]"#,
    ] {
        assert!(execute_output(output).is_err(), "{output}");
    }
    let long = "a".repeat(161);
    assert!(execute_output(&json!([{long:1}]).to_string()).is_err());
    let mut rows: Vec<_> = (0..MAX_COLUMNS)
        .map(|i| json!({format!("c{i}"):1}))
        .collect();
    assert_eq!(
        execute_output(&json!(rows).to_string()).unwrap().len(),
        MAX_COLUMNS
    );
    rows.push(json!({"extra":1}));
    assert!(execute_output(&json!(rows).to_string()).is_err());
}

#[test]
fn input_and_output_are_bounded_separately() {
    let plugin = compile(&guest(META, DATA)).unwrap();
    let rows = vec![Value::Null; MAX_ROWS + 1];
    rejects(plugin.execute(&rows, &json!({})), "输入");
    rejects(
        plugin.execute(&[json!({"a":"x".repeat(MAX_IO)})], &json!({})),
        "8 MiB",
    );

    // Generate the oversized JSON table inside linear memory from one
    // eight-byte record. The module itself stays well below the file limit.
    let len = 8 * (MAX_ROWS + 1) + 1;
    let body = format!(
        "(local $offset i32)
        i32.const 1 local.set $offset
        (loop
            local.get $offset i64.const {} i64.store
            local.get $offset i32.const 8 i32.add local.tee $offset
            i32.const {len} i32.lt_u br_if 0
        )
        i32.const 0 i32.const 91 i32.store8
        i32.const {} i32.const 93 i32.store8
        {}",
        i64::from_le_bytes(*br#"{"a":1},"#),
        len - 1,
        slot(0, len)
    );
    let src = guest(META, DATA)
        .replace(r#"(export "memory") 1"#, r#"(export "memory") 16"#)
        .replace(&slot(OUTPUT, DATA.len()), &body);
    rejects(compile(&src).unwrap().execute(&[], &json!({})), "100000");
}

#[test]
fn table_cell_limit_applies_even_within_the_row_and_byte_limits() {
    let row = r#"{"a":1,"b":1,"c":1,"d":1,"e":1,"f":1}"#;
    let table = format!("[{}]", vec![row; 83_334].join(","));
    assert!(table.len() < MAX_IO);
    rejects(output::decode(table.as_bytes()), "单元格");
}
