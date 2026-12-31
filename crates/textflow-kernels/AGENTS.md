# CPU 统计内核

- 输入来自 Compute 和 Core。`src/lib.rs` 定义词项、文档、年份和请求位，`pairs.rs` 负责窗口内共现，`phrases.rs` 管组合词，`similarity.rs` 管稀疏相似度。这里没有项目、模型或显示状态。神经网络的 CPU 与 GPU 算子见 [Infer](../textflow-infer/AGENTS.md)。
- 保留词频与文档频次的区别、稳定次序、重复项、空行、年份缺失、同分截断和精度。改向量化或分块时加慢速参考对照和边界长度。对返回借用或共享词项的路径，评估复制字节及保留周期。
- `src/runtime.rs` 区分 CLI 设置、桌面偏好和本次任务预算。复用 `install`，跨线程传递预算查 `bind_pool`。保持单线程路径，避免嵌套创建线程池。更改并行策略需与 [Compute 调度](../textflow-compute/AGENTS.md) 对照。
- 在根运行 `cargo test --locked -p textflow-kernels`。性能改动用同一输入、发布配置和 1 线程及多线程分别比对全量结果与峰值内存。再测 Compute 的相关调用和[整体基准](../../docs/benchmark.md)，记录 CPU、工作线程和数据规模。

## 开工前核对

对照 Compute 与 Core 的实际调用。优化前明确标量参考、并列顺序、线程预算与可复现的单线程和并行对照。
