# 独立推理测量

- 先分清两个锁文件。本目录的 `Cargo.toml` 用于对照不同研究引擎。[worker](worker/README.md) 有自己的清单和锁，直接启动指定的 `textflow-infer`，复用 [Neural](../../crates/textflow-neural/AGENTS.md) 的协议。
- 在仓库根目录按目标执行 `cargo test --locked --manifest-path tools/inference-bench/Cargo.toml` 或 `cargo test --locked --manifest-path tools/inference-bench/worker/Cargo.toml`。`cargo xtask test-tools` 只包含这里的 worker 测试。
- 比较性能时固定语料摘要、模型指纹、程序版本、后端、线程和批次，硬件计时串行。记录冷启动与热运行，保留原始基准，输出写入独立目录。不要把权重、原文或向量提交到仓库。

## 开工前核对

区分引擎对照和独立 worker。后者要核对实际 Infer 程序、Neural 帧、单批和分组顺序，协议变更还要联查 Language 与 xtask。
