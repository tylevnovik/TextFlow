# TextFlow 后续性能优化路线图（2026-12-28）

> 这份记录来自 0.4.2 集成前的专项测试。文中的耗时和质量指标只对应当时的代码、样本与硬件。复测命令已更新为现行 Rust 工具的用法。集成版修正了 FP16 次正规数舍入和 FP32 分块精度记录，并将 Vulkan 引擎修订号更新为 2。文中 scratch 下的文件是本机测量记录，不随源码或安装包分发。[当前复测步骤](development.md#验证-vulkan-两条计算路径)。

> 本文档沉淀 TextFlow 在完成纯 Rust CPU 推理与 Vulkan Compute GPU 推理一期优化后的全部剩余优化项、源码定位、预期收益与验收标准，供后续按优先级逐项推进。

---

## 1. 既有基线与刚性约束

### 1.1 已完成基线索引

- **CPU 推理（已完成，`SPECIALIZED_REVISION = "3"`）**：见 [cpu-inference-optimization-2026-12-28.md](cpu-inference-optimization-2026-12-28.md)。Ryzen 7 7800X3D 上 FP32 达 **81.4% MFU**、INT8 达 **68.0% MFU**，11 组负载较 Codex 基线提升 **1.046× – 1.408×**，`bge-16t` `specialized_q8` 达 **11,756.3 texts/s**；同精度下纯 Rust AVX-512 仅余约 **10%–15%** 极限微调空间。
- **GPU 推理一期（已完成，`SPECIALIZED_GPU_REVISION = "1"`）**：见 [gpu-inference-optimization-2026-12-28.md](gpu-inference-optimization-2026-12-28.md)。Radeon RX 7900 XTX 上 12 组负载较优化后 `directml` 提升 **5.3× – 161.1×**、较最强 6T CPU 提升 **4.41× – 20.92×**；`bge` **51,350.5 texts/s**（`9.97 ms`）、`xnli-zh` **915,515.8 tok/s**（62.1% MFU）、`m3` **5,827.9 texts/s**（63.1% MFU）、`textflow-compute` 4,096 行冷启动 **`619.5 ms`**。

### 1.2 刚性工程约束（所有后续优化必须遵守）

- **安全边界**：`textflow-neural`、`textflow-language`、`textflow-worker-bench`、`textflow-semantic`、`textflow-kernels` 均开启 `#![forbid(unsafe_code)]`，不得破坏。
- **依赖边界**：零新增 Cargo crate（守住 `Cargo.lock` 与 `textflow-native-notices` 许可核验）；`textflow-semantic` 严禁引入模型、文件系统、网络、桌面或推理运行时依赖。
- **确定性边界**：`textflow-kernels` 与 `textflow-semantic` 必须保持跨线程数逐位一致（固定浮点归约顺序、原始文档序 / 首次出现序平手决胜）。

---

## 2. 全局优先级与收益总览

> 最新执行汇总见 [full-optimization-report-2026-12-28.md](full-optimization-report-2026-12-28.md) 与 [algorithm-optimization-report-2026-12-30.md](algorithm-optimization-report-2026-12-30.md)（四批全量审查修复、跨硬件与核心 I/O 优化）。

| 优先级 | 编号 | 优化项 | 所属 crate / 文件 | 预期提速 | 风险 | 是否改语义/契约 | 状态 / 实测结果 |
| --- | --- | --- | --- | ---: | --- | --- | --- |
| **P0** | S1 | 精确近邻搜索分块微内核 | `textflow-semantic`（`index.rs`、`matrix.rs`） | 5×–15× | 低 | 否（固定归约序） | ✅ 已完成（1T **4.32×** / 6T **4.08×**，逐位一致） |
| **P0** | S2 | 语义球面聚类向量化与并行初始化 | `textflow-semantic`（`cluster.rs`） | 5×–10× | 低 | 否 | ✅ 已完成（1T **3.41×** / 6T **3.82×**，逐位一致） |
| **P0** | S3 | 语义 PCA 与 UMAP 向量化/去重分配 | `textflow-semantic`（`project.rs`） | 3×–8× | 中 | 否 / `powf` 误差 `<2e-7` | ✅ 已完成（PCA 6T **1.46×**；UMAP 1T **3.16×** / 6T **2.47×**） |
| **P0** | S4 | HNSW 建图与裁剪去冗余 | `textflow-semantic`（`index.rs`） | 2×–4× | 低 | 否（保持插入序） | ✅ 已完成（1T **1.96×** / 6T **2.04×**，逐位一致） |
| **P1** | C1 | 文本清洗与预处理单遍融合 | `textflow-compute`（`prepare.rs`） | 2×–4× | 中 | 否（严格等价规则） | ✅ 已完成（1T **1.58×**，逐位一致） |
| **P1** | C2 | 稀疏球面 K-Means & PCA 并行化（含 `O(n_blocks·V)` 内存泄漏修复） | `textflow-compute`（`features/spherical.rs`, `estimate/lexical.rs`） | 4×–8× | 低 | 否 | ✅ 已完成（一期 6T **1.83×**；深优 6T **1.42×**，`1T==6T` 逐位一致，列主序转置 CSR 消除 `O(n_blocks·V)` 分配） |
| **P1** | C3 | 主题模型 LDA & NMF 优化 | `textflow-compute`（`features/topics/lda.rs`, `nmf.rs`） | 3×–8× | 低 | 否（保持收敛判定） | ✅ 已完成（一期 LDA 6T **1.52×** / NMF 6T **1.59×**；深优 LDA 6T 再提 **1.35×**、NMF 1T 再提 **1.34×** / 6T **1.10×**） |
| **P1** | C4 | 共现网络社区发现 & 单趟 BFS Brandes | `textflow-compute`（`network/communities.rs`, `metrics.rs`） | 2×–15× | 低 | 否（保持 `i128` 增益序） | ✅ 已完成（社区 1T **1.18×**；无权中心性 1T **1.65×** / 6T **1.57×**） |
| **P1** | C5 | C-Value 并行、YAKE 零正则扫描、稀疏相似度分块与滑动窗口 | `textflow-compute`（`cvalue.rs`, `yake.rs`）、`textflow-kernels`（`similarity.rs`, `pairs.rs`） | 2×–4× | 中 | 否（保留首次出现序） | ✅ 已完成（NC-Value 深优 1T **1.64×** / 6T **2.87×**；`yake_2k` 1T **2.36×** / 6T **47.71×**；`cooc_w15` 6T **1.26×**） |
| **P2** | G1 | 分块多查询 FlashAttention（`Br=8, Bc=16` LDS） | `textflow-infer`（`gpu/spirv.rs`, `gpu.rs`） | 1.8×–2.5×（注意力 3×–6×） | 高 | 否（保持 `gpu/1`） | ✅ 已完成（`ner-t2` **1.69×**、`bge-long` **1.59×**、`sentiment-t2` **1.49×**、`m3-long` **1.38×**） |
| **P2** | G2 | CPU/GPU 双槽异步流水 + 零拷贝解码 + 按需管线编译 + 子组归约融合 | `textflow-infer`（`gpu.rs`, `vk.rs`, `spirv.rs`, `schedule.rs`） | 1.4×–2.0× | 中 | 否 | ✅ 已完成（v4 双槽 `run_waves` + 零拷贝 Embedding 解码 + `PipelineNeeds` 按需编译；`e5` **1.235×**、`m3` **1.117×**、`ner-t2` **1.076×**、`bge-long-b64` **1.072×** vs v3） |
| **P2** | G3 | CoopMat GEMM `128×64` / 紧凑 `Cs` / 预取实验与 A/C 裁决 | `textflow-infer`（`gpu/spirv.rs`） | 1.3×–1.5× | 中 | 否 | ✅ 已实测裁决（`128×64`、K-loop 预取、14 KB 7-`barrier_sg` 均经交错实测对比；保留更稳更快的 26 KB 单屏障 `Cs[64*64]`，`geomean C/A=0.9991` 且重负载全面占优） |
| **P2** | G4 | 合并零拷贝权重上传（遵循显式缓存约束，不落隐式磁盘缓存） | `textflow-infer`（`gpu/vk.rs`, `gpu.rs`） | 冷启动降 40%–60% | 低 | 否 | ✅ 已完成零拷贝合并上传（`m3` 启动 **-244 ms** / `m3-long` **-254 ms** / `sentiment-t2` **-85 ms**；不写隐式磁盘 `VkPipelineCache`） |
| **P2** | G5 | FP32 回退路径 `+fp32+vk-tiled` 全量补测 | `textflow-infer`（`gpu/vk.rs` + 验证） | — | 低 | 否 | ✅ 已完成（`TEXTFLOW_GPU_FORCE_TILED=1` 8/8 模型通过，`bge cos=0.99999999999944`） |
| **P3** | U1 | CPU 可选 BF16 精度档位（`specialized_bf16`） | `textflow-neural` / `textflow-infer` | 1.7×–2.0×（vs FP32） | 中 | 是（新后端与缓存空间） | ⏳ 暂缓（按产品需求评估） |
| **P3** | U2 | CPU 模型权重预打包缓存 / mmap 冷启动 | `textflow-infer`（`specialized/weights.rs`） | 冷启动降 30%–50% | 低 | 否 | ⏳ 暂缓（遵循显式缓存策略） |

---

## 3. 第一阶段（P0）：`textflow-semantic` 语义后处理加速

> **为何排第一**：GPU 将 4,096 篇 `bge-small-zh-v1.5` 嵌入压到 `619.5 ms` 后，下游纯 CPU 标量近邻搜索、球面聚类与 PCA/UMAP 立刻成为用户端到端体感最明显的新瓶颈。

### S1. 精确近邻搜索分块微内核
- **源码定位**：`crates/textflow-semantic/src/index.rs`（`exact()`，L102–L139）、`crates/textflow-semantic/src/matrix.rs`（`dot()`，L13–L28）。
- **现状问题**：`exact()` 在 `16×96` 块内逐对调用标量 `query.similarity(*target)`，依赖编译器自动向量化，无显式 `MR×NR` 寄存器复用，且每次比较都重复读取原始 `&[f32]` 并乘 `self.scale * other.scale`。
- **方案**：
  - 在 `exact()` 入口按批次将查询块与目标块预乘 `scale` 或按对齐分块打包到可复用临时缓冲；
  - 采用纯安全 Rust `MR×NR`（如 `4×4` 或 `8×4`）微内核同时累加多组点积，保持 16-lane 固定归约顺序以兼容跨线程逐位一致与 `#![forbid(unsafe_code)]`；
  - 若后续需要万级文档精确近邻 GPU 加速，可在上层调用方预留可选 GEMM 回调接口，保持 `textflow-semantic` 零推理运行时依赖。
- **预期收益**：**5×–15×**。

### S2. 语义球面聚类向量化与并行初始化
- **源码定位**：`crates/textflow-semantic/src/cluster.rs`（`center()` L52–L74、`seeds()` L94–L120、`fit()` L122–L170）。
- **现状问题**：`seeds()`（最远点采样）与 `center()` 全程单线程执行；`fit()` 分配阶段逐对与中心点积，未按多文档×多中心分块复用。
- **方案**：
  - `seeds()` 的距离更新与最远点扫描改为固定分块 Rayon 并行（按固定块索引归约平手结果，保证与单线程一致）；
  - `center()` 对大簇使用固定顺序分块归约；
  - 分配阶段改为分块 `doc_block × center_block` 点积，提升 L1/L2 复用。
- **预期收益**：**5×–10×**。

### S3. 语义 PCA 与 UMAP 优化
- **源码定位**：`crates/textflow-semantic/src/project.rs`（`pca()` L37–L140、`fuzzy()` L186–L224、`step()` L226–L249）。
- **现状问题**：
  - `pca()` 的均值、方差和最终投影均为单线程，且每次幂迭代 `par_chunks(1024)` 都重新分配 `vec![0.; dim]`；
  - `fuzzy()` 隶属度与对称化全单线程；
  - `step()` 在 SGD 内层高频调用 `f64::powf(B)`（`B = 0.895060879`）。
- **方案**：
  - 均值/方差/投影改为固定块 Rayon 并行，用可复用 thread-local 或预分配缓冲消除 `vec![0.; dim]` 抖动；
  - 并行化 `fuzzy()` 的 `membership()` 计算；
  - 评估对 `step()` 中 `dist.powf(B)` 采用分段有理近似或受控误差多项式/查表（验收时校验二维投影坐标最大误差与聚类拓扑），并评估无顶点冲突小批量边并行。
- **预期收益**：**3×–8×**。

### S4. HNSW 建图与裁剪优化
- **源码定位**：`crates/textflow-semantic/src/index.rs`（`Hnsw::diverse()`、`Hnsw::build()` L225–L285）。
- **现状问题**：`Hnsw::build()` 纯单线程逐点插入；`diverse()` 中候选两两比较存在重复点积。
- **方案**：在不破坏确定性插入顺序的前提下，复用 S1 的高速点积原语、预取邻接向量缓存，优化 `diverse()` 候选裁剪与 `Visits` / 堆容量预分配；评估分批并行搜索上层入口与并发只读查询阶段（建图写入保持确定性）。
- **预期收益**：**2×–4×**。

---

## 4. 第二阶段（P1）：`textflow-compute` 与 `textflow-kernels` 传统算法加速

### C1. 文本清洗与预处理单遍融合
- **源码定位**：`crates/textflow-compute/src/prepare.rs`（`clean()` L118–L163）。
- **现状问题**：据 [benchmark-keywords.md](benchmark-keywords.md) 实测，中文分词预处理单次引擎耗时 **149.4 ms**，高于全部 9 种无模型关键词算法（28–55 ms）。`clean()` 最多对每篇文档串行执行 **11 遍完整字符串扫描与堆重分配**（`retain` → 5 个正则 → `WIDTH.is_match` + `chars().collect()` → `to_lowercase` → `PUNCT` → `collapse` 拆 `Vec` 再 `join` → `SPECIAL` → 再 `collapse`）。
- **方案**：
  - 在 `HTML` / `URLS` / `MAIL` / `PHONE` / `EMOJI` 正则前增加低开销字节特征守卫（如不含 `<` 跳过 HTML、不含 `@` 跳过 Email、不含 `http`/`www.` 跳过 URL、无连续数字跳过 Phone、无 4 字节 UTF-8 跳过 Emoji）；
  - 将控制符过滤、全半角转换、ASCII 小写、标点替换、特殊字符替换与空白折叠融合为**单遍字符流状态机**，复用输出 `String` 缓冲；
  - 对非 ASCII 大小写保留原 `std::str::to_lowercase` 回退以保证 100% 语义等价。
- **预期收益**：预处理 **2×–4×**。

### C2. 稀疏球面 K-Means & 稀疏 PCA 并行化
- **源码定位**：`crates/textflow-compute/src/features/spherical.rs`（全文件目前未使用 Rayon）。
- **现状问题**：`normalize()`、`offer()`、`means()`、`fit()`、`coordinates()` 全部单线程；每轮对全部文档逐中心扫描点积。
- **方案**：为 `normalize`、每轮分配（`offer`）和 `coordinates` 的稀疏矩阵-向量乘引入固定块 Rayon 并行（按固定块索引合并结果以保持确定性）；大文档集利用特征倒排表跳过零点积行。
- **预期收益**：**4×–8×**。

### C3. 主题模型 LDA & NMF 优化
- **源码定位**：
  - `crates/textflow-compute/src/features/topics/lda.rs`（`digamma`、`expected_terms`、`expectation`、`fit`，L8–L154）
  - `crates/textflow-compute/src/features/topics/nmf.rs`（`gram`、`update`、`fit`，L8–L153）
- **现状问题**：
  - LDA 的 `expected_terms()` 和 `gamma` 的 `digamma().exp()` 转换均单线程；文档 E-step 内层反复调用标量 `digamma().exp()`；
  - NMF 的 `gram()` 为纯单线程三重标量循环，结尾列归一化 `.skip(t).step_by(k)` 跨步访存严重。
- **方案**：
  - LDA：并行化 `expected_terms` 与 `gamma` 更新；利用 `k <= 32` 特性用固定长度数组切片展开促进 SIMD 自动向量化，并优化 `digamma` / `exp` 计算；
  - NMF：并行化 `gram()` 固定分块归约，将列归一化改为单遍行主序扫描统计 `norm[0..k]` 再单遍缩放，展开稀疏-稠密乘内层。
- **预期收益**：LDA **4×–8×**，NMF **3×–6×**。

### C4. 共现网络分析（社区发现 & Brandes 中心性）
- **源码定位**：
  - `crates/textflow-compute/src/network/communities.rs`（`greedy()`，L15–L70）
  - `crates/textflow-compute/src/network/metrics.rs`（`sources()`，L56–L135）
- **现状问题**：
  - `greedy()` 使用 `Vec<BTreeMap<usize, usize>>` 存邻接表，每次合并都在多棵红黑树上反复增删并在队列膨胀时全图重建；
  - `sources()` 对每个源点先跑一遍无权 BFS 算 closeness，再清零重跑一遍 `BinaryHeap` Dijkstra 算 betweenness——当 `unweighted == true` 时完全冗余。
- **方案**：
  - `communities.rs`：将邻接表替换为 `foldhash::HashMap` 或扁平排序紧凑数组（严格保持 `i128` 增益公式与 `Reverse((i.min(j), i.max(j)))` 平手决胜序）；
  - `metrics.rs`：在 `unweighted == true` 分支合并两次遍历为**单次 BFS**，一次同时产出 closeness、最短路径数 `paths` 与逆序依赖累积所需的 `order`（彻底省掉整趟 `BinaryHeap` Dijkstra）；加权路径评估 4-ary 堆与紧致 CSR 邻接表。
- **预期收益**：社区发现 **5×–15×**，中心性 **2×–4×**。

### C5. 术语提取 C-Value / NC-Value、稀疏相似度与共现窗口
- **源码定位**：
  - `crates/textflow-compute/src/features/rankers/terms/cvalue.rs`（`counts()` / `c_values()`，L65–L180）
  - `crates/textflow-kernels/src/similarity.rs`（L168–L212）
  - `crates/textflow-kernels/src/pairs.rs`（`Streams::rows()`，L48–L90）
- **现状问题**：
  - `cvalue.rs` 纯单线程多层 `HashMap` 查表，是 9 种无模型关键词方法中最慢的一项；
  - `similarity.rs` 在万级文档下 `scores = vec![0.; size]` 随机写易打穿 L2/L3；
  - `pairs.rs` 滑动窗口用 `Vec::binary_search` + `insert/remove` 维护活词表，大窗口下每次 token 有 $O(W)$ 搬移开销。
- **方案**：
  - `cvalue.rs`：按宽度/文档分片并行计数并按原首次出现序确定性归并；
  - `similarity.rs`：在 `size` 超过阈值时对右端文档列分块（保持点积内累加序与 Top-K 决胜规则不变）；
  - `pairs.rs`：大窗口路径评估环形队列 / 分桶有序表或紧凑位图，消除高频 `Vec::insert/remove`。
- **预期收益**：**2×–4×**。

---

## 5. 第三阶段（P2）：GPU 推理引擎二期（`specialized_gpu/2`）

> 当前 RX 7900 XTX 上大模型达 52%–63% MFU，中小模型仅 10.5%–39% MFU，距离硬件理论与实测微基准上限仍有 **1.5×–3.0×** 工程空间。

### G1. 真分块 FlashAttention-2（CoopMat `Q·K^T` 与 `P·V`）
- **源码定位**：`crates/textflow-infer/src/specialized/gpu/spirv.rs`（`emit_flash_attn_varlen`）。
- **现状问题**：当前为 `1 query / workgroup`，每个 key 都从全局显存重读 `K/V`（同一句子的每个 query 重复读 $L$ 遍，长序列退化为显存带宽瓶颈）。
- **方案**：按 `Br=32/64, Bc=32/64` 将 `Q/K/V` 分块载入 LDS 并用 `VK_KHR_cooperative_matrix` 执行块级 `Q·K^T` 与 `P·V`（严格维护 FP32 在线 Softmax 累加与变长边界掩码）。
- **预期收益**：长序列（`m3-long`、`sentiment-t2`、2048 token）注意力 **3×–6×**，端到端 **1.8×–2.5×**。

### G2. CPU/GPU 双缓冲异步流水 + 尾声算子融合
- **源码定位**：`crates/textflow-infer/src/specialized/gpu.rs`、`vk.rs`、`spirv.rs`。
- **现状问题**：`bge` 512 句耗时 `9.97 ms`（每波 ~2.5 ms），每波均串行等待“CPU 分词 → 写 `meta_buf` → GPU `submit_and_wait` → 回读 → Base64”；层间 `Residual + LayerNorm` 仍为独立 dispatch + 全局屏障。
- **方案**：引入双 CommandBuffer / 双 Fence / 双 `meta_buf` 重叠 CPU 分词/回读与 GPU 执行；将 `attn_out` / `down` GEMM 尾声与 `Residual + LayerNorm` 融合（或至少消除多余中间缓冲区回写）。
- **预期收益**：中小模型（`bge`、`e5`、`ner-t2`、`rerank`）**1.4×–2.0×**。

### G3. CoopMat GEMM `128×64` + LDS 双缓冲 / 预取
- **源码定位**：`crates/textflow-infer/src/specialized/gpu/spirv.rs`（`emit_gemm_coop_f16`）。
- **现状问题**：当前 `64×64×32` 单缓冲微基准 `62.62 TFLOPS`（每轮 K 循环 2 次 workgroup barrier）。
- **方案**：在严格不超过 `maxComputeSharedMemorySize = 32768` B 的前提下，验证更大 tile（如 `128×64` 分块）与 K 维度预取双缓冲，压低显存延迟暴露。
- **预期收益**：大模型 GEMM（`m3`、`xnli-zh`）**+30% – +50%**。

### G4. Vulkan 磁盘 `VkPipelineCache` 持久化 + 权重合并上传
- **源码定位**：`crates/textflow-infer/src/specialized/gpu/vk.rs`、`gpu.rs`。
- **现状问题**：每次启动重编全部 25 条 SPIR-V 管线，且 `upload_to_device` 每个 64 MiB 分块均独立 `submit_and_wait`（`bge` 启动 ~285 ms、`m3` 启动 ~1.6 s）。
- **方案**：按设备/驱动 UUID 与着色器修订号安全缓存 `VkPipelineCache` 数据到用户缓存目录；权重上传改为单次命令缓冲提交或异步队列分块拷贝。
- **预期收益**：冷启动耗时下降 **40%–60%**。

### G5. FP32 回退路径 `+fp32+vk-tiled` 全量精度补测
- **内容**：在环境变量/内部开关强制禁用 CoopMat 的模式下，跑通全部 13 语料 / 8 模型精度与稳定性审计，确保无 CoopMat 老显卡/核显路径与 `+fp16+vk-coop` 同样可靠。

---

## 6. 第四阶段（P3）：CPU 推理可选增量项

### U1. 可选 BF16 精度档位（`specialized_bf16`）
- **背景**：7800X3D 上 `vdpbf16ps` 6T 峰值 `1,703 GFLOPS`（为 FP32 `704 GFLOPS` 的 2.4×）。
- **方案**：在不改变既有 `specialized`（FP32）语义的前提下，为 FP32 源模型（`bge-small-zh-v1.5`、`minilm-xnli`）评估新增显式 BF16 后端档位与独立缓存命名空间。
- **预期收益**：相对 FP32 `specialized` 提速 **1.7×–2.0×**。

### U2. CPU 模型权重预打包缓存 / mmap 冷启动加速
- **背景**：当前 `bge-m3` / `e5` CPU 冷启动分别为 `640 ms` / `545 ms`，主耗时位于 ONNX protobuf 解包与矩阵重排。
- **方案**：基于模型指纹 + 引擎修订号缓存重排后的只读权重镜像并校验完整性。
- **预期收益**：冷启动下降 **30%–50%**。

---

## 7. 统一基准与验收纪律

1. **先测后改**：每项任务开工前先记录当前代码在固定语料、固定规模梯度（如 `512 / 4,096 / 20,000` 文档）、`1T` 与 `6T` 下的独立进程中位数基线。
2. **严格等价回归**：
   - 非神经算法：校验 `1T` vs `6T` 输出**逐位一致**，平手决胜序、边界值、空文档、超长文本与取消信号完全一致；
   - 神经推理：按 `compare-cpu` 13 语料 / 8 模型全量检查 token 一致性、`grp=0`、`stab=0` 与精度阈值；
   - 全仓库门禁：`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`、`cargo xtask test-tools`、`cargo xtask test-desktop`。
3. **只保留实测净收益**：若某项微调在目标规模上无稳定收益或带来代码复杂度失衡，直接回退并在报告中记录实测结果。

---

## 8. 建议执行顺序

1. **S1 → S2 → S3 → S4**（先消除 GPU 嵌入之后的 `textflow-semantic` 下游瓶颈）；
2. **C1 → C4 → C2 → C3 → C5**（打通传统分析预处理、网络与矩阵热点）；
3. **G4 → G2 → G1 → G3 → G5**（GPU 先拿低风险冷启动与双缓冲红利，再攻 FlashAttention-2 与 GEMM 双缓冲）；
4. **U1 / U2**（按实际产品需求决定是否引入新 CPU 精度档位或预打包缓存）。
