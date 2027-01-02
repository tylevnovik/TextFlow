# TextFlow Compute

继承仓库根目录的 AGENTS.md。此处只列共享计算库和独立命令行的改动边界。

## 入口与上下游

- Studio 由 `textflow-core/src/native/pipeline/plan` 编排图和端口，经 `Snapshot` 调用计算库。`src/main.rs` 处理单请求、`--stdio` 和导出。两个入口共用 `src/lib.rs` 的准入、校验、预处理和分析。保持 `Query`、`Options` 的序列化默认值、输入摘要及旧快照含义。线程数、缓存许可、模型路径由宿主提供。
- `src/prepare` 负责逐篇规则，`src/incremental.rs` 界定行缓存的规则和参数依赖，`src/routes/share.rs` 只共享可等价复用的过滤前输入。改规则时一起查词典作用域、文档次序、跨文档阈值、审计和缓存版本。命中旧行后仍须按当前语料重算全局条件。
- `src/passes.rs` 声明分析算子、启用条件和输出表，`src/passes/instances.rs` 保留类型与实例编号。新增节点同步核对 Core 编译与 Studio 目录、参数归属、端口及导出。表变换看 `src/control.rs` 和 `src/frame`。重名实例按实际绑定发布，错误保留从 1 开始的路径和分析批次。

## 算法与调度

- 先在算法模块实现数学定义和参考用例。CPU 内核在 `textflow-kernels`，模型调用经 `textflow-language`。相似度方法、内核和审计名在 `src/features/similarity.rs` 一起声明。`src/projection/counts.rs` 为词频、逐篇、年度计数共用扫描，共现单独计算词对支持度和边际量。保留聚焦范围、阈值前分母、稳定并列次序和浮点归约顺序。
- 多路原文使用 `Arc<str>`，JSON 仍为字符串。先查过滤前词项，分词不同的路径在同一 48 MiB 上限内按选择、清洗、规范化、规则和审计条件共享前缀。保留各路自己的过滤结果。请求内相同算子组在首个使用处执行，末次读取移交所有权，不冒充历史检查点。
- 按共用配对器 `plan_pairs` 贪心优先异构（显式 Vulkan + 经典 CPU）再经典同类两两配对，波次结束后严格按原序发布。仅显式 Vulkan 且不同时发起第二次模型推理时允许与经典分析重叠。已在池内、词项不足或预算受限时依序执行。设置 `TEXTFLOW_THREADS=6`、`TEXTFLOW_MODEL_DIR` 和 `TEXTFLOW_INFER_BIN` 后用 `cargo run --release --locked -p textflow-compute --example mixed_probe` 在同一线程预算下比较预热后的串行和重叠执行，核对完整结果摘要。
- `src/projection/plan.rs` 给预估和执行提供相同的算法依赖与矩阵资格。`src/resources/estimate/lexical.rs` 预估冷算峰值，执行以实际保留词项为准。`src/branches.rs` 先查带完整依赖的缓存，`src/passes/schedule.rs` 只为待算分支准备共享矩阵。旧请求没有 `branches` 时，特征掩码也会改变 TF-IDF 关键词。
- `src/features/tasks.rs` 调度只读矩阵上的独立任务，串行和并行共用结果发布。沿用任务线程池和 `RunControl`，由协调线程发进度。保留分组依据、隐藏成员索引及取消原因。阶段耗时可能重叠，命中标明来源，不能累计成总墙钟时间。

## 验证

运行 `cargo test --locked -p textflow-compute` 和 `cargo clippy --locked -p textflow-compute --all-targets -- -D warnings`，再按根目录要求验证工作区。规则改动对照全量和增量，节点改动检查多路径、重复实例、失败定位和下游导出。资源改动比较单线程、并行和受限预算下的有序结果与审计。

调度对照可分别设置 `TEXTFLOW_THREADS=1` 和 `6`，用相同 release 构建参数运行 `cargo run --release --locked -p textflow-compute --example pass_probe -- 5 1024`。探针只用固定测试数据，每种状态预热一次，计时排除造数、快照、缓存预填和摘要校验。先核对各状态的摘要、命中数和实际线程预算，再比较中位数。共享矩阵读者数为零时也可能有一个分支在本地建矩阵。

## 开工前核对

沿 Core 快照与独立 CLI 两个入口核对同一请求。改分支或输出时检查缓存身份、排序和 Files 的实例键，按需运行 `cargo xtask test-workflows`。
