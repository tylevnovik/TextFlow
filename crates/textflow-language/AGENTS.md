# 本机推理与语义分析

- `textflow-language` 持有一次语义分析的计划、原文分段、批次顺序、向量缓存和审计。`Plan::model_for_operator` 决定各算子实际使用的模型。`Runtime` 允许在无权重测试中替换执行端。
- `runtime::Local` 持有单模型子进程及默认 45 秒空闲保活热槽（`DEFAULT_IDLE_TIMEOUT`）。同模型、后端、线程数、模型目录、缓存作用域与磁盘文件元数据一致时跳过重复启动、校验与 Vulkan 初始化；空闲超时、内存压力、切换模型/项目缓存作用域、全量复算、取消或异常时立即回收重建，也可通过 `release_warm_worker()` 显式释放。CPU 全命中时无需启动。Vulkan 先取真实设备与内核信息，命中时无需加载权重。`textflow-models` 决定来源并校验文件。
- `textflow-neural` 定义协议 2 的请求、应答、握手和帧上限。现有引擎名、模型指纹与数值策略须匹配。修改数值策略须评估缓存版本。`tools/xtask` 的独立校验保留自己的解码实现。
- `batch` 按字符估算逻辑批，动态 INT8 的有序邻项属于缓存身份。传输分组保留批界。`textflow-infer` 在分词后按真实词元分波，GPU 另查设备上限。`textflow-semantic` 只消费已生成的向量、词项和元数据。
- 全量计算仅复用本次成功写入的向量。缓存读取或本次记录异常时须报告并重新计算。保留查询前缀、截断重分段、原始顺序和 UTF-8 区间。
- `Runtime::predict_series` 的默认实现依次调用 `predict_group`。本地进程以独立收发线程维持至多两组在途，严格按序验收。复用热进程的首组必须独立确认，遇到超帧组先收完前组再按原批次回退。取消或协议异常须销毁未排空进程。
- `Batches::run` 先核对所有缓存键，按需构造分组文本。向量缓存的单个 SQLite 连接在读完后借给后台写线程，写队列满时合并引用，返回前汇合。只有事务提交后的键能进入本次复算可见集合，写失败按原规则记录警告。
- 验证 GPU 多组未命中时，设置 `TEXTFLOW_INFER_BIN` 和 `TEXTFLOW_MODEL_DIR` 为本机发布版程序与已校验模型目录的绝对路径，运行 `cargo test --release --locked -p textflow-language --lib runtime::tests::vulkan_group_cache_misses -- --ignored --nocapture --exact`。该探针预热模型后计时 2048 条固定输入的未命中推理和缓存落盘，随后重开缓存校验全部向量。

## 独立验证

在仓库根目录执行下列无权重测试。完整集成检查依照根目录说明。

```powershell
cargo test --locked -p textflow-neural -p textflow-language -p textflow-infer
cargo test --locked -p textflow-compute --lib resources::estimate
cargo test --locked -p textflow-compute --test semantic_branches
cargo test --locked --manifest-path tools/inference-bench/worker/Cargo.toml
```

实模测试使用已核验的只读模型库。指定本机环境变量 `TEXTFLOW_MODEL_DIR` 后运行 `cargo test --locked --release -p textflow-infer --test verified_models -- --ignored --test-threads=1`。专用内核与 GPU 对照见[推理说明](../../docs/cpu-inference.md)。

Windows MSVC 调试版的 `textflow-infer` 由 `crates/textflow-infer/build.rs` 预留 4 MiB 主线程栈，供 RTen 加载 BGE-M3。发布版沿用默认设置。验证该路径时使用同一模型库，运行 `cargo test --locked -p textflow-infer --test verified_models -- --ignored --test-threads=1`。

## 开工前核对

沿 Neural 协议追到独立的 textflow-infer 进程。核对实际引擎身份、截断、量化组、缓存失效与 Semantic 消费的行序。
