# Rust 表格插件

- `sdk` 与 `term-share` 共用此处的清单和锁。接口按[表格接口 v1](../../docs/wasm.md#表格接口-v1-和限制)核对输入输出、内存所有权、错误和上限。对照 [Wasm 宿主](../../crates/textflow-wasm/AGENTS.md) 与项目授权逻辑，不能由插件自行信任新摘要。
- 从仓库根目录运行 `cargo test --locked --manifest-path plugins/rust/Cargo.toml --target-dir target/plugin-sdk`。按[编写插件](../../docs/wasm.md#编写插件)构建 `wasm32-unknown-unknown` 示例，验证实际模块、内容摘要和 `cargo xtask test-workflows`，不要手改生成的二进制。

## 开工前核对

核对 SDK、term-share 和 Wasm 宿主的表结构与 ABI，检查 Compute 输入、Core 授权和随包模块。接口变化要重建示例再做工作流回归。
