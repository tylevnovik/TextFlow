# 兼容引擎的工作流与运行时

默认引擎及执行计划见[原生执行引擎](native-engine.md)。本文描述 `services/python-engine`。该目录内的 `runtime/native.py` 沿用迁移前“直接执行项目 DAG”的命名，它运行在 Python 进程中。旧实现的细节可在[迁移前记录](archive/tauri/workflow-runtime.md)查阅。

## 入口和模型

兼容版在需要时启动冻结的 `textflow-engine.exe native`。原生客户端发送带编号的 UTF-8 JSON 行。`app/api/native.py` 负责操作映射、工作区响应、进度、表格加载与编辑。兼容进程仍能访问旧项目、插件与算法。桌面项目打开时会优先使用 Rust 读取标准 v2 数据。通过 `TEXTFLOW_STORAGE_READER=python` 可在开发或兼容版中对照读取结果。

`workflow_definitions` 与 `active_workflow_id` 确定项目保存的图和当前流程。每次执行从图和实验覆盖项派生参数、运行范围、输出、只读快照及 `run_history`。已有历史记录不替换工作流定义。打开重要旧项目或接入新插件之前请先制作项目副本。

## 一次兼容计算

1. `app/workflow/runtime/plan.py` 筛除注释、分组和停用节点，按输入可达性及输出依赖确定活跃子图。已接入的输出节点约束需要运行的支路。按拓扑层预绑定端口、执行器和输出类型，遇到缺失执行器、环路或重复编号时报告错误。
2. `prepare_step` 先检查节点缓存，再对同一批中未命中的内置统计节点分组。只有相同来源、输入对象和可独立产出的兼容执行器才能合并。重复类型、外部覆盖、不同输入或部分已命中的组不会凭名称强行融合。
3. `dispatch.py` 运行单节点或融合组。执行器声明允许并行时，调度器可同时处理独立单元。`context.py` 用同一输入与参数的键协调共享计算，其他消费者等待该项结果。避免多次拟合同一个向量矩阵，且失败不会留下未完成的等待者。
4. `kernels.py` 在受信任的构建位置加载 PyO3 扩展。聚合、短语候选和稀疏相似度可走 Rust。扩展不可用或条件不满足时用对应的 Python 实现，并在计划中记录原因。兼容模式下中文切词与主题算法仍可使用 Python 依赖。
5. 合并计算仍分别保留原节点编号、产物、预览、日志和缓存。运行完成后可在 Studio 查看 `execution_plan` 的批次、合并组、共享输入、缓存命中、算法和回退原因。图表磁盘缓存单独按数据、配置及字体等条件校验。

## 缓存与诊断

- Python 节点缓存位于项目的 `cache/nodes`，按原子写入和受限读取处理。版本、节点配置、输入摘要和规则会影响复用。清洗节点只对文档标识和正文复用清洗结果，并重新绑定元数据。统计节点按输入投影复用。不要公开传递含敏感信息的缓存目录。
- 开发环境设置 `TEXTFLOW_EXECUTION_MODE=reference` 可在未显式选择其他模式时关闭融合和节点缓存。Studio 对应“独立复算”。`TEXTFLOW_DISABLE_DAG_PARALLEL=1` 限制 Python 图调度并行，`TEXTFLOW_DAG_WORKERS` 控制其并行工作者数量。Rust 内核线程另受 `TEXTFLOW_THREADS` 约束。
- 插件说明在 [plugins/nodes](../plugins/nodes/README.md)。修改节点定义、执行器、注册或端口后同步运行[对应测试](development.md)。原生版构建时提取内置定义，运行时还会合并已启用的 [Rust/Wasm 插件](wasm.md)。
- 使用 `services/python-engine/tools/check_packaged_workflows.py` 校验冻结引擎。与原生计算对照时区分相同算法的等价性验证与不同算法的耗时观察。
