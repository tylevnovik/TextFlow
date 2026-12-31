# 推理工作进程协议

- `src/lib.rs` 定义后端、协议版本与消息结构。传输在 `frame.rs`，握手在 `handshake.rs`，请求与返回形状在 `request.rs`，紧凑向量在 `vectors.rs`，输入和分组边界在 `limits.rs`。这些文件同在 `src`。本库不启动进程，不依赖模型文件或设备。
- [Language](../textflow-language/AGENTS.md) 决定请求的逻辑批次和顺序。[Infer](../textflow-infer/AGENTS.md) 核实后端并按设备能力执行。切勿把物理分波、帧分组和量化批次混用。截断行仍占用原位置。延迟 GPU 握手需区分设备准备完毕与模型已载入。
- 传输内测用 `cargo test --locked -p textflow-neural`。接口变更补有效和无效帧，并和两端联跑。保留独立验证程序检查实际字节及引擎名，另跑 `cargo xtask test-tools`。更换数值策略前查[缓存契约](../../docs/architecture/contracts.md)。

## 开工前核对

检查 Language 请求、Infer 应答、独立 worker 基准与 xtask 验证器是否按同一协议解释帧、顺序和精度。变更协议另跑 `cargo xtask test-tools`。
