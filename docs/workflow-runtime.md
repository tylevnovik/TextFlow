# 原生工作流如何执行

本文面向维护项目格式、工作流编译器和分析算子的开发者。[节点目录与端口](node-catalog-schema.md)描述编辑器能创建什么图，本文解释一个保存的图怎样变成可审计的一次运行。用户可从[原生执行引擎](native-engine.md)了解使用方式。

## 从桌面命令到项目

| 边界 | 实际职责 |
| --- | --- |
| [engine.rs](../crates/textflow-core/src/engine.rs) | GPUI 通过 `Engine::submit_watched` 提交 `Action`、JSON 参数和 `RunControl`。专用线程按顺序复用 `Session`，在事件通道发送 `Progress` 和 `Complete`。界面无需持有数据库连接。 |
| [native_index.rs](../crates/textflow-core/src/native_index.rs) | 读取与产品版本匹配的目录、示例修订号和项目索引。仅在工作区没有 `projects` 目录时，从 `sqlite-delta-v1` 模板在暂存区还原独立副本。已存在的工作区直接读取自身项目，不要求原模板仍在，也不会因示例更新而被覆盖。 |
| [repository.rs](../crates/textflow-core/src/repository.rs) | `ProjectSource::resolve` 核对当前项目、路径和数据库。`project()` 提供编辑所需的元数据和语料，完整词表、结果和历史产物按需读取。 |
| [native.rs](../crates/textflow-core/src/native.rs) | 分派项目操作，核对工作区、当前项目编号与目录。`RunWorkflow` 执行活动流程，`RunExperimentMatrix` 执行实验指定的流程和参数组。 |
| [pipeline.rs](../crates/textflow-core/src/native/pipeline.rs) | 解析有效流程、编译端口和参数、准备输入、调用 Rust 计算库、发布结果并记录历史。 |

`Config::detect()` 读取工作区设置和原生资源目录。资源默认位于可执行文件旁的 `resources/`，调试构建可使用仓库内同名目录。`TEXTFLOW_NATIVE_RESOURCES` 可明确指定资源根，错误路径会直接报错。`Config::for_workspace` 供测试和无界面工具传入隔离工作区。项目包无法指定可执行程序或加载另一个引擎。

`Session::execute` 返回类型化的 `Reply`，例如 `LoadWorkspace` 通过 `Reply.workspace` 返回项目。`Session::call` 供 JSON 调用方读取投影。两条路径都使用原生索引和 SQLite。写入成功但刷新失败时，调用方应重新加载工作区，避免重复提交。

## 从保存的图确定本次算法

项目在 `workflow_definitions` 保存图，由 `active_workflow_id` 指定活动图。实验从 `experiment_specs` 找到自己的 `workflow_id`，逐组应用 `variant_matrix[*].node_overrides`。覆盖项按 `node_id` 生效，不能指向已停用的节点。各组先全部预检，再按组执行。后续组失败或用户停止时，已提交的运行仍然保留。

- 新流程通过 `Workflow::mark_native()` 标记 `meta.execution_profile = "rust-v1"`。请求省略 `execution_mode` 或传入 `auto` 时，执行器会核对实际选中的图，实验不会借用活动图的标记。
- 打开未标记的历史图不会自动改写。用户核对差异并确认本次使用原生算法后，请求可传 `execution_mode = "rust"`。这次确认记入 `params_snapshot.json` 的 `runtime_profile.confirmed_legacy_workflow`，保存的图保持原样。另存原生副本可为新图加标记。
- 旧请求中的 `reference` 和 `compatibility` 会在写入前报错。无法识别的插件、分词器和算法需要在副本中调整。显式迁移会保存转换报告和警告，保留原有运行和结果。详见[旧项目迁移](migration.md)。

## 编译和共享计算

编辑器调用 `textflow_core::inspect_workflow`，实际运行调用同一套 [Plan::compile](../crates/textflow-core/src/native/pipeline/plan.rs)。预检返回 `Inspection`，包含批次、文本路径、重复分析轮次、可共享的统计、输出和所需模型。错误通过 `Issue` 提供说明和可定位的节点编号。预检不会分词、下载模型或生成结果，输入预览只统计起始选择，后续过滤和抽样仍会改变文档数。

1. 先校验节点与边的编号、连线端点和端口，再按依赖计数拓扑分层。循环直接报错。`group`、`note` 和停用节点不进入执行批次。解析上游时，只对允许透传的语料、文本处理和词典节点沿规定入口追溯。
2. [paths.rs](../crates/textflow-core/src/native/pipeline/plan/paths.rs) 根据实际生产节点和端口解析词项来源。同一份语料经不同清洗、分词或筛选设置得到不同文本路径。即使只有一个筛选节点，同时读取筛选前后的词项也需要区分两路。
3. [schedule.rs](../crates/textflow-core/src/native/pipeline/plan/schedule.rs) 把重复的分析算子分配到可兼容的轮次。一个轮次内同一种算子只绑定一个实例。公共上游可以成为多轮的前置条件，每个实例的结果只由指定轮次发布。`AnalysisBinding` 保留节点编号、算子、序号和标签。
4. 词频、词项文档、词项年份和共现分析按上游节点编号、输出端口及分析轮次分组，共享同一输入的统计工作。例如，词频和词年表都读取 `filter_terms` 的输出时可以分组。若词频改读过滤前的词项，就必须区分两路。执行计划仍分别记录每个节点的产物和耗时范围。
5. 编译器将设置转换为 `textflow_compute::Options` 并校验。计算库和 `textflow-kernels` 在可并行的文档或分析分支上使用工作线程。`batches` 描述依赖层次，实际并行情况看 `parallel_branches` 和 `workers`，不能把同层节点数当作线程数。

语义节点另由 [semantics.rs](../crates/textflow-core/src/native/pipeline/plan/semantics.rs) 校验输入和模型参数。缺少模型会提示用户前往[模型中心](model-center.md)。标准路径使用独立的 `textflow-infer` 进程做模型推理，工作流调度、项目写入和产物发布仍由原生执行器负责。[Wasm 表格插件](wasm.md)从工作区登记表按摘要绑定，历史项目中的路径不授予加载权限。

## 一次运行留下什么

新运行先在项目 `runs/` 下的 `.active-*` 暂存目录中准备内容。项目会话在 SQLite 事务内读取当前图和规则，创建请求，再计算、导出并写入历史。成功时，暂存目录改名为 `runs/<run_id>/`，并提交项目变更。取消或失败时执行器回滚未提交的数据，清理本次未提交的输出。不要把 SQLite 事务和目录改名视作同一个文件系统原子操作。恢复逻辑见 [store.rs](../crates/textflow-core/src/native/store.rs)。

| 位置 | 诊断用途 |
| --- | --- |
| `runs/<run_id>/params_snapshot.json` | 保存应用实验覆盖后的图、图摘要、实际计算模式、参数、规则摘要与请求文件名。 |
| `runs/<run_id>/request.json.gz` | 本次分析输入快照。可能含原文和词典内容，排查问题时应按项目数据处理。 |
| `runs/<run_id>/logs.json`、`logs.txt` | 结构化日志和便于阅读的文本记录。 |
| `project.json` 中的 `run_history` | 按运行查找 `execution_plan`、`node_runs`、运行和实验标识。相同输入再次运行也会生成独立运行编号。 |
| `project.db` 中的结果和历史产物 | 当前预览与完整数据按需加载。指定 `from_snapshot` 和 `run_id` 导出历史时，使用对应运行的产物。 |

排查某个结果为何变化，先对照 `workflow_hash`、`input_sha256`、`dictionary_hash` 和 `algorithms`，再检查 `text_routes`、`analysis_passes`、`groups` 及 `node_runs[*].output_ports`。重复结果的第二份起带 `__2`、`__3` 等序号。统计分组及复用的计时可能共享范围，不能简单相加。

## 增量复用与验证

[会话](../crates/textflow-core/src/native/pipeline/session.rs)维护规则、请求、插件和导出缓存。[整次结果复用](../crates/textflow-core/src/native/pipeline/memo.rs)还核对当前数据库连接的 `data_version`、项目与标题、图摘要、请求输入摘要及最近运行编号。需要从数据库重新取得压缩表时会核对其长度与内容摘要。`result_reuse_source`、`reused_documents` 和 `io` 下的 `rules_reused`、`request_reused`、`program_reused` 分别表示不同层次的复用。

修改流程解释、执行或存储逻辑后，先运行 `cargo test --locked -p textflow-core`。再用 `cargo xtask test-workflows` 覆盖教学项目、真实连线、迁移、取消、历史导出和插件。语义测试区分无需权重的图预检和提供本地模型后的真实推理，不能用前者证明后者成功。

## 节点检查和表格视图

检查器按工作流 ID、节点 ID 和类型匹配执行记录。新记录把输入端口、实际生产者、分支结果键、使用者、可说明的生效参数及提示写在 node_runs 的 binding 中。Ctrl+K 读取相同的计划。文档聚类和主题分配在 comparison_snapshot.coverage 中按节点记录逐篇覆盖，最多给出 12 个未分配案例。历史记录不从今天的草稿反推。

运行快照的完整摘要包含画布位置。增量计算的复用判定另算摘要，只忽略节点 position。移动节点仍保存新位置。外部写入会撤销当前会话的复用资格。改变文本分析图中的配色仍可能触发重新计算。要反复调图，可先固定历史表作为输入。

“数据表输入”只解析工作流自带的文字或当前项目内的表产物编号，不跟随文件路径。粘贴数据和历史表各有独立上限，历史表最多 10 万行，压缩前后各不超过 32 MiB。单独的表流程可以包含输入、映射、图形和导出，不混合语料根。它复用项目的产物存储、运行快照和提交事务，不产生 Compute 语料请求。读取外部表请先在原软件中复制所需区域。

语料流程可把词频、已运行的 Wasm 表等输出直接接到映射，不必先落盘。映射和绘图由 Studio 共享 Rust 库在分析结果打包时执行，单独重放 Compute 请求只覆盖分析。每份映射、候选词表和排行表都有独立结果键与来源，同类实例用双下划线及序号区分。映射最多读取 10 万行。图表预览在后台完成，保存当前图保留筛选、排序、原始行索引和所用权重。详见[使用步骤](workflow-parameters.md#从表格做词云和排行)。
