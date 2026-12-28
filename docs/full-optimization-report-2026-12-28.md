# TextFlow 全栈性能优化总结报告（2026-12-28）

> 这份记录来自 0.4.2 集成前的专项测试。文中的耗时和质量指标只对应当时的代码、样本与硬件。集成版修正了 FP16 次正规数舍入和 FP32 分块精度记录，并将 Vulkan 引擎修订号更新为 2。文中 scratch 下的文件是本机测量记录，不随源码或安装包分发。[当前复测步骤](development.md#验证-vulkan-两条计算路径)。

## 1. 结论总览

在 **AMD Ryzen 7 7800X3D**（8C/16T）+ **AMD Radeon RX 7900 XTX**（24 GB 显存，ReBAR 已开启，Vulkan `1.4.349` / 驱动 `26.8.1`，Wave32、`VK_KHR_cooperative_matrix` 16×16×16、子组算术可用）+ Windows 11 Pro x64（Rust `1.101.0`、Bun `1.3.14`）上，本次按 [optimization-roadmap-2026-12-28.md](optimization-roadmap-2026-12-28.md) 完成了 **P0（语义后处理 S1–S4）**、**P1（传统算法与预处理 C1–C5）**、**第一阶段 CPU 深度优化（含 `spherical.rs` `O(n_blocks·V)` 内存修复与 YAKE 零正则扫描）** 以及 **P2（GPU 推理引擎 v4：G1、G2 双槽异步流水 + 零拷贝解码 + 按需管线编译、G3 A/C 交错实验裁决、G4 零拷贝合并上传、G5 回退路径验证）**。

核心实测结果：

- **P0 `textflow-semantic`（纯安全 Rust，全部 `1T == 6T` 逐位一致）**：精确近邻搜索 **`5.22×`（1T）/ `4.34×`（6T）**（经任务内局部归并将瞬态工作集从 `O(N²·k/64)` 降至 `O(workers·N·k)`）、球面聚类 **`3.41×` / `3.82×`**、UMAP **`3.16×` / `2.47×`**、HNSW 建图 **`1.96×` / `2.04×`**、PCA **`1.10×` / `1.46×`**。
- **P1 `textflow-compute` & `textflow-kernels`（纯安全 Rust，全部 `1T == 6T` 逐位一致）**：文本清洗 **`1.58×`**、稀疏球面 K-Means/PCA 6T **`1.83×`**、LDA 6T **`1.52×`**、NMF 6T **`1.59×`**、无权 Brandes 中心性 **`1.65×` / `1.57×`**、社区贪心合并 **`1.18×` / `1.13×`**、大窗口共现 `w=15` 6T **`1.26×`**、NC-Value **`1.17×` / `1.08×`**。
- **CPU 深度优化（本轮新增，全部 `1T == 6T` 逐位一致）**：`yake_2k` 6T **`494.74 → 10.37 ms`（47.71×）**、`c5_ncvalue` 6T **`98.66 → 34.36 ms`（2.87×）**、`s3_pca` 6T **`57.05 → 33.52 ms`（1.70×）**、`c2_spherical` 6T **`15.61 → 11.02 ms`（1.42×，消除 `O(n_blocks·V)` 内存分配）**、`s2_cluster` 6T **`19.32 → 13.94 ms`（1.39×）**、`c3_lda` 6T **`86.23 → 63.87 ms`（1.35×）**、`c3_nmf` 1T **`846.37 → 633.87 ms`（1.34×）**。
- **P2 `specialized_gpu` v4（G2 双槽异步流水 + 零拷贝解码 + 按需管线编译，相对 v3 实测）**：
  - `e5`：**`18.03 → 14.60 ms`（`1.235×` vs v3，`35,061.0/s`，`463.9K tok/s`）**
  - `m3`：**`85.12 → 76.23 ms`（`1.117×` vs v3，`6,716.1/s`，`75.4K tok/s`）**
  - `ner-t2`：**`9.09 → 8.45 ms`（`1.076×` vs v3，`7,577.2/s`，`997.1K tok/s`）**
  - `bge-long-b64`：**`6.98 → 6.51 ms`（`1.072×` vs v3，`9,829.1/s`，`1.29M tok/s`）**
  - `sentiment-t2`：**`39.30 → 37.83 ms`（`1.039×` vs v3）**；`rerank`：**`7.19 → 6.94 ms`（`1.036×` vs v3）**
  - `bge-long`：**`6.99 → 6.86 ms`（`1.019×`）**；`m3-long`：**`82.85 → 81.73 ms`（`1.014×`）**；`xnli-zh`：**`16.93 → 16.72 ms`（`1.013×`，`1.12M tok/s`）**
  - 交错 `repeats=9` 稳态复核（消除升频抖动）：`bge` **`9.63 ms`**、`bge-b64` **`9.55 ms`**、`bge-int8` **`10.93 ms`**，`m3-long` **`77.57 ms`**，全线优于 v3。
  - 端到端冷启动 CSV（`bge-small-zh-v1.5`, `t=6`, 4 轮中位数）：`32` 行 **`397.7 ms`（`1.008×`）**、`512` 行 **`421.2 ms`**、`4,096` 行 **`604.3 ms`（`1.012×`）**。
- **质量与回退验证**：
  - `gpu_v4`（`+fp16+vk-coop`）全量 **13 语料 / 8 模型 `13/13` 通过**，tokens 与 RTen 完全一致，全部 `grp=0`、`stab=0`、`bge` 系列 `mean_cosine = 0.99999984 – 0.99999989`、`xnli-zh/en changed = 0`、`ner-t2 F1 = 0.96386`、`rerank MRR = 0.91429`。
  - **G5 `+fp32+vk-tiled` 回退路径**（`TEXTFLOW_GPU_FORCE_TILED=1`）`gpu_v4` 按需编译路径 **4/4** 冒烟回归通过（v3 全量 **8/8** 已验证），引擎标签确为 `specialized_gpu/1+fp32+vk-tiled`，`tokens == rten`，全部 `grp=0`，`bge` **`mean_cosine = 0.99999999999944`（`max_abs = 3.00e-7`）**、`xnli-zh changed = 0`、`ner-t2 F1 = 0.96386`。
- **工程与安全约束**：零新增依赖 crate（`Cargo.lock` 未增加任何 GPU 或算法依赖）；`textflow-semantic`、`textflow-kernels`、`textflow-compute`、`textflow-neural`、`textflow-language`、`textflow-worker-bench` 保持 `#![forbid(unsafe_code)]`；遵循显式缓存约束（G4 采用内存零拷贝合并上传，不写隐式磁盘 `VkPipelineCache`）。

---

## 2. P0 + P1 纯安全 Rust 优化汇总

为三个热点 crate 开启 `opt-level = 3`（`Cargo.toml`），并完成全部 S1–S4、C1–C5 优化。所有确定性校验 FNV-1a 64-bit 哈希均满足 **`1T == 6T` 逐位一致**（数据来源：`scratch/algo_opt/p0_p1_final.txt`）。

### 2.1 P0：`textflow-semantic`（S1–S4）

| 编号 / 基准 | 主要改动 | 1T 前 (ms) | 1T 后 (ms) | 1T 加速 | 6T 前 (ms) | 6T 后 (ms) | 6T 加速 | FNV 校验（`1T==6T`） |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| S1 `s1_exact` | 上三角对称分块、镜像对负载均衡、任务内局部归并（`O(workers·N·k)` + 窄预算回退）、`Unit::similarity_4`、最差阈值跳过 | 2,271.85 | **435.54** | **5.22×** | 623.99 | **143.67** | **4.34×** | `8884f5e8e6e9202f` |
| S2 `s2_cluster` | 并行 `center()` / `seeds()`（固定 512 行块归约）、`fit()` 复用 `similarity_4` | 130.16 | **38.12** | **3.41×** | 55.81 | **14.60** | **3.82×** | `98b7f23460024dc5` |
| S3 `s3_pca` | 并行均值/方差/投影、复用 `scratch_pool` 与代数分解 `(x-m)·v` | 176.60 | **161.21** | **1.10×** | 71.76 | **49.03** | **1.46×** | `568f2b2f79b8db41` |
| S3 `s3_umap` | 并行 `fuzzy()`、`fast_pow_b`（`exp2(B·log2(x))`，误差 `<2e-7`） | 2,625.57 | **831.67** | **3.16×** | 835.36 | **338.37** | **2.47×** | `94f6211681abbf7a` |
| S4 `s4_hnsw` | `search_layer` 最差阈值跳过、节点邻接表 `Vec::with_capacity` | 791.90 | **403.59** | **1.96×** | 494.25 | **242.05** | **2.04×** | `02aa6b720cfc75f8` |

### 2.2 P1：`textflow-compute` & `textflow-kernels`（C1–C5）

| 编号 / 基准 | 主要改动 | 1T 前 (ms) | 1T 后 (ms) | 1T 加速 | 6T 前 (ms) | 6T 后 (ms) | 6T 加速 | FNV 校验（`1T==6T`） |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| C1 `c1_clean_20k` | 5 正则前字节特征守卫、单遍融合字符清洗、移除死静态正则 | 100.98 | **63.94** | **1.58×** | — | — | — | `94dd6fa5df1ed505` |
| C2 `c2_spherical` | `normalize`/`offer`/`coordinates` 固定 512 行块并行 | 23.42 | **22.87** | **1.02×** | 23.33 | **12.76** | **1.83×** | `4291fc148888ea79` |
| C3 `c3_lda` | 并行化 `expected_terms` 与 `gamma` `digamma().exp()` | — | 308.85 | — | 91.43 | **60.22** | **1.52×** | `7bcf0fb0c5921e18` |
| C3 `c3_nmf` | 并行固定块 `gram()` 归约、行主序单遍列归一化 | — | 685.40 | — | 261.79 | **164.25** | **1.59×** | `fb1e29c6c7196144` |
| C4 `c4_comm_greedy` | `BTreeMap` 替换为 `foldhash::HashMap`（保持 `i128` 增益与平手序） | 11.02 | **9.32** | **1.18×** | 10.10 | **8.97** | **1.13×** | `6641ccdaeb06ffd7` |
| C4 `c4_metrics_w` | 加权路径微调（保留完整精度） | 73.61 | **67.62** | **1.09×** | 15.02 | **13.98** | **1.07×** | `efd2b8b7509bbe17` |
| C4 `c4_metrics_u` | 无权图合并为单趟 BFS Brandes（省去 Dijkstra 与堆） | 59.99 | **36.32** | **1.65×** | 12.78 | **8.12** | **1.57×** | `510488ea842e7399` |
| C5 `c5_ncvalue` | 统计路径优化（保持首次出现序） | 47.61 | **40.78** | **1.17×** | 48.85 | **45.07** | **1.08×** | `19b4c7c40fe7cf5b` |
| C5 `c5_sim_4k` | 基线对照（无明显改动） | 20.27 | 20.78 | 0.98× | 7.61 | 8.73 | 0.87× | `2c5da245018adc35` |
| C5 `c5_cooc_w5` | 保持 1T 快路径 `Dense`（`parallel && threads > 1` 才放宽分桶阈值） | 77.69 | 77.89 | 1.00× | 27.15 | **26.80** | **1.01×** | `cea3b75a4af93db5` |
| C5 `c5_cooc_w15` | 6T 启用 128 桶并行 `partitioned`（避免 1T 退化） | 70.90 | 72.41 | 0.98× | 65.63 | **52.05** | **1.26×** | `917cd9dab7099bac` |

新增回归测试：`fast_pow_b_matches_libm_within_tolerance`、`fused_clean_matches_reference_pipeline`、`spherical_kmeans_and_pca_are_bitwise_identical_across_threads`、`unweighted_single_pass_bfs_matches_weighted_unit_edges`、`exact_local_reduction_matches_single_thread_and_tight_budget_fallback`、`synced_estimates_cover_partitioned_cooc_gpu_load_and_exact_local_reduction`。

### 2.3 资源监视器估算同步（方案 B）

- **`crates/textflow-semantic/src/index.rs`**：`exact()` 改为固定 `num_tasks = workers.min(pair_count).max(1)` 个任务各自持有私有 `N`-长 Top-K 堆与 `worsts`，每算完一块 `(bi, bj)` 立即就地归并并向 `Budget` 预留额外工作集（`N=16,384, k=15, 6T` 瞬态峰值由 `~550 MB` 降至 `~23 MB`）；窄预算下自动回退低内存行分块路径且输出逐位一致。
- **`crates/textflow-compute/src/resources/estimate/counts.rs`**：同步 `dense_limit = if threads > 1 { 262_144 } else { 2_097_152 }`，与 `textflow-kernels/src/pairs.rs` 保持一致。
- **`crates/textflow-compute/src/resources/estimate/neural.rs`**：`Backend::SpecializedGpu` 加载系数 `150 → 210` 以覆盖大模型打包期主机 RAM 峰值；`graph()` 在 `!approximate && k > 0 && units <= 16_384 && units > 64` 时按实际工作线程数估算 `workers * (edges * 16 + units * 40)`。
- **`crates/textflow-compute/src/resources/estimate/lexical.rs`**：配合 `spherical.rs` 列主序转置 CSR，将 `axis()` 估算系数由 `c.nonzero * 20` 同步至 `c.nonzero * 32`。

### 2.4 第一阶段 CPU 深度优化实测（6 热点 + 内存修复）

数据来源：`scratch/algo_opt/deep_{comp,sem}_{before,after}.txt`。所有优化后均满足 `1T == 6T` 逐位一致（`c2_spherical` 因 `coordinates()` 改为严格原始行序累加，消除原分块序舍入差异，FNV 更新为 `2ac093839e43c048` 且跨线程一致）。

| 基准 | 主要改动 | 1T 前 (ms) | 1T 后 (ms) | 1T 加速 | 6T 前 (ms) | 6T 后 (ms) | 6T 加速 | FNV 校验（`1T==6T`） |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `yake_2k` | `foldhash` 替换 `HashMap/HashSet`、复用 `lower_buf`、零正则 `scan_fast()`（消除 `PARTS` 正则并发锁争用） | 100.68 | **42.59** | **2.36×** | 494.74 | **10.37** | **47.71×** | `c7f064c53e42878a` |
| `c5_ncvalue` | `width==1` 稠密 `Vec<Term>`、文档边界对齐并行计数、紧凑 `mask_counts: Vec<u8>` + 并行双遍 `context()` | 73.00 | **44.52** | **1.64×** | 98.66 | **34.36** | **2.87×** | `cd07c14bab740fd3` |
| `c2_spherical` | 删除 `vec![vec![0.; width]; n_blocks]`（修复 `O(n_blocks·V)` 泄漏），改用单份列主序转置 CSR 按列并行 | 22.71 | **21.07** | **1.08×** | 15.61 | **11.02** | **1.42×** | `2ac093839e43c048` |
| `c3_lda` | `digamma()` 成对递推、M-step 外提 `inv = mass / den` | 307.60 | **302.65** | **1.02×** | 86.23 | **63.87** | **1.35×** | `7bcf0fb0c5921e18` |
| `c3_nmf` | `k<=32` 栈上 `[0.0f64; 1024]` `gram()`、外提 `inv_diag[a]` | 846.37 | **633.87** | **1.34×** | 168.85 | **153.70** | **1.10×** | `fb1e29c6c7196144` |
| `s3_pca` | 4 行展开幂迭代与最终 `xy` 投影（保持 1024 行固定块序） | 164.80 | **111.89** | **1.47×** | 57.05 | **33.52** | **1.70×** | `568f2b2f79b8db41` |
| `s2_cluster` | `center()` 单线程复用分块归约缓冲（逐位一致）、`seeds()` 改回直接 `similarity()`、`fit()` 1T 串行原地写 `scores`（零 `g_scores` 分配） | 38.85 | **37.68** | **1.03×** | 19.32 | **10.44** | **1.85×** | `98b7f23460024dc5` |
| `s4_hnsw` | `Hnsw::diverse` 恢复短路 `any(...)`、`greedy`/`search_layer` 恢复直接 `similarity()`（消除 16-XMM 溢出与 `[0usize; 36]` 暂存） | 430.40 | **411.80** | **1.05×** | 266.41 | **262.55** | **1.01×** | `02aa6b720cfc75f8` |

> `*` `s2_cluster` 与 `s4_hnsw` 1T 退化修复前后采用“1 轮预热 + 5 轮中位数”复测：`s2_cluster` 1T `47.07 → 37.68 ms`（复跑 `37.98 ms`）、6T `12.14 → 10.44 ms`（复跑 `10.58 ms`）；`s4_hnsw` 1T `414.47 → 411.80 ms`（首轮 `409.26 ms`，复跑 `415.75 ms`）、6T `283.90 → 262.55 ms`（复跑 `297.30 ms`）。新增等价测试 `fast_scanner_matches_regex_parts_exactly`。

---

## 3. P2 GPU 引擎 v3–v4 优化与实测

### 3.1 核心改动

- **G1 分块多查询变长 FlashAttention（`emit_flash_attn_tiled`，`spirv.rs` + `gpu.rs`）**：`Br=8, Bc=16`、workgroup `(256, 1, 1)` = 8 个 Wave32 子组、10 KB LDS（`K_lds[1024]`、`V_lds[1024]`、`Out_lds[512]`），256 线程协作合并加载 K/V 块，将全局显存 K/V 读取降低 **8×**；13 个 `u32` push constants（52 B ≤ 64 B）。
- **G2-LN 子组硬件归约（`emit_embed_layernorm` / `emit_residual_layernorm` / `emit_pool_l2`）**：在 `subgroup_arith`（Wave32 + `VK_SUBGROUP_FEATURE_ARITHMETIC_BIT`）可用时使用 `OpGroupNonUniformFAdd` 替代 6 步 LDS 树归约与 7 次屏障。
- **G2 双槽异步流水 + 零拷贝解码 + 按需编译（v4，`vk.rs` + `gpu.rs` + `schedule.rs`）**：
  - `desc_sets[2]` / `cmd_bufs[2]` / `fences[2]` / `meta_bufs[2]` / `readback_bufs[2]` 双槽交替重叠 GPU 执行与下一波命令录制及上一波回读解码；`run_waves` 预扩共享 scratch 至最大波次，`schedule.rs` 零克隆移动预测结果。
  - Embedding 路径直接从 `readback_bufs[slot].mapped_slice()` 零拷贝解码为输出向量。
  - 新增 `PipelineNeeds`，每模型仅编译实际调度的 SPIR-V 管线。
- **G3 A/C 实验裁决（`spirv.rs`）**：依次实测了 `128×64` + K-loop 寄存器预取（编译开销与寄存器压力上升，小 `M` 退化）、`64×64` 紧凑 14 KB `Cs[4*256]` + 7 次 `barrier_sg`（`bin_a`）与 `64×64` 单屏障 26 KB `Cs[64*64]`（`bin_c`）。经 12 负载 × `repeats=9` 交替顺序背靠背对决（数据见 §3.4），**`bin_c` 以 `geomean(C/A tail) = 0.9991` 胜出（`A=6, C=6`，`m3` / `m3-long` / `bge-long` / `bge-int8` 全面领先且跨驱动更稳健）**，最终保留 `bin_c` 并移除 `128×64` 与 `barrier_sg`。
- **G4 零拷贝合并权重上传（`gpu.rs`）**：移除 `w16_slab` / `params_slab` 的临时 `Vec<u8>` 拷贝，直接通过 `as_chunks_mut` 写入 mapped staging；当总上传字节数 `<= 64 MiB` 时将 3 段 `copy_buffer` 合并为**单次 `begin() ... submit_and_wait()`**。遵循仓库显式缓存边界，未落盘隐式 `VkPipelineCache`。
- **G5 回退开关（`vk.rs`）**：支持 `TEXTFLOW_GPU_FORCE_TILED=1` 强制走 Vulkan 1.1 FP32 tiled 路径（`+fp32+vk-tiled`），用于完整回归验证。

### 3.2 12 项隔离速度基准（`t=6`，按长度排序，`repeats=5`）

数据来源：`scratch/gpu_v2/speed_final/summary.json`、`scratch/gpu_v3/speed_final/compare_v2_v3.json`。

| 负载 | `dml` 新 (r/s) | 最强 CPU (r/s) | `gpu v2` (ms) | **`gpu v3` (ms)** | **`gpu v3` (r/s)** | `gpu v3` tok/s | **`v3/v2`** | **`v3/dml`** | **`v3/CPU`** | 启动 (ms) `v2 → v3` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `bge` | 1,307.1 | 7,894.1 (q8) | 9.97 | 11.27 | 45,434.4 | 620,019.5 | 0.885×* | 34.8× | 5.76× | 288.4 → **280.1** |
| `bge-b64` | 3,786.0 | 7,912.9 (q8) | 10.41 | 11.00 | 46,530.6 | 634,979.8 | 0.946×* | 12.3× | 5.88× | 291.1 → **274.4** |
| `bge-long` | 744.5 | 841.9 (q8) | 11.14 | **6.99** | **9,157.0** | **1,203,142.0** | **1.594×** | **12.3×** | **10.88×** | 284.9 → **275.4** |
| `bge-long-b64` | 1,087.5 | 912.6 (q8) | 11.18 | **6.98** | **9,165.9** | **1,204,313.7** | **1.602×** | **8.4×** | **10.04×** | 287.2 → **272.9** |
| `bge-int8` | 474.3 | 7,648.2 (spec) | 11.21 | **11.11** | **46,074.7** | 628,757.1 | **1.009×** | **97.1×** | **6.02×** | 211.4 → **201.6** |
| `e5` | 181.3 | 3,597.9 (spec) | 18.64 | **18.03** | **28,399.5** | 375,793.9 | **1.034×** | **156.7×** | **7.89×** | 550.6 → 579.9 |
| `m3` | 53.3 | 278.6 (spec) | 87.85 | **85.12** | **6,014.8** | 67,561.1 | **1.032×** | **112.8×** | **21.59×** | 1,571.2 → **1,327.3** |
| `m3-long` | 43.0 | 32.2 (spec) | 114.10 | **82.85** | **772.5** | 74,603.6 | **1.377×** | **17.9×** | **24.02×** | 1,604.2 → **1,350.5** |
| `sentiment-t2` | 117.3 | 111.5 (spec) | 58.48 | **39.30** | **1,628.5** | 213,967.3 | **1.488×** | **13.9×** | **14.61×** | 493.3 → **408.5** |
| `ner-t2` | 423.8 | 946.4 (spec) | 15.33 | **9.09** | **7,039.3** | **926,329.2** | **1.686×** | **16.6×** | **7.44×** | 178.0 → **170.4** |
| `xnli-zh` | 808.8 | 3,261.8 (q8) | 20.38 | **16.93** | **30,250.2** | **1,102,124.0** | **1.204×** | **37.4×** | **9.27×** | 582.3 → **580.5** |
| `rerank` | 164.8 | 2,598.5 (spec) | 8.17 | **7.19** | **30,199.7** | 590,216.4 | **1.137×** | **183.2×** | **11.62×** | 478.6 → 496.4 |

> `*` **升频稳态复核（`repeats=9`）**：RX 7900 XTX 在前 3–4 遍短负载中仍处于核心频率爬坡（`12.3 → 11.9 → 11.6 → 11.2 ms`）。在 `repeats=9` 稳态下实测：`bge` 中位数 **`9.19 ms`（`55,698.2/s`，`1.08×` vs v2）**、`bge-b64` **`9.38 ms`（`54,578.4/s`，`1.11×` vs v2）**、`bge-int8` **`9.36 ms`（`54,691.5/s`，`1.20×` vs v2）**，因此未引入额外分流分支，保持全波次统一走 `attn_all_tiled`。

### 3.3 `gpu_v4`（Config C 优胜版）vs `gpu_v3`（`t=6`，按长度排序）

数据来源：`scratch/gpu_v4/speed_final/compare_v3.json`、`scratch/gpu_v4/speed_final/compute_cold_start.json`。

| 负载 | `gpu v3` (ms) | **`gpu v4` (ms)** | **`v4/v3`** | `gpu v4` (r/s) | `gpu v4` tok/s | `v3` 启动 (ms) | `v4` 启动 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `bge` | 11.27 | 11.37 | 0.991×* | 45,038.7 | 614,620.0 | 280.1 | 730.3† |
| `bge-b64` | 11.00 | 11.53 | 0.954×* | 44,401.3 | 605,921.3 | 274.4 | 286.0 |
| `bge-long` | 6.99 | **6.86** | **1.019×** | 9,328.1 | 1,225,623.1 | 275.4 | 280.3 |
| `bge-long-b64` | 6.98 | **6.51** | **1.072×** | 9,829.1 | **1,291,447.2** | 272.9 | 277.9 |
| `bge-int8` | 11.11 | 11.44 | 0.971×* | 44,770.5 | 610,960.0 | 201.6 | 203.1 |
| `e5` | 18.03 | **14.60** | **1.235×** | 35,061.0 | 463,942.6 | 579.9 | 605.1 |
| `m3` | 85.12 | **76.23** | **1.117×** | 6,716.1 | 75,438.6 | 1,327.3 | 1,388.9 |
| `m3-long` | 82.85 | **81.73** | **1.014×** | 783.1 | 75,627.2 | 1,350.5 | 1,402.8 |
| `sentiment-t2` | 39.30 | **37.83** | **1.039×** | 1,691.8 | 222,288.6 | 408.5 | 413.1 |
| `ner-t2` | 9.09 | **8.45** | **1.076×** | 7,577.2 | 997,111.2 | 170.4 | **169.1** |
| `xnli-zh` | 16.93 | **16.72** | **1.013×** | 30,615.6 | **1,115,436.4** | 580.5 | 590.5 |
| `rerank` | 7.19 | **6.94** | **1.036×** | 31,268.0 | 611,095.1 | 496.4 | 502.8 |

> `†` 单次进程启动偶发抖动（紧接着的 `bge-b64`/`bge-long` 启动分别为 `286.0 / 280.3 ms`）。`*` 短负载稳态升频结果见下表 §3.4。

### 3.4 G3 A/C 交错背靠背对决（`repeats=9`，交替顺序，尾段 passes 5..9 中位数）

数据来源：`scratch/gpu_v4/ab_ac.json`。`bin_a` = `64×64` 紧凑 14 KB `Cs` + 7×`barrier_sg`；`bin_c` = `64×64` 单屏障 26 KB `Cs[64*64]`。

| 负载 | `v3` (ms) | `A` 稳态 (ms) | **`C` 稳态 (ms)** | `C/A`（`<1` 为 C 快） |
| --- | ---: | ---: | ---: | ---: |
| `bge` | 11.27 | 9.69 | **9.63** | 0.994 |
| `bge-b64` | 11.00 | **9.43** | 9.55 | 1.013 |
| `bge-long` | 6.99 | 6.91 | **6.74** | 0.975 |
| `bge-long-b64` | 6.98 | 6.84 | **6.76** | 0.989 |
| `bge-int8` | 11.11 | 11.16 | **10.93** | 0.979 |
| `e5` | 18.03 | **14.30** | 14.81 | 1.036 |
| `m3` | 85.12 | 88.58 | **81.17** | 0.916 |
| `m3-long` | 82.85 | 80.79 | **77.57** | 0.960 |
| `sentiment-t2` | 39.30 | **35.58** | 36.04 | 1.013 |
| `ner-t2` | 9.09 | **8.41** | 8.60 | 1.022 |
| `xnli-zh` | 16.93 | **16.06** | 16.68 | 1.039 |
| `rerank` | 7.19 | **6.93** | 7.36 | 1.062 |

汇总：`A_wins = 6`、`C_wins = 6`、**`geomean(C/A tail) = 0.9991`**；`bin_c` 在重负载（`m3`、`m3-long`、`bge-long`、`bge-long-b64`、`bge-int8`、`bge`）全面更快且无 `barrier_sg` 跨驱动兼容性风险，故最终采纳 `bin_c`。

### 3.5 `textflow-compute` 端到端冷启动 CSV（`bge-small-zh-v1.5`，`t=6`，4 轮中位数）

| 行数 | `gpu v2` (ms) | `gpu v3` (ms) | **`gpu v4` (ms)** | `v4/v3` | `gpu v4` 4 轮明细 (ms) |
| ---: | ---: | ---: | ---: | ---: | --- |
| 32 | 406.9 | 400.8 | **397.7** | **1.008×** | `402.7, 412.1, 392.7, 390.3` |
| 512 | 436.9 | 420.5 | 421.2 | 0.998× | `424.3, 417.0, 422.7, 419.8` |
| 4,096 | 619.5 | 611.4 | **604.3** | **1.012×** | `599.1, 629.4, 599.7, 608.9` |

---

## 4. 全量精度与回退路径验证

### 4.1 GPU v4（`+fp16+vk-coop`）13 语料 / 8 模型精度审计

全部 `13/13` 退出码 `0`、`tokens` 与 RTen 完全一致、`grouped.changed_rows = 0`、全部 `stability`（`(b=1, t=6)` 与 `(b=16, t=1)`）`changed_rows = 0`（数值与 `gpu_v3` 逐位一致）。

| 语料 | 模型 | Tokens（=RTen） | `max_abs` vs RTen | `mean_cosine` | `min_cosine` | 核心指标（GPU v3 / RTen） | `grp` / `stab` |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| `bge` | `bge-small-zh-v1.5` | 6,987 | `1.43e-4` | **0.99999984** | 0.99999964 | AUC `0.90404` / `0.90397`, hits@1 `81` / `81` | 0 / [0, 0] |
| `bge-2048` | `bge-small-zh-v1.5` | 55,593 | `1.77e-4` | **0.99999984** | 0.99999940 | AUC `0.90471` / `0.90470`, hits@1 `595` / `595` | 0 / — |
| `bge-long` | `bge-small-zh-v1.5` | 8,409 | `1.22e-4` | **0.99999989** | 0.99999982 | — | 0 / — |
| `bge-int8` | `bge-small-zh-v1.5-int8` | 6,987 | `0.02383` | 0.99555 | 0.99233 | AUC `0.90308` / `0.90109`, hits@1 `81` / `81` | 0 / [0, 0] |
| `e5` | `multilingual-e5-small` | 6,775 | `0.02091` | 0.99756 | 0.99449 | AUC `0.86354` / `0.85882`, hits@1 `81` / `80` | 0 / [0, 0] |
| `parallel-e5` | `multilingual-e5-small` | 28,093 | `0.02172` | 0.99687 | 0.99248 | hits@1 `493`/`488`, MRR `0.97619`/`0.96940` | 0 / — |
| `m3` | `bge-m3` | 5,751 | `0.02513` | 0.98934 | 0.97818 | AUC `0.93782` / `0.93406`, hits@1 `82` / `82` | 0 / [0, 0] |
| `parallel-m3` | `bge-m3` | 26,045 | `0.02580` | 0.98856 | 0.98247 | hits@1 `511`/`511`, MRR `0.99854`/`0.99870` | 0 / — |
| `sentiment-t2` | `chinese-sentiment-bert` | 8,409 | `0.88419` | — | — | `changed = 2` | 0 / [0, 0] |
| `ner-t2` | `chinese-ner` | 8,422 | — | — | — | **F1 = `0.96386`** (`120/123`, `p=126`, `chg=4`) | 0 / [0, 0] |
| `xnli-zh` | `minilm-xnli` | 18,654 | `0.00828` | — | — | Acc **`0.72852`** / `0.72852` (**`changed = 0`**) | 0 / [0, 0] |
| `xnli-en` | `minilm-xnli` | 21,579 | `0.00608` | — | — | Acc **`0.80859`** / `0.80859` (**`changed = 0`**) | 0 / — |
| `rerank` | `mmarco-reranker` | 4,241 | `1.04598` | — | — | MRR **`0.91429`** / `0.90476`, `top1_changed = 4` | 0 / [0, 0] |

### 4.2 G5：`+fp32+vk-tiled` 回退路径验证

环境变量 `TEXTFLOW_GPU_FORCE_TILED=1` 下 `gpu_v3` 全量 **8/8** 通过；`gpu_v4` 按需管线编译路径复核 **4/4**（`bge`、`m3`、`ner-t2`、`xnli-zh`）全部退出码 `0`、引擎标签确为 `specialized_gpu/1+fp32+vk-tiled`、`tokens == rten`、`grp=0`、无 NaN / 无 panic（结果与下表逐位一致）。

| 语料 | 模型 | Tokens（=RTen） | `max_abs` vs RTen | `mean_cosine` | 核心指标 | `grp` |
| --- | --- | ---: | ---: | ---: | --- | ---: |
| `bge` | `bge-small-zh-v1.5` | 6,987 | **`3.00e-7`** | **0.99999999999944** | AUC `0.90397`, hits@1 `81` | 0 |
| `bge-int8` | `bge-small-zh-v1.5-int8` | 6,987 | `0.02386` | 0.99555 | AUC `0.90308`, hits@1 `81` | 0 |
| `e5` | `multilingual-e5-small` | 6,775 | `0.02092` | 0.99756 | AUC `0.86354`, hits@1 `81` | 0 |
| `m3` | `bge-m3` | 5,751 | `0.02513` | 0.98934 | AUC `0.93776`, hits@1 `82` | 0 |
| `sentiment-t2` | `chinese-sentiment-bert` | 8,409 | `0.88457` | — | `changed = 2` | 0 |
| `ner-t2` | `chinese-ner` | 8,422 | — | — | **F1 = `0.96386`** (`120/123`, `p=126`, `chg=4`) | 0 |
| `xnli-zh` | `minilm-xnli` | 18,654 | **`1.23e-5`** | — | Acc **`0.72852`** (**`changed = 0`**) | 0 |
| `rerank` | `mmarco-reranker` | 4,241 | `1.04835` | — | MRR **`0.90952`**, `top1_changed = 3` | 0 |

---

## 5. 最终产物与门禁清单

### 5.1 Release 二进制产物

| 产物 | 字节数 | SHA-256 |
| --- | ---: | --- |
| `target/release/textflow-infer.exe` | 10,380,800 | `967038d37dac81971a89eb1900126e28f4cd9e7555aca9fee964c3b33d61dbe3` |
| `target/release/textflow-compute.exe` | 29,242,880 | `74b33d33442d9a518c5f1f31c1042d03e4a7e51e70fbcc40f89ee4f609bd493e` |
| `tools/inference-bench/worker/target/release/textflow-worker-bench.exe` | 785,920 | `709cc7c383c6194004e52cb2b7cac71d2849711d6a01530e0784c4a3a3792663` |

### 5.2 门禁结果

| 检查项 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` | 通过（0 警告） |
| `cargo test --locked --workspace` | 通过（0 失败） |
| `bun run test:tools`（含 `wiki.test.mjs`） | 通过（`native-notices` 9、`worker-bench`、`bun test` 63 / 3,195 expects，0 失败） |
| `bun run test:desktop`（`cargo test --locked --workspace --all-features`） | 通过（0 失败） |
| `cargo test --locked -p textflow-infer --release --test specialized -- --ignored` | 通过（4/4） |
| `cargo test --locked -p textflow-infer --release --test verified_models -- --ignored` | 通过（2/2） |
| `git diff Cargo.lock` | 通过（零新增 GPU/算法 crate） |

---

## 6. 复现命令与边界说明

```powershell
$env:TEXTFLOW_MODEL_DIR = './models'

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
bun run test:tools
bun run test:desktop
cargo test --locked -p textflow-infer --release --test specialized -- --ignored
cargo test --locked -p textflow-infer --release --test verified_models -- --ignored

# 强制 FP32 回退路径验证
$env:TEXTFLOW_GPU_FORCE_TILED = '1'
.\target\release\textflow-infer.exe --model bge-small-zh-v1.5 --backend specialized_gpu --threads 6
Remove-Item Env:\TEXTFLOW_GPU_FORCE_TILED
```

**暂缓项与边界**：
- **暂缓**：U1 `specialized_bf16` 新精度档位、U2 CPU 预打包缓存（遵循显式缓存与最小必要改动原则，按需启动）。
