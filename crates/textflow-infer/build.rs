//! The Windows debug RTen loader can exhaust the default 1 MiB main stack
//! opening the reviewed BGE-M3 graph before receiving a single request.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let source = "src/speech/lvdou.cpp";
    println!("cargo::rerun-if-changed={source}");
    let mut build = cc::Build::new();
    build.cpp(true).std("c++20").opt_level(3).file(source);
    if build.get_compiler().is_like_msvc() {
        build.flag("/utf-8").flag("/EHsc");
    }
    build.compile("lvdou");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var("PROFILE").as_deref() == Ok("debug")
    {
        // Reserve address space only. Keep the linker's initial commit size,
        // all other binaries and optimized builds unchanged.
        println!("cargo::rustc-link-arg-bin=textflow-infer=/STACK:4194304");
    }
}
