# TextFlow 纯 Rust GPU 推理引擎优化报告（2026-12-28）

> 这份记录来自 0.4.2 集成前的专项测试。文中的耗时和质量指标只对应当时的代码、样本与硬件。集成版修正了 FP16 次正规数舍入和 FP32 分块精度记录，并将 Vulkan 引擎修订号更新为 2。文中 scratch 下的文件是本机测量记录，不随源码或安装包分发。[当前复测步骤](development.md#验证-vulkan-两条计算路径)。

## 1. 结论总览

在 **AMD Radeon RX 7900 XTX**（24 GB 显存，ReBAR 已开启，Vulkan `1.4.349` / 驱动 `26.8.1`，支持 `VK_KHR_cooperative_matrix` 16×16×16 `f16×f16+f32→f32` 与 Wave32 子组算术）+ **Ryzen 7 7800X3D**（8C/16T）+ Windows 11 Pro x64（Rust `1.101.0`、Bun `1.3.14`）环境下，本次新增零下载、零新增依赖 crate 的纯 Rust **Vulkan Compute GPU 引擎**（`Backend::SpecializedGpu`，协议名 `"specialized_gpu"`，UI 标签 `"专用 GPU · 实验"`），并对既有 `Backend::Directml` 做了安全调度优化。

统一“按长度排序”口径下（`threads=6`，`repeats=5`，`b=16, g=8` / `b=64, g=2`），全部 **12 组隔离负载**实测对比：

- **相对优化后 `directml`**：**5.3× – 161.1×**（`rerank` **161.1×**、`e5` **151.5×**、`m3` **109.3×**、`bge-int8` **96.3×**、`bge` **39.3×**、`xnli-zh` **31.1×**）
- **相对最强 6T CPU 引擎（`specialized` / `specialized_q8`）**：**4.41× – 20.92×**（`m3` **20.92×**、`m3-long` **17.44×**、`rerank` **10.22×**、`sentiment-t2` **9.82×**、`xnli-zh` **7.70×**、`e5` **7.63×**、`bge-long` **6.83×**、`bge` **6.50×**）
- **峰值吞吐与算力利用率**：
  - `bge`：**51,350.5 texts/s**（**700,753.2 tok/s**，`9.97 ms`）
  - `xnli-zh`：**25,128.3 texts/s**（**915,515.8 tok/s**，`20.38 ms`，约 **38.9 TFLOPS / 62.1% MFU**）
  - `m3`：**5,827.9 texts/s**（**65,460.9 tok/s**，`87.85 ms`，约 **39.5 TFLOPS / 63.1% MFU**）
- **`textflow-compute` 端到端冷启动 CSV（`bge-small-zh-v1.5`，4,096 行，`t=6`）**：`specialized_gpu` 中位数 **`619.5 ms`**（vs `directml` `3,947.7 ms` **6.37×**、`rten` `3,365.1 ms` **5.43×**、`specialized` `2,005.1 ms` **3.24×**、`specialized_q8` `871.6 ms` **1.41×**）
- **精度与稳定性**：全量 **13 语料 / 8 模型** `13/13` 通过，token 总数与 `rten` 完全一致，全部 `grouped.changed_rows = 0`、`stability.changed_rows = 0`；FP32 `bge` / `bge-2048` / `bge-long` `mean_cosine` 均在 **`0.99999984 – 0.99999990`**；`xnli-zh` / `xnli-en` 准确率与 RTen **零变化**（`changed = 0`）；`ner-t2` **F1 = `0.96386`**（`120/123`）
- **依赖与安全边界**：零新增 Cargo crate（`Cargo.lock` 未添加任何 GPU 依赖）；零外部着色器编译器、零运行时 DLL 下载；Windows 仅通过 `LOAD_LIBRARY_SEARCH_SYSTEM32` 加载系统 `vulkan-1.dll`；`textflow-neural` / `textflow-language` / `textflow-worker-bench` 保持 `#![forbid(unsafe_code)]`；`#[allow(unsafe_code)]` 仅限于 `crates/textflow-infer/src/specialized/gpu/vk.rs`（以及既有 SIMD/DirectML 文件）。

---

## 2. 瓶颈根因与架构设计

### 2.1 为何 `Directml` 严重偏慢

1. **缺乏融合 GPU 量化算子**：ORT DirectML EP 无法融合 `DynamicQuantizeLinear + MatMulInteger`，导致目录中 6 个 INT8 模型（`bge-int8`、`e5`、`m3`、`sentiment-t2`、`ner-t2`、`rerank`）在每层频繁通过 PCIe 在 CPU↔GPU 间往返（`m3` 掉至 `53.3/s` / `9.60 s`）。
2. **协议未分组与单线程分词**：`directml` 的 `grouped() == false`，每帧单独传输明文 JSON；既有 `windows.rs` 未设置 `PerformancePreference::HighPerformance` 与 `GraphOptimizationLevel::Level3`，且每次推理重新分配 `i64` 输入缓冲。
3. **本次对 `directml` 的安全优化**（保持 `directml/1.15.4+ort/1.24.4`、`grouped() == false`、缓存命名空间不变）：
   - `crates/textflow-infer/src/windows.rs`：启用 `PerformancePreference::HighPerformance`、`GraphOptimizationLevel::Level3`、复用 `scratch: Vec<Vec<i64>>` + `TensorRef::from_array_view`。
   - `crates/textflow-infer/src/schedule.rs` 与 `backend.rs`：向 `Engine::Windows` 透传 `Pools::dispatch` 以并行分词。

### 2.2 纯 Rust Vulkan Compute 架构（`specialized_gpu`）

| 模块 | 职责与关键实现 |
| --- | --- |
| `crates/textflow-neural/src/lib.rs` | 新增 `SPECIALIZED_GPU_REVISION = "1"`、`Backend::SpecializedGpu`（`"specialized_gpu"`）、`grouped() == true`、`cache_namespace() == "specialized_gpu/1"`、`accepts_model` 接受 `+fp16+vk-coop` 与 `+fp32+vk-tiled` |
| `crates/textflow-language/src/config.rs` | UI 标签 `"专用 GPU · 实验"` |
| `crates/textflow-compute/src/resources/estimate/neural.rs` & `src/main.rs` | 资源估算 `Backend::SpecializedGpu => (150, 40, 24)`；补全 `--help` 后端列表 |
| `crates/textflow-infer/src/specialized/gpu/vk.rs` | 动态加载 System32 `vulkan-1.dll`；独显 + CoopMat 16×16×16 评分选卡；探测 `VK_KHR_cooperative_matrix`、`VK_EXT_subgroup_size_control`（Wave32）及 `VK_SUBGROUP_FEATURE_ARITHMETIC_BIT`；统一 7-binding DescriptorSet + 64B Push Constants；64 MiB 分块暂存上传、纯 `DEVICE_LOCAL` 权重/激活、`HOST_VISIBLE\|HOST_COHERENT\|HOST_CACHED` 回读缓冲 |
| `crates/textflow-infer/src/specialized/gpu/spirv.rs` | 纯安全 Rust 手写 SPIR-V 1.6/1.3 生成器（零 `unsafe`、零外部编译器），含 7 个 Compute Shader：`emit_gemm_coop_f16`（64×64×32 WMMA + LDS 步长防 bank 冲突 + 融合 scale/bias/GELU）、`emit_gemm_f32_tiled`（通用 Vulkan 1.1 回退）、`emit_embed_layernorm`（支持 FP32 与 UINT8 量化词表）、`emit_residual_layernorm`、`emit_flash_attn_varlen`（变长在线 Softmax，无 padding，支持 Wave32 `OpGroupNonUniformFAdd` 子组归约）、`emit_gather_cls`、`emit_pool_l2`（CLS/Mean + L2 归一化） |
| `crates/textflow-infer/src/specialized/gpu.rs` | `GpuEncoder` 复用 `Weights::parse` / `Profile` / `Norm`；INT8 权重无损转为 FP16 整数 + 尾声 FP32 逐通道 scale；分类/NER 头保持 FP32；单波次单 `VkCommandBuffer` + 单次 Fence 等待（`D>=1024` 令牌上限 `8192`，其余 `16384`）；`N % 64 != 0`（如 `chinese-ner` `D=288`）补齐至 64 倍数并在尾声裁剪 |

### 2.3 关键排障与内核调优记录

1. **SPIR-V `GLSL.std.450` `Exp2` 常量错误**：初版误写 `GLSL_EXP2 = 28`（实际 `28 = Log`、`29 = Exp2`），导致 `FlashAttention`、`GELU`、`tanh` 对负数输出 NaN。修正为 `29` 后，`bge-small-zh-v1.5` 单句余弦立即达 `0.99999989`（`max_abs = 7.919e-5`）。
2. **FP32 回退路径缓冲重叠与 Wave32 强制对齐**：将 `off_cls` / `off_qcls` 移至独立的 `m_pad * d * 10` 区间避免与 `off_ff` 重叠；对 `attn_all`/`attn_cls` 强制 `required_subgroup_size = 32` 匹配 `(32, 1, 1)` workgroup；LDS 归约读取 `v_red[0]` 后补 `OP_CONTROL_BARRIER` 消除 WAR 理论竞争。
3. **长序列注意力子组归约优化（`v1 → v2`）**：`g=1 vs g=8` 探针显示 `m3-long`（`1.18×`）、`sentiment-t2`（`1.21×`）受每 key token 的 5 步 LDS 树归约 + 屏障制约（远低于 `bge` `2.17×`、`m3` `2.55×`）。改为探测 `VkPhysicalDeviceSubgroupProperties` 后，在 Wave32 + `VK_SUBGROUP_FEATURE_ARITHMETIC_BIT` 下用单条 `OpGroupNonUniformFAdd`（修正初版误写的 `352 = FMul` 为正确操作码 **`350 = FAdd`**，并批量写入 `meta_buf`）替换内层归约屏障，长序列与注意力密集负载再提速 **+10% – +22%**。

> 附：`64×64×32` `VK_KHR_cooperative_matrix` 微基准（`[2048×1024×4096]`）在本机 RX 7900 XTX 上实测 **`62.62 TFLOPS`**（`0.274 ms`），下文 MFU 均以此实测微基准峰值为分母。

---

## 3. 12 项隔离速度基准对比

- 基准工具：`textflow-worker-bench.exe`，`threads=6`，`repeats=5`（`dml_old` 与 `v1` 为早先记录的 `repeats=3` 基线），**按文本长度升序排列**（与 `compare-cpu --order length` 一致）。
- 引擎标签：`directml/1.15.4+ort/1.24.4`、`specialized_gpu/1+fp16+vk-coop`、`specialized/3+x64-vnni-bf16+...`、`specialized_q8/3+x64-vnni-bf16+int8-token+avx512vnni`。
- 数据来源：`scratch/gpu_v2/speed_final/summary.json`、`scratch/gpu_v1/speed/*.json`。

| 负载 | `dml` 旧 (r/s) | `dml` 新 (r/s) | CPU `spec` (r/s) | CPU `q8` (r/s) | `gpu v1` (r/s) | **`gpu v2` (r/s)** | `gpu v2` tok/s | 耗时 (ms) | 启动 (ms) | **`v2` vs `dml`新** | **`v2` vs 最强CPU** | 估算 TFLOPS (MFU) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `bge` | 1,283.4 | 1,307.1 | 2,514.2 | 7,894.1 | 43,252.4 | **51,350.5** | 700,753.2 | 9.97 | 288.4 | **39.3×** | **6.50×** (q8) | 17.6 (28.2%) |
| `bge-b64` | 3,993.8 | 3,786.0 | 2,447.7 | 7,912.9 | 41,731.9 | **49,197.7** | 671,375.0 | 10.41 | 291.1 | **13.0×** | **6.22×** (q8) | 16.9 (27.0%) |
| `bge-long` | 776.9 | 744.5 | 254.5 | 841.9 | 4,897.5 | **5,746.2** | 754,996.5 | 11.14 | 284.9 | **7.7×** | **6.83×** (q8) | 19.0 (30.3%) |
| `bge-long-b64` | 1,111.7 | 1,087.5 | 265.6 | 912.6 | 4,686.0 | **5,723.1** | 751,958.4 | 11.18 | 287.2 | **5.3×** | **6.27×** (q8) | 18.9 (30.2%) |
| `bge-int8` | 468.3 | 474.3 | 7,648.2 | — | 48,334.3 | **45,655.6** | 623,038.2 | 11.21 | 211.4 | **96.3×** | **5.97×** (spec) | 15.7 (25.0%) |
| `e5` | 181.3 | 181.3 | 3,597.9 | — | 25,342.0 | **27,469.6** | 363,489.1 | 18.64 | 550.6 | **151.5×** | **7.63×** (spec) | 15.4 (24.7%) |
| `m3` | 52.6 | 53.3 | 278.6 | — | 6,158.8 | **5,827.9** | 65,460.9 | 87.85 | 1,571.2 | **109.3×** | **20.92×** (spec) | 39.5 (63.1%) |
| `m3-long` | 43.0 | 43.0 | 32.2 | — | 488.2 | **560.9** | 54,170.2 | 114.10 | 1,604.2 | **13.0×** | **17.44×** (spec) | 32.7 (52.2%) |
| `sentiment-t2` | 117.9 | 117.3 | 111.5 | — | 923.7 | **1,094.4** | 143,800.1 | 58.48 | 493.3 | **9.3×** | **9.82×** (spec) | 24.4 (39.0%) |
| `ner-t2` | 447.0 | 423.8 | 946.4 | — | 3,418.1 | **4,175.2** | 549,426.9 | 15.33 | 178.0 | **9.9×** | **4.41×** (spec) | 6.6 (10.5%) |
| `xnli-zh` | 817.9 | 808.8 | 1,032.1 | 3,261.8 | 21,645.1 | **25,128.3** | 915,515.8 | 20.38 | 582.3 | **31.1×** | **7.70×** (q8) | 38.9 (62.1%) |
| `rerank` | 170.4 | 164.8 | 2,598.5 | — | 24,094.0 | **26,558.6** | 519,056.1 | 8.17 | 478.6 | **161.1×** | **10.22×** (spec) | 22.0 (35.2%) |

> 注：估算 FLOPs 仅计入 Transformer 线性层近似 $24 \cdot L \cdot D^2 \cdot \text{tokens}$（不含注意力二次项与层归一化）；`bge-int8` 与 `m3` 相比 `v1` 的微幅差异（`48.3K`→`45.7K`、`6.16K`→`5.83K`）源于 `v1` 为未排序 `repeats=3`、`v2` 为按长度排序 `repeats=5` 且单次 GPU 执行仅约 `10 ms` / `88 ms`。`ner-t2` 隐藏维度仅 `D=288`，主要受启动/kernel 发射与小矩阵填充约束，但仍达 `549.4K tok/s`。

### `g=1` vs `g=8` 组批缩放探针（`gpu v1`，`b=16`）

| 负载 | `g=1` (ms) | `g=8` (ms) | 加速比 |
| --- | ---: | ---: | ---: |
| `bge` | 21.56 | 9.96 | 2.17× |
| `bge-long` | 18.08 | 14.08 | 1.28× |
| `m3` | 238.27 | 93.40 | 2.55× |
| `m3-long` | 156.25 | 132.75 | 1.18× |
| `sentiment-t2` | 84.65 | 69.83 | 1.21× |
| `ner-t2` | 22.45 | 19.18 | 1.17× |

---

## 4. `textflow-compute` 端到端冷启动 CSV 基准

数据来源：`scratch/gpu_v2/speed_final/compute_cold_start.json`（模型 `bge-small-zh-v1.5`，`--threads 6`，4 轮取中位数，单位：ms；含进程启动、模型加载、Vulkan 管线编译、权重上传、推理与落盘全链路）。

| 行数 | `rten` | `specialized` | `specialized_q8` | `directml` | **`specialized_gpu`** | `gpu` vs `directml` | `gpu` vs `rten` | `gpu` vs `q8` |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 32 | 322.2 | 265.2 | 253.4 | 629.2 | **406.9** | 1.55× | 0.79× | 0.62× |
| 512 | 722.1 | 516.5 | 336.3 | 1,053.9 | **436.9** | 2.41× | 1.65× | 0.77× |
| 4,096 | 3,365.1 | 2,005.1 | 871.6 | 3,947.7 | **619.5** | **6.37×** | **5.43×** | **1.41×** |

> 解释：32–512 行小批量下，CPU `specialized_q8` 启动耗时（~140 ms）短于 GPU Vulkan 管线编译与权重上传（~285 ms）；超过约 1,000 行后，GPU 高吞吐完全抵消冷启动开销并反超 CPU。

---

## 5. 13 语料 / 8 模型精度与稳定性审计（`gpu_v2`）

数据来源：`scratch/gpu_v2/quality/*.json`（`bun tools/inference-bench/compare-cpu/main.mjs --order length --batch 16 --threads 6 --backends rten,specialized_gpu --check-group 6 [--check-stability]`）。全部 **13/13** 退出码 `0`、`tokens` 与 `rten` 完全一致、全部 `grouped.changed_rows = 0`、全部 `stability`（`(b=1, t=6)` 与 `(b=16, t=1)`）`changed_rows = 0`。

| 语料 | 模型 | Tokens（=RTen） | `max_abs` vs RTen | `mean_cosine` | `min_cosine` | 核心业务指标（GPU / RTen） | `grp` 变更 | 稳定性变更 |
| --- | --- | ---: | ---: | ---: | ---: | --- | ---: | --- |
| `bge` | `bge-small-zh-v1.5` | 6,987 | `1.31e-4` | **0.99999984** | 0.99999962 | AUC `0.90404` / `0.90397`, hits@1 `81` / `81` | 0 | 0 / 0 |
| `bge-2048` | `bge-small-zh-v1.5` | 55,593 | `1.76e-4` | **0.99999984** | 0.99999940 | AUC `0.90472` / `0.90470`, hits@1 `595` / `595` | 0 | — |
| `bge-long` | `bge-small-zh-v1.5` | 8,409 | `1.10e-4` | **0.99999990** | 0.99999981 | — | 0 | — |
| `bge-int8` | `bge-small-zh-v1.5-int8` | 6,987 | `0.02383` | 0.99555 | 0.99233 | AUC `0.90308` / `0.90109`, hits@1 `81` / `81` | 0 | 0 / 0 |
| `e5` | `multilingual-e5-small` | 6,775 | `0.02092` | 0.99756 | 0.99449 | AUC `0.86354` / `0.85882`, hits@1 `81` / `80` | 0 | 0 / 0 |
| `parallel-e5` | `multilingual-e5-small` | 28,093 | `0.02171` | 0.99687 | 0.99248 | hits@1 `493` / `488`, hits@5 `509` / `507`, MRR `0.97619` / `0.96940` | 0 | — |
| `m3` | `bge-m3` | 5,751 | `0.02510` | 0.98934 | 0.97818 | AUC `0.93776` / `0.93406`, hits@1 `82` / `82` | 0 | 0 / 0 |
| `parallel-m3` | `bge-m3` | 26,045 | `0.02582` | 0.98856 | 0.98248 | hits@1 `511` / `511`, hits@5 `512` / `512`, MRR `0.99854` / `0.99870` | 0 | — |
| `sentiment-t2` | `chinese-sentiment-bert` | 8,409 | `0.88371` | — | — | `changed = 2` | 0 | 0 / 0 |
| `ner-t2` | `chinese-ner` | 8,422 | — | — | — | **F1 = `0.96386`** (`120/123`, `p=126`, `chg=4`) | 0 | 0 / 0 |
| `xnli-zh` | `minilm-xnli` | 18,654 | `0.00936` | — | — | Acc **`0.72852`** / `0.72852` (**`changed = 0`**) | 0 | 0 / 0 |
| `xnli-en` | `minilm-xnli` | 21,579 | `0.00573` | — | — | Acc **`0.80859`** / `0.80859` (**`changed = 0`**) | 0 | — |
| `rerank` | `mmarco-reranker` | 4,241 | `1.04491` | — | — | MRR **`0.90952`** / `0.90476`, `top1_changed = 3` | 0 | 0 / 0 |

---

## 6. 最终产物与质量门禁清单

### 6.1 Release 二进制产物

| 产物 | 字节数 | SHA-256 |
| --- | ---: | --- |
| `target/release/textflow-infer.exe` | 10,364,928 | `8140b13153f16023be4baba72377954efd2560fb29f738160b246a72499d3c7a` |
| `target/release/textflow-compute.exe` | 28,663,296 | `2628a45aed189454b49e3c6bd74ced5eb92ec1b15e391ed43d8b2c18b3e3129c` |
| `tools/inference-bench/worker/target/release/textflow-worker-bench.exe` | 785,920 | `709cc7c383c6194004e52cb2b7cac71d2849711d6a01530e0784c4a3a3792663` |

### 6.2 门禁验证结果

| 检查项 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` | 通过（0 警告） |
| `cargo test --locked --workspace` | 通过（0 失败，含 `spirv_pipelines_compile_on_available_vulkan_gpu`） |
| `bun run test:tools` | 通过（`native-notices` 9、`worker-bench` 16、`bun test` 63 / 3,192 expects，0 失败） |
| `bun run test:desktop`（`cargo test --locked --workspace --all-features`） | 通过（0 失败） |
| `cargo test --locked -p textflow-infer --release --test specialized -- --ignored` | 通过（4/4，含新增 `gpu_models_match_rten_on_mixed_and_overflow_frames`） |
| `cargo test --locked -p textflow-infer --release --test verified_models -- --ignored` | 通过（2/2） |
| `git diff Cargo.lock` | 无新增 GPU crate（仅保留仓库既有改动） |

---

## 7. 复现命令与边界说明

```powershell
$env:TEXTFLOW_MODEL_DIR = './models'

# 构建与门禁
cargo build --release --locked -p textflow-infer -p textflow-compute
cargo build --release --locked --manifest-path tools/inference-bench/worker/Cargo.toml
cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
bun run test:tools && bun run test:desktop
cargo test --locked -p textflow-infer --release --test specialized -- --ignored
cargo test --locked -p textflow-infer --release --test verified_models -- --ignored

# 质量审计示例
bun tools/inference-bench/compare-cpu/main.mjs `
  --worker target\release\textflow-infer.exe --model-dir $env:TEXTFLOW_MODEL_DIR `
  --model bge-small-zh-v1.5 --corpus ./samples/pairs-256.jsonl `
  --order length --batch 16 --threads 6 --backends rten,specialized_gpu `
  --check-group 6 --check-stability

# 端到端冷启动示例
.\target\release\textflow-compute.exe --input <csv> --embed bge-small-zh-v1.5 --backend specialized_gpu --threads 6 --output <out.json>
```

**边界与说明**：
- 未运行 `bun run build`（桌面端安装包/便携版打包）。
- 无 `VK_KHR_cooperative_matrix` 或无 Wave32 的 GPU 自动回退至 Vulkan 1.1 FP32 tiled 路径（`+fp32+vk-tiled`）；本机 RX 7900 XTX 上主要验证了 `+fp16+vk-coop` 路径，FP32 回退路径已通过管线编译测试但未单独跑全量 13 语料精度压测。
