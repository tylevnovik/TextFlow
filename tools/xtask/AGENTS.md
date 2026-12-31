# 仓库工具

- 本目录由根 `.cargo/config.toml` 的 `cargo xtask` 别名调用，使用独立清单和锁。`src/main.rs` 是子命令入口，库中按职责组织。产品依赖图在 `src/architecture.rs`，开工查询在 `src/architecture/impact.rs`，工作流与原生回放入口在 `src/validation.rs`，文件发布和验证从 `src/build.rs` 开始。`tools/native-dist` 属于产品 workspace。
- [协作看板](../../docs/architecture/board.md)在 `src/board`。`workspace.rs` 按调用目录找到 Git 公共目录，`store.rs` 负责事务，`change.rs` 校验状态和认领，`render.rs` 与 `view/` 生成本机视图。用 `cargo test --locked --manifest-path tools/xtask/Cargo.toml --test board` 在临时仓库验证跨工作树竞争与交接。禁止把测试任务写入实际项目的共享库。
- 改动命令的负责人同步检查 [开发指南](../../docs/development.md) 和相关 CI。不要在产品 crate 引入开发工具。跨工作区的依赖变更需核对各自的锁。对于新增的本地产品依赖，先解释为什么需要该方向，再调整允许列表与生成图。不要为了通过检查覆盖已有节点或结果基准。
- 直接运行 `cargo test --locked --manifest-path tools/xtask/Cargo.toml --lib`。定位单模块可在末尾加 `architecture::` 或 `wiki::`。合入后执行 `cargo xtask test-tools` 和仓库要求的全部相关检查。`cargo xtask wiki` 的输出须指向测试目录，避免覆盖手工编辑的 Wiki 页面。
- 语义发布验收由 `src/semantic/runner.rs` 运行独立进程。`suites.rs` 组装请求，`retrieval.rs` 依据实际命中、贡献和候选复核混合检索。使用[固定输入与本地模型](../../docs/benchmark-inference.md#复现)，保留正反例，不把语料原文写入报告。
- 打包与回放使用各自的临时项目和设备时段。发布默认仅制作 Studio 便携包。按根规则验证包内独立进程与空用户模型库，测试输入、截图和机器日志留在隔离目录。

## 开工前核对

检查命令别名、独立锁、CI 调用和被启动的程序。改入口同步开发说明并跑 `cargo xtask test-tools`，生成 Wiki 时使用独立目录。
