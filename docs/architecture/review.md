# 解耦前的实际结构与冲突分析

2026-12-31 · 本地基线 `dd60616635f815e3d4c67238bae685c54305e7b4`。本页的路径和行号指该提交。复核可运行 `git show dd60616:路径`。设计取舍见[边界决策](../adr/2026-12-31-boundaries.md)。

## 范围与证据

开始时主检出 `feature/workflow-inspection-and-views` 在 `7e2e17a`，`feature/composable-workflows` 在 `dd60616`。`git merge-base --is-ancestor 7e2e17a dd60616` 成功。两处均检查了 worktree、当前与本地分支、暂存区、未暂存及未跟踪文件，无待合入的源码。`main` 和本地的 `origin/main` 当时在 `dfeea17`。以含 Neon 优化与工作流验收的本地提交为准。权重在 Git 外，单独指定经校验的只读模型源。没有将个人项目或旧运行目录带入测试。

- `git ls-files '*/Cargo.toml' ':!deprecated/*'` 与 `cargo metadata --locked --format-version 1 --no-deps` 确认产品 workspace 有 12 个成员。Studio 只直接依赖 Core、Models 两个本地库。Core 直接调用 Compute、Files、Kernels、Models。Compute 直接调用 Files、Kernels、Language、Wasm。Language 依赖 Semantic、Models、Neural。独立 Infer 只依赖 Models、Neural，Dist 依赖 Models。六个底层库当时没有指向其他成员的边。
- `tools/xtask`、`tools/native-notices`、`tools/inference-bench` 及其 worker、`plugins/rust` 下 SDK 与示例另有清单。根 workspace 测试不能代替工具测试、Wasm 产物验证或真机回放。`tools/workspace.rs` 从调用位置找根目录。`deprecated/` 不参与。
- 图形库与 D3D11 补丁固定在同一提交。`cargo xtask` 走独立 Rust 工具。CI、发布、Wiki 各有工作流。发布由 `textflow.config.json` 对齐版本，`tools/native-dist` 检查资源、权重和许可。便携 Studio 内含 Compute、Infer。验包与从源码启动是不同验证层次。
- 重点查实现中的控制条件、失败路径和测试断言。九个独立审查方向覆盖逻辑图、Compute、物理后端、推理契约、节点、Studio、教学、存储和输出。下列风险是基线源码的判断，是否复现、修正及实测结果应与验收记录分开阅读。

## 四条实际操作

1. **一份文件到原文证据。** Studio `ingest.rs` 的 `InspectSources` 取得预览，用户在实际表单确认映射与导入。`shell.rs` 发送 `ImportProjectFiles`，Core `native/corpus.rs` 在资源限制内读文件、构造文档、保留原件并提交 SQLite 与清单。刷新后的语料表由工作区快照供给。F5 先检查草稿、必要时保存并核对流程编号，再走 `RunWorkflow`。分词和统计经 Compute 回到 `pipeline/history.rs`。点开词频实例用 `TraceEvidence` 或 `Concordance` 从该次运行的输入和归档表回查，导出从实际选区或所选历史实例取数。教学通过这些动作及回执观察进度。
2. **画布到两条分析分支。** `graph/commands/check.rs` 及 `graph/inspection.rs` 在后台预检，过期结果须丢弃。Core `native/pipeline/target.rs` 裁剪，`plan/schedule.rs` 生成多轮 `AnalysisPass` 和实例绑定。`execution.rs` 决定重放、预处理与分支缓存。Compute `passes.rs → branches.rs → projection.rs → features.rs` 计算相似度、聚类等。结果键带实例序号，历史与当前表分离。独立分支可以完成，失败或人工门控影响下游和整份报告。Studio `results.rs`、`grid.rs` 先显示预览，按需读全表。
3. **历史表到出版图。** 用户选表或外部文件快照，经 `views/evaluation/inputs.rs` 绑定，表变换保留列、度量和来源。`textflow-compute/src/frame/object/visual.rs` 生成图形数据，Files `charts/figure` 解释场景，`report.rs`、`report/saved.rs` 输出图及报告。Core `pipeline/outputs/archive.rs` 可在不重算的情况下重导。实例、列顺序、空列以及一表多图的来源必须跨越首次导出和历史重导。
4. **模型分析到复核。** Core 预查实际模型，Compute `language.rs` 把文本交 Language，后者按批次和缓存命中情况管理子进程。Infer 在本机校验并读取权重，RTen、专用 CPU、Vulkan 与可选 ORT 路径使用各自执行策略。Vulkan 需先取得设备与驱动身份。还原输入顺序后，Semantic 执行向量分析，分类复核从归档读取原始判断。CLI `textflow-compute/src/main.rs` 从请求或标准输入直接进入同一计算库，绕过 Studio 与项目事务。`--stdio` 的规则绑定需要显式选择。

## 资源与生命周期

|拥有者|实际边界|并发或失效风险|
|---|---|---|
|GPUI 与 Studio|页面、焦点、表单、草稿、引导、当前快照、过期查询判定|后台检查、预取与当前页面不同步。断连可能留下旧表单或失效引擎|
|Core Engine / Session|一个命令线程，队列 16，每请求事件通道 32。保留当前项目读句柄、快速结果、对照、语境及工作流会话|关掉接收者只可丢弃指定的读取。不能重复运行写操作。切项目须释放引用，保留本次取消信号|
|项目事务|工作区锁、SQLite immediate 事务、清单恢复日志、暂存目录与最终目录|提交前撤销和提交后恢复的界线不可由提示文案决定。清单缓存仅在原始字节匹配时可用|
|Compute 与 Kernels|请求线程上限、绑定的 Rayon 池、串并行选择、内存准入和运行监视。唯一所有者转移，多读者借用|嵌套 Rayon、工作线程内重入、报告光栅和并行分析的峰值不能简单相加或忽略。分段耗时可能重叠|
|Language / Infer|请求内运行时、模型进程、向量缓存与批次顺序，设备内权重与双缓冲|动态量化的邻项、推理版本、精度、设备内核和驱动都可能影响缓存。异常退出仍须等已提交 GPU 工作完成|
|历史与视图|当前表、不可变运行制品、可重算缓存、可固定证据、列式 Packed 和通用 JSON|项目修改后查旧结果须回原运行。不可将全空列、缺行、无证据误解释为零|

## 共同变更如何复核

以 `git log --no-merges --no-renames --pretty=format:%x1e%h --name-only dfeea17..dd60616` 按分隔符划分提交。保留 `apps/native/src/`、`crates/*/src/`、`plugins/rust/*/src/`、`tools/` 下的 `.rs`。每提交每路径最多一次，路径对取无序组合。库按 crate 分类，Studio 将首段去扩展名为 `coach`、`replay` 的文件分别计组，Core 将 `src/workflow*`、`src/native/pipeline/plan*`、其余 `src/native/pipeline*` 和剩余文件分组。该口径包含同文件单测，不含 `crates/*/tests`、独立文档与资源。

- 84 个非合并提交中 80 个涉及上述源码。含广泛改动时 73 个跨组、44 个同时涉及 Compute 和普通 Studio。将超 40 个源码文件的 `7e2e17a`、`e42a11a` 单独审查，余下 78 个中 71 个跨组、43 个同时涉及这两组。扩展到从根到 `dd60616` 共 183 个非合并提交，同样筛选后有 79 个涉及源码，其中 72 个跨组。早期产品和大批量导入与近期迭代不同，不能以此推算冲突概率。
- 在近期 78 个提交中，`results.rs` 改 28 次，`workflow/tiers.rs` 27 次，`graph/catalog.rs` 25 次，`pipeline/plan.rs` 21 次。结果页与目录同改 15 次、与参数层级同改 15 次。目录与 Core `views/frame.rs` 同改 12 次，计划与 `plan/branches.rs` 同改 13 次。回放与普通工作台同改 32 次，其中很多属于合理的功能验收。
- 单独检查 `git log -p dd60616 -- crates/textflow-compute/src/frame.rs crates/textflow-compute/src/frame/object.rs`。新增 `STEPS` 或 `OPS` 的 11 个提交共引入 14 个表变换和 30 个对象操作。11 次同时改 Studio 目录和集成测试，10 次涉及 Core `views/frame.rs`。例如 `aac05fe` 的标准化和 `2d5081b` 的图形扩展。运行目录实际由静态定义、语义、文档、特殊视图、对象操作和表变换合成。旧文档的静态数与运行目录不符，应使用[程序生成的清单](../node-audit/current/README.md)。

## 并行任务的冲突推演

|并行任务|已能分开做|即使 Git 合并成功也可能出错|需共同把关|
|---|---|---|---|
|CPU 与 GPU|分析统计的 Kernels 和推理的 GPU 本就分开|专用 CPU 和 Vulkan 共用加载与 `schedule.rs`，复制层名、末层 CLS 和分类头处理。已提交下一波后解码失败或分配只成功一半可能污染重试|`f966c14`、`7e2e17a`。比较真实后端、截断、批次回填和失败复用|
|图优化与新算法|Core 编辑图和 Compute 数学实现独立|裁剪预览与执行目标判断不同。`features.rs` 同时维护任务、并发和表回填，老式 TF-IDF 掩码会受选词参数影响|`71addcc`、`b586a23`。预览和执行同输入，串并行、缓存与全算同结果|
|桌面与教学|引导偏好、文案、回放可独立|`graph/coach.rs` 反向提供普通编辑，标题被当动作标识，左右对照都报告左控件，断连时任务未收尾|`35751c0`。改标题、换语言、跳过、恢复、关闭精灵独立完成，宽窄布局按实测控件取位|
|推理与上层语义|Semantic 不依赖模型或 UI|客户端和 worker 分别编码帧，后端前缀宽松匹配，估算批次与实际分波不同。改一个数字可能错误复用向量|协议样本、模型摘要、整批 INT8、设备身份、截断与顺序，保留独立探针|
|存储与性能|SQLite 写入与分析库分离|`store.rs:346`、`pipeline.rs:645`、`corpus.rs:324`、`shell.rs:455` 以中文前缀控制保留和重提。等行数错绑、列序漂移、全命中仍建矩阵|故障注入、损坏档、旧档、冷暖和外部写入。`89f2ad6`、`b9db8c6`|
|两种新节点|不同算法和单测可独立|同一事实散在注册、端口、表头、参数、UI、结果后缀及图来源。隐藏字段可能仍影响执行，平行列表可能按错序配对|维护一个族内声明入口。串行合入声明和生成清单，检查重复实例、空表、停用选项、历史与导出|

判断准则是同一决策是否必须同步改多处、失败是否能被独立测试检测，以及改动会不会影响已有结果。公共功能和其端到端验收应当一起交付。
