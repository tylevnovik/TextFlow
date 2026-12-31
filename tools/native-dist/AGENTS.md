# 分发与验包

本工具是根 Cargo 工作区成员。开发命令从 [xtask](../xtask/AGENTS.md) 的 `src/build.rs` 进入。只生成 [Windows 分发](../../docs/development.md#windows-分发) 中用户指定的包。默认 Studio 便携包已含 Compute 与 Infer。

- `src/resources.rs` 检查资源。`src/bundles.rs` 和 [Models](../../crates/textflow-models/AGENTS.md) 共同校验模型来源与内容。`src/package.rs` 组织随包材料，`src/package/examples.rs` 生成实际样例。权重、工作区和用户模型库都不进源码。
- `src/verify.rs` 从成品检查文件并做隔离启动。`verify/compute.rs` 验证独立计算，`verify/models.rs` 验证内置推理与用户库隔离。验包必须使用本轮成品。不要让开发机工作区、已安装的模型或测试进程路径掩盖漏包。
- 局部用 `cargo test --locked -p textflow-dist`、`cargo run --locked -p textflow-dist -- resources`。若修改随包内容或交付流程，按根目录命令构建、验包，用同一暂存目录做相应回放。记录提交、压缩包摘要和未覆盖的平台。

## 开工前核对

从资源清单核对实际打包文件、三个可执行程序及空用户库下的推理。交付改动按根规则执行构建和验包。
