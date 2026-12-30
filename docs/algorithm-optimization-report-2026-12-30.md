# TextFlow 四批算法审查与优化完成报告（2026-12-30）

> 本文档汇总本轮全工作区算法审查后执行的全部四批优化、P0 正确性/安全/确定性修复、跨硬件 CPU/GPU 与核心 I/O 改造，以及本机实测验收结果。本次改动覆盖 **75 个文件**（`+6,040 / -1,906` 行），零新增 Cargo 依赖（`Cargo.lock` 无差异），未改动 `deprecated/`。

---

## 1. 硬件环境与刚性约束核对

- **验证环境**：Windows 11 Pro x64、AMD Ryzen 7 7800X3D（AVX-512F/BW/VL/VNNI/BF16）、AMD Radeon RX 7900 XTX（Vulkan 1.4，CoopMat 16×16×16，Wave32，`subgroup_arith`）。
- **本地模型库（`./models/`）**：已将全部 8 个现行已校验模型（`bge-small-zh-v1.5`、`bge-small-zh-v1.5-int8`、`multilingual-e5-small`、`bge-m3`、`chinese-sentiment-bert`、`chinese-ner`、`minilm-xnli`、`mmarco-reranker`）及 `ort-directml-x64` 妥善存放于 `C:\Users\blmpt\Downloads\TextFlow\models`，并在 `.gitignore` 中追加 `/models/` 防止权重入 Git。其中 `minilm-xnli` 来自 `D:\TFWork\NodeAudit046\package\bundled-models\minilm-xnli` 并经 `textflow-compute --model-import` 离线校验（现行指纹 `6cf354045da57376d2bc6768b9c2f6d2dc047722834cf2626ebdc4782f3af69b`；`D:\TFWork\sem26\models\minilm-xnli` 为旧候选指纹 `5b982c5b...`）。其余 7 个模型与 `ort-directml-x64` 来自 `D:\TFWork\sem26\models`，`D:\TFWork` 未作任何修改。`textflow-compute --models` 确认 9 项全部 `ready`。

| 约束项 | 核对结果 |
| --- | --- |
| 零新增依赖（`git diff --stat Cargo.lock`） | ✅ 无任何变更 |
| 隔离历史目录（`git status --short -- deprecated`） | ✅ 无任何变更 |
| 安全边界 `#![forbid(unsafe_code)]` | ✅ `textflow-compute`、`textflow-files`、`textflow-kernels`、`textflow-language`、`textflow-models`、`textflow-neural`、`textflow-semantic`、`textflow-wasm` 均保留（`textflow-core` 原先未开启该属性） |
| 协议与引擎修订号契约（`textflow-neural/src/lib.rs`） | ✅ 保持 `PROTOCOL = 2`、`SPECIALIZED_REVISION = "3"`、`SPECIALIZED_GPU_REVISION = "2"`、`MAX_GROUP_BATCHES = 8`、`MAX_GROUP_ROWS = 128` |
| `Backend::Rten` 权重预打包策略 | ✅ 保持 `prepack_weights(parallel)` 未破坏 |
| 跨线程逐位确定性（`1T == NT`） | ✅ NMF、共现、余弦轮廓系数、Leiden、PCA/UMAP、精确近邻与便携注意力均通过回归单测 |

---

## 2. 四批优化明细

### Batch 1：P0 正确性、确定性、安全与规范修复

| 模块 / 文件 | 修复内容 |
| --- | --- |
| `crates/textflow-compute/src/features/topics/nmf.rs` | `gram()` 改为固定 512 行分块归约消除跨线程浮点差异；增加空行快路径；新增 `nmf_is_bitwise_identical_across_threads_above_1024_rows` 单测。 |
| `crates/textflow-infer/src/schedule.rs` | 修正 `lpt_buckets` 在 `threads <= 1` 时的拆分逻辑、`bucket_wave` 下界 `i.max(1)`、代价启发式 `n * 512 + n * n`、小文档数量合并 `intra_parallel` 桶，以及对接 `gpu.max_wave_tokens()`。 |
| `crates/textflow-infer/src/specialized/simd_avx512.rs` | `exp512_ps` 增加 `-inf` 次正规数保护；量化辅助函数透传 `parallel: bool`。 |
| `crates/textflow-infer/src/specialized/linear/{vnni.rs,avx512_f32.rs,tests.rs}`、`linear.rs`、`block.rs` | 使用原始 `*mut f32` 消除别名 UB；`wrapping_add` 修复预取偏移溢出风险；闭合 `3 <= m <= 11` 分派空洞；`QuantBuf::fill` 透传 `parallel: bool`。 |
| `crates/textflow-infer/src/specialized/attention_avx512.rs` | 使用 `dst_ptr: *mut f32` 消除可变切片别名 UB。 |
| `crates/textflow-infer/src/specialized/gpu/{spirv.rs,vk.rs}`、`gpu.rs` | `emit_wg_reduce_sum` 尾部补充 `barrier_wg` 修复 WAR 共享内存竞争；新增 `GLSL_FCLAMP` + `f32_to_f16_clamped` 防止 FP16 转换溢出成 `±Inf/NaN`；显式声明并静态断言 `VkPhysicalDeviceLimits` 布局；默认跳过 CPU 软件设备（除非 `TEXTFLOW_GPU_ALLOW_SOFTWARE=1`）；CoopMat 受 `max_compute_shared_memory_size >= 26 * 1024` 守卫；`compute_full_subgroups` 按硬件能力开启；补齐 `init_handles` Drop 安全清理与 `max_storage_buffer_range` 检查；`decode_wave` 增加 `is_finite()` 校验；移除死代码 `GpuEncoder::width()`。 |

### Batch 2：快速收益优化

| 模块 / 文件 | 优化内容 |
| --- | --- |
| `crates/textflow-infer/src/encode.rs` | `FastWordPiece::from_tokenizer_json` 对 `> 2 MiB` 或前 8 KiB 无 `BertNormalizer` 的文件快速回退；拒绝非 special 或非 `[...]` 的 `added_tokens`；扩展 `is_safe_cjk_punct` 并在 `encode_single` 中跳过 `\u{3000}` 空白；扩展等价性与拒绝测试。 |
| `crates/textflow-language/src/{cache.rs,batch.rs,classify.rs}` | SQLite 启用 `PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;`（刻意保留回滚日志而非 WAL，以维持只读打开与磁盘上限检查安全性）；零拷贝 `get_ref()?.as_blob()?`；新增 `get_batch` 并在 `batch.rs` 每 4 组批量提交缓存；`classify.rs` 按 128 分块并外提 `label(spec, "entailment")`。 |
| `crates/textflow-compute/src/prepare.rs`、`prepare/{words.rs,program.rs,filter.rs}` | 汉字守卫避免无谓 `to_lowercase()`；收紧 `is_special_char()` 与 `word(c)`（通过全 BMP `0..=0xFFFF` 与正则逐码点比对测试 `fast_word_and_special_match_regex_across_bmp`，修正 `U+000B` 与 `U+00B2` 差异）；融合 `NUMBERS`/`DATE` 计数与替换；`DEFAULT_JIEBA: LazyLock<Arc<Jieba>>` 复用；`filter.rs` 融合 TF/DF 单遍与并行 `TAGGER.tag`。 |
| `crates/textflow-kernels/src/phrases.rs` | ASCII 快速守卫避开特殊大小写扫描；`Vec` + `sort_unstable(); dedup()` 替代 `BTreeSet`；显式 CJK 标点白名单避免带圈拉丁字母（`U+24B6..=U+24CF`）大小写折叠错误。 |
| `crates/textflow-compute/src/{focus.rs,associations.rs,contrast.rs,stability.rs}` | 切换 `foldhash`；`focus.retains` 缓存；共现确定性并行（稠密三角或有序分块归并 + `first_seq` 平手决胜）与 `select_nth_unstable_by`；`stability.rs` 小标签栈上数组 fast path（`u128` 组合数）；`contrast.rs` 消除双查表并支持组间并行。 |
| `crates/textflow-compute/src/evaluation/{geometry.rs,scoring.rs}` | `foldhash::HashMap`、稠密质心、确定性分块并行 `spread`、L2 归一化余弦轮廓系数线性快路径。 |
| `crates/textflow-compute/src/network/{leiden.rs,communities.rs,metrics.rs,links.rs}` | Leiden 借用图数据、并行 restart 与桶化稠密聚合；贪心社区 slot 间接小并大合并（保持逻辑 ID 与平手序）；`metrics.rs` 紧凑 CSR、`u32` 无权 BFS（处理 `Distance::Steps` 空 `eff_len`）与 `inv_strength` 外提；`links.rs` 反向扫描早停与 16 路交错条带。 |

### Batch 3：核心算法扩展

- **`textflow-compute`**：
  - `features/spherical.rs`：中心分块 `assign_all`（`B <= 8`）、乒乓缓冲、仅对未收敛样本重算终轮余弦、并行 `means()`、`nnz >= 16_384` 列主序 CSR。
  - `features/groups.rs`、`features/topics/{sparse.rs,lda.rs,nmf.rs,quality/measure.rs}`、`features/topics.rs`：`u32` 列索引、按 `nnz` 均衡并行、LDA `doc_beta` 聚集与 `digamma().exp()` 融合、`DIGAMMA_1_EXP`、质量评估稠密 `u16` 倒排与并行 `coherence()`/`stability()`。
  - `features.rs`、`features/{keywords.rs,yake.rs,rankers.rs}`、`features/rankers/{graph.rs,graph/topics.rs,terms.rs,terms/cvalue.rs}`：单遍 `candidate()`、YAKE `intern()` 先查词干再分配 `Arc` 且跳过 `\u{3000}` 空白、`Cow` 规范化、环形缓冲与扁平 CSR `page_rank`、`c_values()` 并行与 `first_word_mask` / 宽度 1 稠密 `Vec<u64>`。
- **`textflow-kernels`**：
  - `similarity.rs`：SoA `PostingIndex`、实时堆阈值裁剪、稠密重置阈值优化、大规模 4096 列分块、`par_sort_unstable_by_key`。
  - `pairs.rs`：`old == x` 原地快路径、融合 `copy_within`、新增 `partitioned_wide`（`u64` 打包键与分块预聚合）。
- **`textflow-semantic`**：
  - `content.rs`、`matrix.rs`、`index.rs`：64 B 栈上小写缓冲、`f64` 范数回退、`similarity_2` 微内核、`Hit.id: u32`、精确近邻并行行归并、确定性 64 节点分批并行 `Hnsw::build()`。
  - `cluster.rs`、`project.rs`：Hamerly 球面三角不等式剪枝（`1e-5` 裕度）；Chan 单遍均值+方差、16 B 边结构、栈上 `[f64; K]`、确定性 SplitMix64 小批量同步并行 SGD（`1T == NT`）。
  - `rank.rs`、`keywords.rs`、`topics.rs`、`research/{history.rs,portfolios.rs,trends.rs,mod.rs}`、`boundaries.rs`、`lib.rs`：单遍并行 BM25、二分缩小平手区间、复用文本缓冲、零分配 `classify()`、并行 `Unit::new` 与有界 `absent` 集合。

### Batch 4：跨硬件推理、GPU 双路径与核心 I/O

- **`textflow-infer`（4A & 4B）**：
  - `specialized/linear.rs` & `linear/tests.rs`：新增单线程 Rayon 池 `SERIAL_RAYON` + `run_serial_if_needed` 防止嵌套并行争用；`QuantBuf` 复用 `dots`/`split_hi`/`split_zeros`；新增 `Portable::run_borrowed` 避免无分拆时克隆量化输入。
  - `specialized/attention.rs`：新增模块级 `PortableScratch` 复用缓冲（覆盖 x86_64 非 AVX-512 与 ARM64）；当 `parallel && heads > 1 && queries * n >= 1024` 时安全并行各头（单测 `head = 48` 验证 `serial == parallel` 且与独立参考误差 `< 3e-6`）。
  - `encode.rs` & `schedule.rs`：新增 `pad_aligned`，仅在 `Backend::Directml` 时将序列长度按 16 对齐（不超过 `max_tokens`）。
  - `specialized/gpu/spirv.rs`：修复 `emit_gemm_coop_f16` 的 SPIR-V SSA CFG 支配问题，将外提的 `scales_hoisted`/`biases_hoisted` 加载与整个 `it in 0..8` 写回循环放入 `if (in_n)` 分支内；`out_f16` 下 padding 行直接写 `c_vf16_0` 跳过 GELU，非 `out_f16` 直接跳过写回。`emit_gemm_f32_tiled` 转置 LDS `Bs` 为 `[16, 64]` 消除 16-way bank conflict、外提 `scale`/`bias` 读取并使用常量偏移 `kk * 64`。
  - `specialized/gpu/vk.rs`：将 `subgroup_arith` 与 `coop_ok` 解耦，在满足 Wave32 + `subgroup_arith` + Vulkan 1.3 且独立查询 `VkSubgroupSizeControlFeatures::subgroup_size_control != 0` 时，tiled 回退路径同样启用子组归约与分块 FlashAttention（并配 `f_ssc_only`）。
  - `specialized/gpu.rs`：`attn_all`/`attn_cls` 在 `coop || sg_reduce` 下要求 Wave32；`scratch_sizes` 在 `!coop` 时将 `act16_buf` 缩至 64 B 占位；修正 `max_wave_tokens()` 字节估算系数（`range_cap`: `d * 42`，`vram_cap`: `d * 52` 或 `d * 42`）；将 5 组临时缓冲改为 `Option` 并在扩容前先置 `None` 释放旧缓冲，消除扩容期 2× 峰值显存。
- **`textflow-core`（4C）**：
  - `table/packed.rs`：`Column::ranks` 使用 `OnceLock<Vec<u32>>` 缓存排序秩；`select_changes` 跳过零命中列并支持单列快路径与并行 `scope` 过滤。
  - `table/packed/counts.rs` & `native/counts.rs`：`Counts` 新增 `Years`（`IndexSet<i64>`）消除年份字符串往返；新增 `read_reader` 配合 `BufReader<GzDecoder>` 流式解压反序列化；`export` 预解析列切片消除逐单元格线性查找。
  - `native/concordance.rs`、`concordance/{windows.rs,yake.rs,excerpt.rs,phrases.rs}`：新增 `Session` 级单槽 `CorpusCache`（键含 `prefixes_applied`，命中时只克隆候选文档与 token）；`archive_table` 流式解压；`body_hits` 预分配；`spelling` 支持返回 `bool` 早停；`flat_len`/`push_flat` 消除高亮循环临时 `String` 分配；`SourceMarks::build` 使用 `Cow`；`phrases::append` 新增 ASCII 无空白快速路径。
  - `native_index.rs`、`engine.rs`、`repository.rs`、`native/compare.rs`、`native/compare/search.rs`：`catalog()` 按 `(canonical_path, mtime, len)` 缓存且仅写入 `mtime` 老化 `>= 2s` 的条目；新增 `Session` 级 `ManifestCache`（含 `project.db-wal`/`project.db-journal` 存在即绕过守卫，刷新时按单项目失效或全量清空）；`Engine::spawn` 队列容量 `2 -> 16` 并丢弃接收端已关闭的显式只读请求；抽出 `ProjectSource::artifact_from_db` 让 `compare::runs` 复用单个只读 SQLite 连接。

---

## 3. 全量验证结果

所有验证命令均于本机实跑通过（退出码均为 `0`）：

| 验证命令 | 结果明细 |
| --- | --- |
| `cargo fmt --all && cargo xtask lint` | ✅ 退出 0；0 格式差异，全工作区 0 Clippy 告警 |
| `cargo xtask test-desktop` | ✅ 退出 0；`textflow-compute` 184 单元 + 全集成测试、`textflow-core` 172 单元 + `native_samples` 1、`textflow-infer` 43 单元 + `verified_models` 1、`textflow-language` 35、`textflow-kernels` 29、`textflow-semantic` 13 单元 + 27 集成、`textflow-files` 54、`textflow-dist` 28、`textflow-models` 24 + 2、`textflow-neural` 8、`textflow-wasm` 12、`textflow-studio` 432，全部 0 失败 |
| `cargo xtask test-workflows` | ✅ 退出 0；`keyword_workflow` 3、`migration` 6、`native_samples` 15、`semantic_workflow` 5、`standalone` 4、`wasm_plugins` 1（共 34 通过，0 失败） |
| `cargo xtask test-tools` | ✅ 退出 0；`textflow-native-notices` 9、`textflow-worker-bench` 16、`textflow-xtask` 95 + 1（共 121 通过，0 失败） |
| `cargo test --locked -p textflow-infer` | ✅ 退出 0；43 passed（含 RX 7900 XTX CoopMat SPIR-V 编译与 `portable_attention` 回归），4 ignored（需本地 8 模型）；`verified_models` 1 passed，2 ignored |
| `TEXTFLOW_GPU_FORCE_TILED=1 cargo test --locked -p textflow-infer spirv` | ✅ 退出 0；1 passed（验证解耦 `subgroup_arith` 后 Wave32 tiled FlashAttention 与转置 `Bs` FP32 GEMM 在 RX 7900 XTX 上正常编译通过） |
| `cargo test --locked --release -p textflow-infer --test specialized -- --ignored`（`TEXTFLOW_GPU_FORCE_TILED=0`） | ✅ 退出 0；4/4 passed（CPU `specialized`/`specialized_q8` + Vulkan `specialized_gpu/2+fp16+vk-coop`，8 模型与 `rten` 精度对齐、跨线程/分批一致） |
| `cargo test --locked --release -p textflow-infer --test specialized gpu_models_match_rten_on_mixed_and_overflow_frames -- --ignored`（`TEXTFLOW_GPU_FORCE_TILED=1`） | ✅ 退出 0；1/1 passed（Vulkan `specialized_gpu/2+fp32+vk-tiled`，8 模型全部通过） |
| `cargo test --locked --release -p textflow-infer --test verified_models -- --ignored`（`rten` / `directml` / `ort`） | ✅ 退出 0；`rten` 2/2、`directml` 1/1（含 Batch 4A `pad_aligned(16)`）、`ort` 1/1 全部通过 |
| 真实模型 `cargo xtask test-workflows`（`bge-small-zh-v1.5-int8` + `minilm-xnli` + `TEXTFLOW_TEST_VULKAN=1`） | ✅ 退出 0；Vulkan CoopMat（38.96 s）与 `TEXTFLOW_GPU_FORCE_TILED=1`（43.58 s）双路径均 34/34 通过（含 `semantic_workflow` 5/5 真实推理、增量缓存与引擎切换隔离） |

---

## 4. 后续建议

- 涉及端到端吞吐对比时，按 `docs/development.md` 的基准流程在 release 构建下重新采样对比基线。
