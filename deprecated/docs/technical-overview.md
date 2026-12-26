# 从按钮到结果

查找具体实现时，先从一条操作对应的请求入手。项目整体结构见[架构说明](architecture.md)，计算与性能见[原生引擎](native-engine.md)。

| 任务 | 用户入口 | 主要实现与验证 |
| --- | --- | --- |
| 使用指南 | F1 | `guide.rs` 与 `guide/manual.rs`。从桌面入门、原生引擎、Compute、适用范围、项目迁移、YAKE、正则和 Wasm 八份文档构建离线索引，回放检查表单焦点恢复和小窗口检索 |
| 首次恢复与项目管理 | 全部项目 | `apps/native/src/projects.rs`，`textflow-core/src/native_index.rs` 和 `native/projects.rs`。用 `standalone.rs` 检查复制、项目包导入与独立写入 |
| [迁移旧项目](migration.md) | 全部项目 → 迁移旧项目 | `extensions.rs` 和 `native/packages/migrate.rs`。`tests/migration.rs` 检查副本、历史与异常输入 |
| 字段映射与导入 | 语料库 | `ingest.rs`、`corpus.rs`，`native/corpus.rs`、`native/mapping.rs`、`textflow-files/src/input.rs`。预览和写入复用字段解释 |
| 追溯命中 | 词表中心、分析结果 | `dictionary.rs`、`native/dictionary.rs`、`audit.rs`，检查词条编号、表类型、冲突顺序和启用状态 |
| 编辑、检查与运行 | 工作流 | `graph.rs`、`graph/commands`、`workflow.rs`、`native/pipeline`。编译器测试包括反序节点、跳过、缺失输入和环路 |
| 临时分析 | 语料库 → 快速统计 | `results/quick.rs`、`textflow-core/src/quick.rs`，以当前可见文档编号和排序构造查询。输入指纹约束后续加载和导出 |
| 正式分析 | F5 | `textflow-compute/src/lib.rs` 分配工作，`corpus` 处理文档范围，`prepare` 负责词项，`features`、`network`、`contrast` 和 `control` 产出表 |
| [正则替换](regex.md)和[关键词方法](yake.md) | 词表中心、工作流 → 关键词提取 | `textflow-compute/src/prepare/substitutions.rs` 和 `features/yake.rs`。`tests/regex.rs` 与 `tests/yake.rs` 覆盖语法、算法、阈值与分支 |
| [Wasm 节点](wasm.md) | 设置 → 表格插件、工作流 → 分析 | `extensions.rs`、`native/plugins.rs`、`textflow-wasm`、`textflow-compute/src/plugins.rs`。`wasm_plugins.rs` 检查显式启用、文件校验、参数、运行及复算 |
| 共享计算 | 运行记录 → 执行计划 | `textflow-kernels/src` 的统计、共现、相似度和短语匹配。Python 可通过 `app/workflow/runtime/kernels.py` 调用同一实现 |
| 记录和重放 | 运行记录 | `native/pipeline/history.rs`、`snapshot.rs`、`repository.rs`。`native_samples.rs` 逐表对照从请求重放的数据 |
| 结果呈现 | 筛选、图表、列与记录 | `grid.rs`、`results/columns.rs`、`results/charts.rs`、`textflow-core/src/table/packed.rs`。真实回放包括超过 12,000 行的教学项目 |
| 导出历史 | 运行记录 → 下载 | `native/pipeline/outputs/archive.rs`、`textflow-files/src/report/saved.rs`。按运行编号定位已保存的表，`table/packed/chunks.rs` 分批解码固定列，`textflow-files/src/output/flat.rs` 将同一份列值交给多种格式，不依赖当前词表 |
| 人工复核和对照实验 | 复核队列、对照实验 | `apps/native/src/research` 和 `textflow-core/src/native/{reviews,experiments,compare}.rs`。先校验覆盖参数，保留源流程和每组结果 |
| 兼容性 | 计算偏好 | `textflow-core/src/engine.rs`、`services/python-engine/app/api/native.py`。`verify_projection` 比较两种工作区读取路径 |

## 追踪一次变更

以修改停用词为例。在自定义分表追加词条，记录返回的词条编号并重新运行。检查本次计划中的词表摘要和重用文档数，打开规则命中表查找该条目。查看同词在两次运行中的指标变化。要核对原来的输入，在原运行的 `runs` 子目录找请求快照，使用 Compute 重算。真实项目使用前先保留备份。

## 历史资料

迁移前的 React 组件树、TS 类型、Tauri 配置与 Python 设计保存在[旧版技术全景](archive/tauri/technical-overview.md)。本地 Python 节点的注册方式见[插件说明](../plugins/nodes/README.md)。
