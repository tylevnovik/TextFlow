# 第三方清单

- 按 [README](README.md) 区分 Studio、Compute 的目标和发布依赖，两者都包含推理进程。检查实际来源、锁定版本、许可证正文、图标与随包资源。缺失声明或同名来源冲突时保留失败信息。
- 从仓库根目录运行 `cargo test --locked --manifest-path tools/native-notices/Cargo.toml` 和 `cargo xtask test-tools`。在独立目录比较清单，不把本机路径、私有数据或权重写入交付物。清单被 [Dist](../native-dist/AGENTS.md) 消费，发行内容变化按根规则验包。

## 开工前核对

检查发布目标、两个版本的 Cargo 依赖树、资源声明和 Dist 的清单读取。用独立输出路径复核正文、来源及组件名。
