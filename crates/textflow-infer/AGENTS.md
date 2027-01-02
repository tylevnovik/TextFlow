# TextFlow Infer 开发入口

先遵守[仓库规则](../../AGENTS.md)和[执行契约](../../docs/adr/2026-12-31-boundaries.md)。默认使用 RTen。保持工作进程协议、模型指纹、后端名称、精度、截断标记和原始行序。设备不可用时明确报错。Vulkan 分块仍在显卡上运行。

## 按改动选择入口

- `src/backend.rs` 选择引擎和分词线程池。`src/schedule.rs` 保留逻辑批次、统一分词和输出元数据。RTen 与 Windows 图执行使用补齐后的输入，动态量化不能跨逻辑批合并。
- 普通 RTen 和并行 RTen 各在工作进程内复用一个有界线程池。并行版的分词、批次、图内矩阵运算共用线程。按原始行范围回填，保留词元和注意力预算。传输组宽不等于物理线程数。修改后跑 `specialized` 中的 `changing_group_widths` 和 `independent_batches`。
- `src/specialized/weights/` 读取已核验的 ONNX 张量，每个张量只取一次。`src/specialized/layout.rs` 统一层形状、K/V/Q 顺序、末层 CLS 和分类头。装包按投影交给各后端，保持层序，避免另存整套权重。
- CPU 在 `src/specialized/batches.rs` 分桶和复用线程工作区。在 `block.rs`、`linear.rs`、`attention.rs` 修改算子。保留可移植路径、硬件检测、尾块和标量参考对照。
- Vulkan 在 `src/specialized/gpu/waves.rs` 分波，`scratch.rs` 分配整组工作缓冲并更新两个槽的绑定，`queue.rs` 管理提交和等待。共用激活与输出缓冲，只有主机读回、元数据和命令槽轮换。提交后出错必须排空队列，未能排空时禁止重用。着色器在 `spirv.rs`，设备探测和不安全调用集中在 `vk.rs`。纯 INT8 编码器模型在 CoopMat 下启用 `W8A16` 权重压缩（`binding 0` 存 `u32` 打包 4×i8，寄存器就地解包为 `vec4<f16>`），`attn_out` 与 `down` 在 epilogue 融合 `+residual`，紧随的 LayerNorm 跳过残差读取。
- Kokoro Vulkan GPU 全链路位于 `src/speech/kokoro/gpu.rs` 与 `src/speech/kokoro/gpu_spirv.rs`，复用 `specialized::gpu::vk` 的设备、描述符、命令缓冲和管线缓存，不新增外部依赖或 `unsafe`。12 层 ALBERT 在 GPU 上与 CPU `phones`（TextCNN + BiLSTM）并行执行，`F0/N/encode/decode.0..3 → 零拷贝裁剪 → 谐波/STFT → 两级 iSTFTNet 声码器 → iSTFT` 在单次命令提交内常驻显存，仅回读最终 24 kHz 波形。通过 `--speech-meta` 在零长度结束帧后可选返回内核（`vk-coop-f16`/`vk-tiled-f32`）、精度（`W8-F32+gpu-FP16`/`W8-F32+gpu-FP32`）与设备名。

- Vulkan 冷启动时，设备建立和权重校验完成后即可装包，发出 `ready` 前仍须等分词器和网络都成功。协作矩阵按 K 维每次预读 32 个值，最后一次预读取首块。调整时保留工作组同步，检查所有线程的读写边界，并逐帧对照分波前后的向量字节和原始行序。

## 验证

在仓库根运行 `cargo test --locked -p textflow-infer`。常规测试覆盖无设备故障注入。实机按[开发文档](../../docs/development.md)准备已核验的只读模型库，设置 `TEXTFLOW_MODEL_DIR` 和 `TEXTFLOW_TEST_VULKAN=1`。依次将 `TEXTFLOW_GPU_FORCE_TILED` 设为 `0`、`1`，每次单独运行以下命令。

```powershell
cargo test --locked --release -p textflow-infer --test specialized -- --ignored --nocapture --test-threads=1
```

核对八模型、三波回填和实际引擎标签。自动模式取决于设备，强制分块必须为 `+fp32+vk-tiled`。同机同语料用[工作进程测速](../../tools/inference-bench/worker/README.md)分开比较载入和热运行。用[质量对照](../../tools/inference-bench/compare-cpu/README.md)检查精度、分组与线程稳定性。硬件作业串行运行。

复核大模型装包内存时，交替启动基线和候选的 release 程序，使用 `--model bge-m3 --backend specialized_gpu --threads 6`。保持分词器并行关闭、RTen 和 Rayon 各设为 6 线程。每次见到普通 `ready` 后核对模型指纹和引擎，在发请求前读取 Windows 的 `Process.PeakWorkingSet64`，关闭输入并等工作进程退出。两种模式各测至少三对，比较中位数。此值只衡量进程启动阶段的主机内存。

## 开工前核对

工作进程与 Language 通过 Neural 通信。模型、设备、精度或分波变化要复核握手、批次回填、向量缓存和真实后端，另查独立 worker 基准。
