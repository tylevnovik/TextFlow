# 从按钮到结果

查找具体实现时，先从一条操作对应的请求入手。项目整体结构见[架构说明](architecture.md)，计算与性能见[原生引擎](native-engine.md)。

| 任务 | 用户入口 | 主要实现与验证 |
| --- | --- | --- |
| 操作精灵 | 悬浮球 → 从空白项目练习、F2 | `coach/lesson.rs`、`coach/personal.rs` 和 `coach/workshops.rs` 分别负责模拟练习、个人资料和进阶工坊。`coach/tracks.rs` 按项目独立存进度。三套示例复用日常操作界面，`coach/practice.rs` 提示当前操作、定位目标并限制点击范围，按实际预览、词表、画布和运行结果核对步骤。`graph/coach.rs` 复用工作流草稿。`coach/receipts.rs` 对照首次运行，核对唯一改参、词表版本、实际重跑和同次导出的格式。相关回放见[开发说明](development.md) |
| 操作和表单定位 | F2 | `find.rs` 组合 `coach/tasks.rs` 中的操作与咨询、节点目录、参数和练习。`find/intent.rs` 将常见中文问句匹配到目录项，`coach/prefill.rs` 按参数类型校验数字、开关和枚举，`coach/assist.rs` 先验证范围，再按请求预填表单。在可编辑表单走 `forms/search.rs`，按字段和分组检索。`forms/node.rs` 解析隐藏字段所需的选项，用户调整后再定位目标 |
| 使用指南 | F1 | `guide.rs` 与 `guide/manual.rs`。从桌面入门、操作精灵练习、节点参数、本机计算、Compute、交付状态、项目迁移、关键词提取与中英文评测、正则、Wasm、模型中心和语义分析文档构建离线索引，回放检查表单焦点恢复和小窗口检索 |
| 首次恢复与项目管理 | 全部项目 | `apps/native/src/projects.rs`，`textflow-core/src/native_index.rs` 和 `native/projects.rs`。用 `standalone.rs` 检查复制、项目包导入与独立写入 |
| [迁移旧项目](migration.md) | 全部项目 → 迁移旧项目 | `extensions.rs` 和 `native/packages/migrate.rs`。`tests/migration.rs` 检查副本、历史与异常输入 |
| 文件浏览器 | 导入、另存为、选择文件夹 | `files.rs` 和 `files/` 共用文件列表、目录导航和选择逻辑。“示例数据”指向 `resources/coach/`，选中 CSV 后点“打开”进入普通语料预览 |
| 字段映射与导入 | 语料库 → 导入语料 | `ingest.rs`、`corpus.rs`，`native/corpus.rs`、`native/mapping.rs`、`textflow-files/src/input.rs`。预览和写入复用字段解释 |
| 追溯命中 | 词表中心、分析结果 | `dictionary.rs`、`native/dictionary.rs`、`audit.rs`，检查词条编号、表类型、冲突顺序和启用状态 |
| 添加节点 | 工作流 → 添加节点 | `graph/catalog.rs` 给出分组、用途、输入输出和示例，`forms/library.rs` 负责搜索、预览和命名。点“添加到画布”或按 Enter、Ctrl+Enter 后，`graph/commands.rs` 将高亮节点写入草稿。用 `-NodeLibraryOnly` 核对两种窗口大小下的鼠标和键盘操作 |
| 编辑、检查与运行 | 工作流 | `graph.rs`、`graph/commands`、`workflow.rs`、`native/pipeline`。编译器测试包括反序节点、跳过、缺失输入和环路 |
| 临时分析 | 语料库 → 快速统计 | `results/quick.rs`、`textflow-core/src/quick.rs`，以当前可见文档编号和排序构造查询。输入指纹约束后续加载和导出 |
| 正式分析 | F5 | `textflow-compute/src/lib.rs` 分配工作，`corpus` 处理文档范围，`prepare` 负责词项，`features`、`network`、`contrast` 和 `control` 产出表 |
| [正则替换](regex.md)和[关键词方法](yake.md) | 词表中心、工作流 → 关键词提取 | `textflow-compute/src/prepare/substitutions.rs`、`features/yake.rs` 和 `features/rankers`。`tests/regex.rs`、`tests/yake.rs`、`tests/keyword_methods.rs` 和 `textflow-core/tests/keyword_workflow.rs` 覆盖语法、算法、阈值与分支 |
| [Wasm 节点](wasm.md) | 设置 → 表格插件、工作流 → 添加节点 → 扩展 | `extensions.rs`、`native/plugins.rs`、`textflow-wasm`、`textflow-compute/src/plugins.rs`。`wasm_plugins.rs` 检查显式启用、文件校验、参数、运行及复算 |
| 共享计算 | 运行记录 → 执行计划 | `native/pipeline/plan` 编译分支、输入与调度次序。`textflow-compute` 根据输入和参数合并可共享的统计，`textflow-kernels/src` 执行统计、共现、相似度和短语匹配 |
| 记录和重放 | 运行记录 | `native/pipeline/history.rs`、`snapshot.rs`、`repository.rs`。`native_samples.rs` 逐表对照从请求重放的数据 |
| 结果呈现 | 筛选、图表、列与记录 | `grid.rs`、`results/columns.rs`、`results/charts.rs`、`textflow-core/src/table/packed.rs`。真实回放包括超过 12,000 行的教学项目 |
| 导出历史 | 运行记录 → 下载 | `native/pipeline/outputs/archive.rs`、`textflow-files/src/report/saved.rs`。按运行编号定位已保存的表，`table/packed/chunks.rs` 分批解码固定列，`textflow-files/src/output/flat.rs` 将同一份列值交给多种格式，不依赖当前词表 |
| 人工复核和对照实验 | 复核队列、对照实验 | `apps/native/src/research` 和 `textflow-core/src/native/{reviews,experiments,compare}.rs`。先校验覆盖参数，保留源流程和每组结果 |
| 本机计算 | 设置 → 本机计算、工作流设置 | `preferences.rs`、`graph/commands.rs`、`textflow-core/src/engine.rs`。检查完整复算和增量运行的会话设置、旧流程确认。`verify_projection` 对照原生 JSON 接口与桌面类型化数据，包括按需加载的完整表 |
| [模型中心](model-center.md) | 模型中心 | `apps/native/src/models.rs`、`textflow-core/src/native/models.rs`、`textflow-models`。检查内置模型、用户库优先级、下载、离线导入、取消与文件校验 |
| 推理引擎 | 设置 → 本机计算 → 推理引擎 | `preferences.rs` 保存本机默认值。新建的语义方案和独立模型节点读取该设置，已有节点和复用的向量保留原配置。用 `-NodeLibraryOnly` 对照工作流草稿和已保存的方案 |
| [语义分析](semantic.md) | 工作流 → 语义分析 | `graph/semantic.rs`、`native/pipeline/plan/semantics.rs`、`textflow-language` 和 `textflow-semantic`。通过 `textflow-neural` 调用独立的 `textflow-infer`，检查向量复用与分支结果 |

## 追踪一次变更

以修改停用词为例。在自定义分表追加词条，记录返回的词条编号并重新运行。检查本次计划中的词表摘要和重用文档数，打开规则命中表查找该条目。查看同词在两次运行中的指标变化。若原批次保留了请求快照，可用 Compute 读取 `runs/<运行编号>/request.json.gz` 复算。真实项目使用前先保留备份。

## 历史资料

旧项目的工作流标记、执行信息和历史产物用于核对原始结果。先查看[迁移报告](migration.md)和旧节点的端口、参数，再按[运行方式](native-engine.md)保存原生副本。旧 Python 插件不能直接运行，单表计算可参照[插件接口](wasm.md)改写。
