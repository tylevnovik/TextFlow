# TextFlow 纯 Rust CPU 推理引擎优化报告（2026-12-28）

> 这份记录来自 0.4.2 集成前的专项测试。文中的耗时和质量指标只对应当时的代码、样本与硬件。集成版修正了 FP16 次正规数舍入和 FP32 分块精度记录，并将 Vulkan 引擎修订号更新为 2。文中 scratch 下的文件是本机测量记录，不随源码或安装包分发。[当前复测步骤](development.md#验证-vulkan-两条计算路径)。

## 1. 结论总览

在 **AMD Ryzen 7 7800X3D**（8C/16T，96 MB L3 V-Cache，支持 `avx512f/bw/vl/vnni/bf16`）与 Windows 11 Pro x64（Rust `1.101.0`、Bun `1.3.14`）环境下，本次对 `textflow-infer` 与 `textflow-neural` 的 AVX-512 算子、寄存器零溢出微内核、融合层与调度器完成了第三版（`SPECIALIZED_REVISION = "3"`）升级。

严格隔离的 **11 组基准负载**对比 Codex 基线（`worker-ship3.exe`，`sha256=d687adab7fb6...`）全部取得正向提升：

- **相对 Codex 基线（NEW/OLD）**：**1.046× – 1.408×**
- **相对 RTen 基线（NEW/RTen）**：最高 **8.681×**（`bge-small-zh-v1.5` `t=16` `specialized_q8`，**11,756.3 texts/s** / **160,432.6 tok/s**）
- **长序列 16T 最高吞吐提升**：`bge-long-16t` `specialized_q8` 从 `878.5/s` 升至 **`1,236.6/s`（1.408× vs OLD，5.834× vs RTen，162,475.6 tok/s）**
- **实测 MFU（基于本机实测原始峰值）**：FP32 最高 **81.4%**（`bge-16t`），INT8 最高 **68.0%**（`bge-long-16t`）
- **Compute 端到端冷启动（`bge-small-zh-v1.5`，4,096 行）**：`specialized_q8` 中位数 **`917.7 ms`**（`rten` `3,398.2 ms`、`rten_parallel` `2,692.9 ms`、`specialized` `2,009.2 ms`）
- **兼容性与安全边界**：保留协议 2、`rten` / `rten_parallel` 逐位一致、跨架构回退（非 x86 / AVX2 / ARM64）、`textflow-neural` `#![forbid(unsafe_code)]`、调用模块 `#![deny(unsafe_code)]` 及零外部运行时依赖。

---

## 2. 硬件峰值基准（Ryzen 7 7800X3D，Rust 1.101.0）

| 算子类别 | 1T 峰值 | 6T 峰值 | 16T 峰值 |
| --- | ---: | ---: | ---: |
| INT8 VNNI (`vpdpbusd`) | 546 GOPS | 2,929 GOPS | 4,435 GOPS |
| BF16 (`vdpbf16ps`) | 294 GFLOPS | 1,703 GFLOPS | 2,357 GFLOPS |
| FP32 AVX-512 FMA | 143 GFLOPS | 704 GFLOPS | 930 GFLOPS |

微内核与基础原语实测亮点：

- 纯指针步进 `6×64` VNNI 微内核单核吞吐达到 **612–624 GOPS/core**
- AVX-512 `_mm512_cvtusepi32_epi8` 量化（`64×2048`）耗时 **11.2 µs**（对比旧实现 `280 µs` 提速 **25×**）
- AVX-512 `gelu512_ps`（`rcp14` + 1 次 NR，`64×2048`）耗时 **50.8 µs**，`max_err = 4.77e-7`

---

## 3. 核心架构与文件改动

### 3.1 契约与编译配置

| 文件 | 改动摘要 |
| --- | --- |
| `Cargo.toml` | 新增 `[profile.release.package.textflow-infer] opt-level = 3` |
| `crates/textflow-neural/src/lib.rs` | `SPECIALIZED_REVISION = "3"`；`cpu_class()` 增加 `"x64-vnni-bf16"`；`Backend::accepts_model()` 接受 `"+fp32+avx512f"` |
| `tools/inference-bench/worker/src/tests/grouped.rs` | 同步修订号拒绝测试并新增 `+fp32+avx512f` 接受测试 |

### 3.2 `textflow-infer` 算子、融合与调度

| 文件 | 改动摘要 |
| --- | --- |
| `crates/textflow-infer/src/specialized/simd_avx512.rs`（新增） | `Align64`、`AlignedI8`、`AlignedF32`；特征探测 `avx512_base_supported()` / `avx512_bf16_supported()`；`exp512_ps`、`gelu512_ps`；量化与融合算子 `quantize_row_avx512`、`quantize_rows_avx512`、`quantize_weight_row_avx512`、`residual_layernorm_row_avx512`、`embedding_layernorm_row_avx512`、`gelu_quantize_rows_avx512`（L1 栈缓冲 `[0.0f32; 4096]`）、`gelu_slice_avx512`；提供安全分发包装器以保持调用方 `#![deny(unsafe_code)]` |
| `crates/textflow-infer/src/specialized/linear/vnni.rs` | 64B 对齐 `AlignedI8`；1× 显式指针步进 K 循环 + 预取；`m <= 2` 启用 `V=8` 宽瓦片；按值内联尾声（去除 GELU 与运行时分支）。汇编验证：`panel_rows<4>` 内层循环 **45 行，`stack_mem_ops = 0`**，24 个 ZMM 累加器全部驻留寄存器 |
| `crates/textflow-infer/src/specialized/linear/avx512_f32.rs`（新增） | 64B 对齐 `AlignedF32`；`6×64` / `2×128` / `6×32` FP32 GEMM；编译期 `const FUSE_GELU: bool`。汇编验证：`<4, false>`（46 行）与 `<4, true>`（45 行）均为 **`stack_mem_ops = 0`** |
| `crates/textflow-infer/src/specialized/linear.rs`（及 `linear/tests.rs`） | 可复用 `QuantBuf`；新增 `Kernel::Avx512F32`（`"avx512f"`）；新增 `run_into_with_scratch`、`run_prequantized`、`run_ffn_up_gelu`（VNNI 走 `try_gelu_quantize_rows`，AVX-512 FP32 走 `run_into_gelu`）、`input_width()` / `output_width()`；仅测试使用的 `Linear::run` / `Linear::run_into` 标注 `#[cfg(test)]` |
| `crates/textflow-infer/src/specialized/attention_avx512.rs`（新增）与 `attention.rs` | `attn_bf16_head`（`6×32` BF16 FlashAttention，`vdpbf16ps`，`head != 36` 以保证 `chinese-ner` 走 FP32 保真）；`attn_fp32_head`（`6×16` AVX-512 FMA）；`attn_cls_avx512`（`cls.is_some() \|\| n < 16` 4-key 展开直算）；持久化 `AttnScratch`；通过 `HEAD_SCRATCH` 并行 `(span, head)` 分发 |
| `crates/textflow-infer/src/specialized/block.rs` 与 `specialized.rs` | 单调增长 `Scratch`；融合 Embedding+LayerNorm+Quant、`norm1`/`norm2` 残差+LayerNorm+Quant、FFN up+L1 GELU+Quant；`Encoder::run_indices`；`Head::run` 透传 `parallel`；层打包上限 `clamp(1, if width >= 1024 { 4 } else { 8 })` |
| `crates/textflow-infer/src/schedule.rs` | `specialized` / `specialized_q8` 取消 `MAX_GROUP_BATCHES = 8` 上限（lanes = `threads`）；`with_scratch` 采用 `SCRATCH.try_borrow_mut()` + `SCRATCH_OVERFLOW: Mutex<Vec<Scratch>>` 免疫 Rayon 工作窃取重入；`lpt_buckets` 在 `avg_len >= 96` 时保持 1 doc/bucket（`intra_parallel = count * 2 <= threads`），`avg_len < 96` 时约束 `bucket_count = (rounds * num_buckets).min(count)` 消除尾桶空转；`parallel_graph` 改为复用 `pools.dispatch` |
| `crates/textflow-infer/src/encode.rs`、`decode.rs`、`backend.rs`、`main.rs` | 非 NER 任务省略 `offsets`/`special` 的轻量 `Encoded`；保守白名单 `FastWordPiece`（65536 BMP 查找表 + ASCII WordPiece 映射，排除 `[`/`]`/控制符/emoji/未验证标点，其余回退 `tokenizers::Tokenizer`）；`!truncated` 跳过 `truncate_encodings`；`main.rs::serve()` 复用 `reply_buf` |

---

## 4. 关键排障记录

1. **VNNI 内核 2.00× 性能回退（ZMM 栈溢出）**：最初将 GELU、运行时分支（`if track`）与 `&acc[u]` 传入 VNNI 瓦片后，LLVM 将常量提升至 `zmm13..zmm15`，导致 24 个累加器每轮 K 迭代全部溢出到栈（48 × 64B store/iter，内层栈访存达 92 次）。剥离 GELU/分支/`&acc[u]` 并改为 L1 栈缓冲 `gelu_quantize_rows_avx512` 后，内层循环 `stack_mem_ops` 降至 **0**。
2. **`chinese-ner`（`H=36, HP=48, V_BLOCKS=3`）堆损坏（`0xc0000374`）**：`attention_avx512.rs` 中 Q/K BF16 打包的奇数尾块 `j=2` 使用 512-bit 存储越界 32 字节；修复为从 `_mm512_cvtneps_pbh` 执行 `_mm256_storeu_si256`。
3. **`ner-t2` F1 下降（`0.91566` → `0.92369`）**：BF16 注意力在 `chinese-ner`（`head == 36`）下 F1 降至 `0.91566`（`matched=114`）。将 `head == 36` 切回 FP32 AVX-512 注意力后，F1 恢复至 **`0.92369`**（`matched=115`，与 Codex `0.928` 相差 `0.0043`；作为对照，RTen 自身在 `batch=1` 下的变化已导致 `f1=0.93227`、`changed_rows=19`），且吞吐达到 `924.2/s`（1.242× vs Codex）。
4. **Rayon 工作窃取重入导致 `RefCell already borrowed` panic**：`ner-t2` 压测第 2 轮在 `schedule.rs` 触发跨 `Head::run` 的 `RefCell` 借用冲突。通过 `with_scratch`（`try_borrow_mut` + `SCRATCH_OVERFLOW` mutex 溢出池）并向 `Head::run` 透传 `parallel` 彻底消除；随后通过 `ner-t2` 3×5 基准及 `t=16` 10 次重复压测验证（**`1,318.2/s`，中位数 `48.55 ms`，10/10 通过**）。

---

## 5. 11 负载隔离速度对比（NEW vs Codex `worker-ship3.exe`）

数据来源：

- `scratch/speed_v3_final/summary.json`（10 组）
- `...\speed_v3_final\old_ner-t2.json` 与 `...\speed_v3_final\new_ner-t2.json`（`ner-t2` 单独测得）
- 基准配置：`batch=16`、`repeats=5`、`order=length`；OLD `worker_sha256=d687adab7fb6...`，NEW 10 组 `worker_sha256=50513cf0354d...`，`new_ner-t2.json` `worker_sha256=d478a63ece54...`

| 负载 | 模型 | 线程 | 文本/Token | 后端 | OLD (texts/s) | NEW (texts/s) | NEW tok/s | NEW/OLD | NEW/RTen | NEW 启动 (ms) | Group | 实测 MFU |
| --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `bge` | `bge-small-zh-v1.5` | 6 | 512 / 6,987 | `rten` | 1,292.7 | 1,304.0 | 17,794.8 | 1.009× | 1.000× | 154.8 | 1 | — |
| `bge` | `bge-small-zh-v1.5` | 6 | 512 / 6,987 | `specialized` | 2,368.8 | **2,477.4** | 33,807.9 | **1.046×** | **1.900×** | 145.0 | 6 | 74.1% |
| `bge` | `bge-small-zh-v1.5` | 6 | 512 / 6,987 | `specialized_q8` | 6,740.1 | **7,571.4** | 103,322.5 | **1.123×** | **5.806×** | 139.3 | 6 | 56.6% |
| `bge-16t` | `bge-small-zh-v1.5` | 16 | 512 / 6,987 | `rten` | 1,302.2 | 1,354.2 | 18,480.2 | 1.040× | 1.000× | 155.3 | 1 | — |
| `bge-16t` | `bge-small-zh-v1.5` | 16 | 512 / 6,987 | `specialized` | 3,387.6 | **3,634.9** | 49,603.8 | **1.073×** | **2.684×** | 145.9 | 8 | **81.4%** |
| `bge-16t` | `bge-small-zh-v1.5` | 16 | 512 / 6,987 | `specialized_q8` | 9,389.9 | **11,756.3** | 160,432.6 | **1.252×** | **8.681×** | 149.5 | 8 | 65.9% |
| `bge-long` | `bge-small-zh-v1.5` | 6 | 64 / 8,409 | `rten` | 160.8 | 163.9 | 21,532.1 | 1.019× | 1.000× | 153.9 | 1 | — |
| `bge-long` | `bge-small-zh-v1.5` | 6 | 64 / 8,409 | `specialized` | 240.6 | **262.4** | 34,482.0 | **1.091×** | **1.601×** | 145.6 | 6 | 76.9% |
| `bge-long` | `bge-small-zh-v1.5` | 6 | 64 / 8,409 | `specialized_q8` | 660.3 | **837.7** | 110,060.0 | **1.269×** | **5.111×** | 142.2 | 6 | 61.4% |
| `bge-long-16t` | `bge-small-zh-v1.5` | 16 | 64 / 8,409 | `rten` | 203.0 | 212.0 | 27,850.8 | 1.044× | 1.000× | 154.7 | 1 | — |
| `bge-long-16t` | `bge-small-zh-v1.5` | 16 | 64 / 8,409 | `specialized` | 345.5 | **363.4** | 47,747.9 | **1.052×** | **1.714×** | 148.1 | 8 | 79.9% |
| `bge-long-16t` | `bge-small-zh-v1.5` | 16 | 64 / 8,409 | `specialized_q8` | 878.5 | **1,236.6** | 162,475.6 | **1.408×** | **5.834×** | 139.7 | 8 | **68.0%** |
| `bge-int8` | `bge-small-zh-v1.5-int8` | 6 | 512 / 6,987 | `rten` | 1,970.5 | 2,053.4 | 28,021.4 | 1.042× | 1.000× | 89.6 | 1 | — |
| `bge-int8` | `bge-small-zh-v1.5-int8` | 6 | 512 / 6,987 | `specialized` | 6,743.3 | **7,534.4** | 102,817.4 | **1.117×** | **3.669×** | 75.2 | 6 | 56.3% |
| `e5` | `multilingual-e5-small` | 6 | 512 / 6,775 | `rten` | 920.9 | 916.1 | 12,121.9 | 0.995× | 1.000× | 643.0 | 1 | — |
| `e5` | `multilingual-e5-small` | 6 | 512 / 6,775 | `specialized` | 3,290.9 | **3,625.0** | 47,967.2 | **1.102×** | **3.957×** | 545.0 | 6 | 55.0% |
| `ner-t2` | `chinese-ner` | 6 | 64 / 8,422 | `rten` | 389.8 | 420.8 | 55,368.1 | 1.080× | 1.000× | 80.4 | 1 | — |
| `ner-t2` | `chinese-ner` | 6 | 64 / 8,422 | `specialized` | 744.4 | **924.2** | 121,614.7 | **1.242×** | **2.196×** | 66.9 | 6 | — |
| `sentiment-t2` | `chinese-sentiment-bert` | 6 | 64 / 8,409 | `rten` | 56.4 | 56.9 | 7,474.8 | 1.008× | 1.000× | 170.7 | 1 | — |
| `sentiment-t2` | `chinese-sentiment-bert` | 6 | 64 / 8,409 | `specialized` | 100.6 | **112.2** | 14,747.3 | **1.116×** | **1.973×** | 174.2 | 6 | 64.4% |
| `xnli-zh` | `minilm-xnli` | 6 | 512 / 18,654 | `rten` | 562.1 | 553.1 | 20,152.2 | 0.984× | 1.000× | 811.3 | 1 | — |
| `xnli-zh` | `minilm-xnli` | 6 | 512 / 18,654 | `specialized` | 970.3 | **1,024.7** | 37,335.1 | **1.056×** | **1.853×** | 496.7 | 6 | 74.8% |
| `xnli-zh` | `minilm-xnli` | 6 | 512 / 18,654 | `specialized_q8` | 2,814.2 | **3,106.2** | 113,169.3 | **1.104×** | **5.616×** | 491.2 | 6 | 56.7% |
| `rerank` | `mmarco-reranker` | 6 | 217 / 4,241 | `rten` | 710.4 | 705.2 | 13,783.2 | 0.993× | 1.000× | 581.5 | 1 | — |
| `rerank` | `mmarco-reranker` | 6 | 217 / 4,241 | `specialized` | 2,371.7 | **2,586.4** | 50,547.7 | **1.091×** | **3.667×** | 460.0 | 6 | 54.3% |
| `m3` | `bge-m3` | 6 | 512 / 5,751 | `rten` | 144.5 | 143.3 | 1,609.8 | 0.992× | 1.000× | 1,088.9 | 1 | — |
| `m3` | `bge-m3` | 6 | 512 / 5,751 | `specialized` | 359.7 | **380.1** | 4,269.2 | **1.057×** | **2.652×** | 640.5 | 6 | 67.2% |

补充压测（`ner_t16_stress.json`）：`chinese-ner` `t=16, b=16, g=8, repeats=10, texts=64, tokens=8,940` 通过，中位数 **`48.55 ms`**，**`1,318.2 texts/s`（`184,134.9 tok/s`）**，启动 `65.5 ms`。

> 注：表中 `specialized` 在 FP32 源模型（`bge`、`bge-long`、`xnli-zh`）上报告为 `specialized/3+x64-vnni-bf16+fp32+avx512f`，在 INT8 源模型（`bge-int8`、`e5`、`ner-t2`、`sentiment-t2`、`rerank`、`m3`）及 `specialized_q8` 上报告为 `.../3+x64-vnni-bf16+int8-token+avx512vnni`。

---

## 6. `textflow-compute` 端到端冷启动 CSV 基准

数据来源：`...\speed_v3_final\compute_cold_start.json`（`bge-small-zh-v1.5`，`t=6`，`b=16`，4 轮中位数，单位：ms）。

| 行数 | `rten` | `rten_parallel` | `specialized` | `specialized_q8` | `q8` vs `rten` |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 32 | 315.6 | 321.2 | 264.7 | **242.6** | 1.301× |
| 512 | 727.5 | 645.4 | 501.2 | **334.6** | 2.174× |
| 4,096 | 3,398.2 | 2,692.9 | 2,009.2 | **917.7** | **3.703×** |

---

## 7. 质量与稳定性审计（15 份 JSON，8 模型全覆盖）

数据来源：`scratch/quality_v3/*.json`（所有报告中各后端 Token 总数 100% 一致；所有 `rten_parallel` 均 `max_abs_vs_rten=0`、`grp_chg=0`；所有 `specialized` / `specialized_q8` 均 **`grp_chg=0`**，且在包含稳定性测试的报告中均为 **`stab=[(1,6,0), (16,1,0)]`**）。

| 报告文件 | 模型 | 样本 (rec/inp) | Token | 后端 | `max_abs_vs_rten` | 核心指标（对比 RTen 基线） | `grp_chg` | `stab` (`b1t6 / b16t1`) |
| --- | --- | --- | ---: | --- | ---: | --- | ---: | --- |
| `bge.json` | `bge-small-zh-v1.5` | 256 / 512 | 6,987 | `specialized` | `2.70e-7` | `cos=1.00000`, `auc=0.90397` (=RTen), `hits@1=81` | 0 | `0 / 0` |
| `bge.json` | `bge-small-zh-v1.5` | 256 / 512 | 6,987 | `specialized_q8` | `0.01263` | `cos=0.99832` (`min=0.99710`), `auc=0.90171`, `hits@1=81` | 0 | `0 / 0` |
| `bge-2048.json` | `bge-small-zh-v1.5` | 2,048 / 4,096 | 55,593 | `specialized` | `3.90e-7` | `cos=1.00000`, `auc=0.90470` (=RTen), `hits@1=595` | 0 | — |
| `bge-2048.json` | `bge-small-zh-v1.5` | 2,048 / 4,096 | 55,593 | `specialized_q8` | `0.01868` | `cos=0.99832` (`min=0.99603`), `auc=0.90418`, `hits@1=596` (RTen 595) | 0 | — |
| `bge-long.json` | `bge-small-zh-v1.5` | 64 / 64 | 8,409 | `specialized` | `2.50e-7` | `cos=1.00000` (`min=1.00000`) | 0 | — |
| `bge-long.json` | `bge-small-zh-v1.5` | 64 / 64 | 8,409 | `specialized_q8` | `0.01088` | `cos=0.99867` (`min=0.99815`) | 0 | — |
| `bge-int8.json` | `bge-small-zh-v1.5-int8` | 256 / 512 | 6,987 | `specialized` | `0.02276` | `cos=0.99444`, `auc=0.90301` (RTen `0.90109`), `hits@1=81` | 0 | `0 / 0` |
| `e5.json` | `multilingual-e5-small` | 256 / 512 | 6,775 | `specialized` | `0.01964` | `cos=0.99740`, `auc=0.86306` (RTen `0.85882`), `hits@1=81` (RTen 80) | 0 | `0 / 0` |
| `parallel-e5.json` | `multilingual-e5-small` | 512 / 1,024 | 28,093 | `specialized` | `0.02316` | `cos=0.99668`, `hits@1=493` (RTen 488), `hits@5=508` (RTen 507), `mrr=0.97622` (RTen `0.96940`) | 0 | — |
| `m3.json` | `bge-m3` | 256 / 512 | 5,751 | `specialized` | `0.02898` | `cos=0.98707` (`min=0.96296`), `auc=0.93502` (RTen `0.93406`), `hits@1=81` (RTen 82) | 0 | `0 / 0` |
| `parallel-m3.json` | `bge-m3` | 512 / 1,024 | 26,045 | `specialized` | `0.02962` | `cos=0.98640` (`min=0.97262`), `hits@1=511`, `hits@5=512`, `mrr=0.99870` (=RTen) | 0 | — |
| `xnli-zh.json` | `minilm-xnli` | 512 / 512 | 18,654 | `specialized` | `1.21e-5` | `acc=0.72852` (=RTen), `changed=0` | 0 | `0 / 0` |
| `xnli-zh.json` | `minilm-xnli` | 512 / 512 | 18,654 | `specialized_q8` | `0.90965` | `acc=0.73438` (RTen `0.72852`, **+0.59%**), `changed=12` | 0 | `0 / 0` |
| `xnli-en.json` | `minilm-xnli` | 512 / 512 | 21,579 | `specialized` | `4.86e-6` | `acc=0.80859` (=RTen), `changed=0` | 0 | — |
| `xnli-en.json` | `minilm-xnli` | 512 / 512 | 21,579 | `specialized_q8` | `0.24274` | `acc=0.80664` (RTen `0.80859`), `changed=1` | 0 | — |
| `sentiment-t2.json` | `chinese-sentiment-bert` | 64 / 64 | 8,409 | `specialized` | `0.87171` | `changed=1` | 0 | `0 / 0` |
| `rerank.json` | `mmarco-reranker` | 217 / 217 | 4,241 | `specialized` | `1.12545` | `mrr=0.91429` (RTen `0.90476`), `top1_changed=4` | 0 | `0 / 0` |
| `ner-t2.json` | `chinese-ner` (修复前 BF16 attn) | 64 / 64 | 8,422 | `specialized` | — | `pred=126, exp=123, match=114, chg=6, f1=0.91566` | 0 | `0 / 0` |
| `ner-t2-fp32attn.json` | `chinese-ner` (切回 FP32 attn) | 64 / 64 | 8,422 | `specialized` | — | `pred=126, exp=123, match=115, chg=6, f1=0.92369` | 0 | `0 / 0` |
| `ner-t2-final.json` | `chinese-ner` (含 `with_scratch`) | 64 / 64 | 8,422 | `specialized` | — | `pred=126, exp=123, match=115, chg=6, f1=0.92369` (`max_matched_score_delta=0.08606`) | 0 | `0 / 0` |

> **NER 稳定性对照**：`ner-t2-final.json` 中 `rten` / `rten_parallel` 在 `batch=1, threads=6` 时相对自身 `batch=16` 产生 `changed_rows=19`、`spans.f1=0.93227`（`128/123, matched=117, changed=8`）；`specialized` 在 `b1t6` 与 `b16t1` 下均为 `changed_rows=0`（确定性更强）。

---

## 8. 二进制指纹与验证清单

### 8.1 最终零警告 Release 产物（已核验大小与 SHA-256）

| 产物 | 字节数 | SHA-256 |
| --- | ---: | --- |
| `target/release/textflow-infer.exe` | 9,952,768 | `034B47D153AC5CA42635CCC43D012CE27831414815E86A10C8AD2B988DE53C92` |
| `target/release/textflow-compute.exe` | 28,676,096 | `F6E87E49E6C41E55702748D9B25205999A25CDEA3FD62E7753615C2F37739C96` |
| `tools/inference-bench/worker/target/release/textflow-worker-bench.exe` | 784,896 | （已随 `SPECIALIZED_REVISION = "3"` 重建） |

### 8.2 基准运行指纹透明度说明

上述速度与质量 JSON 对应的基准运行 worker 指纹如下：

- 旧基线 `worker-ship3.exe`：`d687adab7fb661fa67abbd379ff61ad4e3366ff241d517ba9c322595016fd253`
- 第一批质量报告（除 `ner-t2-fp32attn`/`ner-t2-final` 外）：`4b554505de9a...`
- 10 组速度汇总及 `ner-t2-fp32attn.json`：`50513cf0354d4d938c6b21f67c72ffabd4804fe8b7f4ae68c328b6128d3a38d2`
- `ner-t2-final.json`、`new_ner-t2.json`、`ner_t16_stress.json`：`d478a63ece547c63ea46f5d73418aec5581df32dec12e8e2493dd3de10e739db`

从 `d478a63ece54...` 到最终零警告产物 `034B47D153AC...` 之间，仅做了 `cargo fmt`、24 条 Clippy 风格项修复以及为 `Linear::run` / `Linear::run_into` 添加 `#[cfg(test)]` 属性，未变更任何计算内核逻辑；随后已重新通过全套 lint、测试与 8 模型集成测试。

### 8.3 自动化验证结果

- `cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`：**0 警告、0 错误**
- `bun run test:tools`：`textflow-native-notices` **9 passed**、`textflow-worker-bench` **15 passed**
- `bun run test:desktop`：**814 passed, 0 failed, 28 ignored**
- 8 模型 ignored 集成测试（`TEXTFLOW_MODEL_DIR=./models`）：
  - `specialized.rs`：**3/3 passed**（19.70s）
  - `verified_models.rs`：**2/2 passed**（11.81s）

---

## 9. 复现命令与未覆盖范围

```powershell
# 1. 格式、静态检查与全量测试
cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
bun run test:tools && bun run test:desktop

# 2. 8 模型集成测试
$env:TEXTFLOW_MODEL_DIR = "./models"
cargo test -p textflow-infer --release --test specialized -- --ignored
cargo test -p textflow-infer --release --test verified_models -- --ignored

# 3. 最终 Release 构建
cargo build --release --locked -p textflow-infer -p textflow-compute
```

**范围说明 / 注意事项**：

- 未执行 `bun run build`（Windows 便携包 / 安装包及独立 compute 包打包不在本次范围）
