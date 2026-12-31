# 表格插件宿主

- 修改前对照[接口说明](../../docs/wasm.md)和[独立 SDK](../../plugins/rust/sdk/src/lib.rs)。`src/manifest.rs` 管参数，`contract.rs` 管表结构，`output.rs` 检查输出。`src/lib.rs` 的 `Plugin` 编译和运行模块，`Step` 将已校验的模块与请求摘要绑定。
- 兼容性以接口版本、模块内容、参数、行顺序和标量类型为准。保留导入限制、内存与指令预算、单次运行隔离。不能自动执行旧 Python 插件。项目安装、授权和历史处理由 Core 负责，宿主不能借用工作台全局状态。
- 单测用 `cargo test --locked -p textflow-wasm`。跨接口用[插件构建和测试](../../docs/wasm.md#编写插件)中的两个 SDK 命令和 `cargo xtask test-workflows`。既要核对合法的空表，也要检查非法输出和耗尽预算后的下一次执行。

## 开工前核对

核对 Rust SDK、Compute 表格输入和 Core 授权。接口变化要重建示例模块，核对内容摘要并跑 `cargo xtask test-workflows`。
