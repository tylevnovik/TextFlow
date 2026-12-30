# TextFlow Studio 架构

## 原生扩展和项目升级

- 项目管理层在暂存目录中[迁移旧项目](migration.md)，核对清单、语料、数据库和文件引用后发布独立副本。
- [textflow-wasm](../crates/textflow-wasm/src/lib.rs) 隔离表格扩展，Studio 维护本机模块和启用状态，Compute 只加载显式提供的文件。图及复算请求只保存内容标识和参数。见 [Rust SDK 与接口限制](wasm.md)。
- [九种无模型关键词方法](yake.md)和[正则兼容层](regex.md) 在 Compute 原生库中执行。普通正则优先走线性匹配路径。关键词算法按节点配置，支持多分支和自动选择。

## 三个可用入口

```text
textflow-studio.exe · apps/native · GPUI + gpui-liquid-glass
        │ typed actions / progress
        ▼
textflow-core ─────────────── projects/*.tfproj · SQLite v2
  session / graph / persistence
        │
        ▼
textflow-compute ◄─────────── textflow-compute.exe
  ├─ textflow-kernels         bounded Rayon pool
  ├─ textflow-files           local import / CSV / XLSX / PNG / HTML
  ├─ textflow-wasm            table plugins
  └─ textflow-language ────── textflow-semantic
        │                     vector analysis / research
        │ textflow-neural / stdio
        ▼
textflow-infer.exe ────────── textflow-models
  RTen CPU / optional ORT + DirectML
```

- Studio 直接调用 Rust 库编辑项目、运行工作流、保存批次和导出文件。[Cargo.toml](../Cargo.toml) 将控件库与 D3D11 渲染补丁固定到同一提交。TextFlow Studio 使用 [GPUI Liquid Glass 0.3.2](https://github.com/tylevnovik/gpui-liquid-glass/tree/34838d6f023d0088ae89738b047e981b3a6bd8de)。UI 库的排行条、对话框和原生输入配合工作台的表格、节点画布和可选中图表。
- [本机语义分析](semantic.md)从原始文本、过滤词项和文献元数据生成模型输入。CPU 后端在缓存未命中时启动独立的 Rust 推理程序。Vulkan 后端先通过可取消的子进程确定设备与内核，只有缓存未命中才校验并加载权重。设备型号、驱动版本和子组算术能力与内核一起区分向量缓存。输入与结果走本机有界消息，协调线程在等待时可以响应取消。安装来源、文件摘要与目录由[模型中心](model-center.md)管理。设计理由见[架构决策](adr/2026-12-26-semantic-runtime.md)。
- 工作流只通过 Rust 本机执行。历史记录保留原有算法和执行标记。未标注 `rust-v1` 的旧流程运行前需要确认，用户可在工作流设置中另存为原生副本。旧 Python 插件不能执行，需要用内置节点替代或改写为 Wasm 表格插件。
- 独立工具读取本地表格、文档、请求对象或请求快照，输出文件或 JSON。常规计算可独立于桌面工作区运行。语义任务与 Studio 共用用户模型库，各自从程序旁的 `bundled-models/` 读取内置模型。见[使用方法](compute.md)。

## 交互和任务

GPUI 拥有视图、焦点、表单和工作流草稿。`engine::Engine` 运行单独的命令线程，保留 SQLite 读取上下文、可丢弃的缓存和请求的取消状态。每个请求单独接收进度和最终响应。计算和文件读写在后台完成。未保存的工作流会阻止切换项目。运行会先保存工作流草稿，保存失败时不继续。

[操作精灵](native-start.md#悬浮球和点选解释)是 GPUI 窗口内的覆盖层，11 个主页面共用悬浮球和卡片。首次打开时，开屏导览先说明软件名、材料和用途，再指向现有导航。用户选择案例以后才开始实际操作。翻页无需打开项目或执行分析。可以跳过、重看，也能点“认识本页”单独查看当前页面。介绍偏好和练习进度保存在本机，按项目标识区分各条练习。F2 可找回隐藏的精灵球，在主界面查操作和练习，在表单中查字段。

示例提供资料、问题和练习。工作台沿用通用页面、控件、节点、执行请求、结果表和项目格式。需要扩展工作台时，关闭精灵也应能独立使用新增功能。查法条和三套搭建练习分别由用户确认创建空白项目。查法条使用 `consumer.csv` 的 `text` 列，三套搭建练习用普通文件预览和字段映射拼接标题与条文。查看参考项目时，用户在“全部项目”打开实际选中的现有项目。从示例转入个人资料练习时，先处理临时统计、导入预览和工作流修改，再由用户确认创建独立空项目。

精灵根据可见控件的位置提示下一步。用户通过原控件或快捷键编辑、运行和确认，可随时取消、撤销、换页。点悬浮球收起引导时，当前项目、表单输入和草稿留在原处。Esc 仍可关闭当前表单、退出语境或取消连线。进度取自实际预览、词表、画布、所选结果和运行记录。搭建练习按导出回执核对运行编号、目标表、行数和文件，完整的 CSV 或 XLSX 任一种即可。

讲解、提示和用户操作由不同的状态驱动。开屏的阅读进度只影响精灵，翻页不切换真实页面。`coach/orb/pointer.rs` 从可见的精灵球移动到已测量的目标，暂停后可继续或重播。目标变化时按新位置重新计算，减弱动效时直接标出位置。指针只参与绘制，不能发送输入事件。案例的讲解与提示见 `coach/short/guide.rs`，导出确认和迁移见 `coach/short/transfer.rs`。分阶段原则见[首次使用设计](first-use-design.md)。

精灵卡片、表单、节点库及文件窗口通过 `widgets/surfaces.rs` 使用组件库的 `surfaces::panel`、外观和阴影。玻璃按钮用 `ActionButton`，按下、释放、悬停与键盘焦点由库处理。文档和主工作区按材质使用 `CARD_RADIUS` 与 `PANE_RADIUS`。画布的接缝为直边，露出的右下角按主工作区半径留出空间。文字回退和正文层级见 `widgets.rs`，不使用额外的边缘纹理或第二层玻璃描边。

工作流调用方可显式传入 `require_dictionary_from_run`，值为同一项目的已完成运行编号。引擎在事务内先生成请求快照，核对词表版本与实际规则摘要，一致后再执行。校验失败时临时目录会回收，已有运行记录保持原样。精灵不自动添加这个条件。第二次运行仍按用户的工作流执行，完成后精灵对照两次记录中的词表版本、摘要和参数，判断能否用来解释本次改动。

Windows 上其他程序短暂占用工作区索引时，原子替换操作会在 10、20、40、80 毫秒后重试，始终复用已刷写的临时文件。若始终无法替换，返回原来的错误并保留旧文件。重试不重复提交数据库事务。

工作区快照由 `Arc` 共享。结果首屏只取预览，表格以可见索引驱动虚拟列表。后台筛选任务在新查询到来时失效。大型、结构固定的表直接从 JSON 解码成字典编码列，聚合图与筛选共用字段。用户打开某行时再还原对象。稀疏字段、嵌套对象和有序结构不一致的 JSON 使用通用读取。列选择器扫描已加载记录，列宽与可显示数量随窗口调整。

`workflow::Workflow` 对应持久化的图。`native/pipeline/plan` 校验端口、拓扑与节点参数，将连线翻译成计算请求。`textflow-compute` 只接收文档、规则、选项和可选的进度、缓存、取消接口。执行器不读取窗口或平台偏好。[原生引擎说明](native-engine.md)介绍优化条件和复算方法。

## 工作区与版本

Windows 默认工作区是 `%LOCALAPPDATA%\com.textflow.studio`。macOS 代码使用 `~/Library/Application Support/com.textflow.studio`，尚待实机验证。`TEXTFLOW_WORKSPACE_ROOT` 可显式指定测试工作区。安装目录仅保存程序和静态资源。

```text
models/                            默认的用户模型库，保存导入的副本和选装加速包
native-model-root.json             用户指定的模型目录
wasm-plugins/                      本机安装的表格插件及其登记信息
projects/
  workspace.json                   当前项目、最近项目与内置样例修订
  <name>.tfproj/
    project.json                   工作流定义、运行索引、复核与实验记录
    project.db                     语料、分表、词条、结果表、历史节点产物
    corpus/imported/               保留的导入源
    metadata/                      导入规格、语料视图等
    cache/                         可重建的逐篇预处理与向量缓存
    runs/<run_id>/                 参数、输入、日志、输出、图表与报告
      <stream>.keyword-prefixes.gz  按需保存各文档在追加 n-gram 前保留的词项数
    exports/                       用户导出的副本及从历史表重新生成的文件
```

同一张词项表可同时服务词频、旧算法和短语排名。仅在保留词序、自动追加组合且有关键词分支排除追加项时，查证才需要按文档记住原始词项的范围。`keyword_prefixes` 记录每个流的快照版本、行数、压缩大小与未压缩内容的 SHA-256。文件按词项表行序存放小端 `u64` 长度，不复制语料。旧记录缺少标记时沿用原词项表。新快照损坏时只阻止依赖它的查证。

工作区写入持有文件锁。项目变更在 SQLite 即时事务内完成，提交时记录待发布的元数据。通过临时文件替换项目清单后清除待发布标记。中断后再次打开时根据 `schema_meta.native_pending_v1` 恢复。文件锁和事务降低多写入者竞争，不提供多用户同步或数据库之外的完整崩溃回滚。外部应用修改 v2 文件前应关闭 Studio。

发行程序从同目录的 `resources/` 加载 `native-catalog.json`、`coach/` 和 `bundled_sample_workspace/`。开始练习后，用户在“新建项目”中给空项目命名。练习进度按项目标识保存。导入文件、另存文件和选择目录共用应用内文件浏览器。导入语料时可在“示例数据”中选取 `coach/` 里的 CSV，核对映射并确认导入后才写入文档。开发构建可使用仓库根目录下的 `resources/`。`TEXTFLOW_NATIVE_RESOURCES` 可显式指定该资源目录。教学模板采用 `sqlite-delta-v1` 格式。仅当工作区不存在 `projects/` 时，程序才在暂存目录还原并检查教学项目，成功后整体发布。已有工作区不会重新填充示例。

模型查找与教学模板恢复独立。`textflow-models` 优先检查用户模型库中对应编号的目录。该目录不存在时，从程序旁的 `bundled-models/<编号>/` 读取 `config.json`、`tokenizer.json` 与 `model.onnx`。程序只读这些内置文件，不向工作区复制或写入安装记录。推理时按固定清单校验载入的字节。`TEXTFLOW_MODEL_DIR` 与界面中的位置选择只改变用户库。

导入项目包时校验成员路径和项目结构，分配新项目标识。操作敏感语料前应检查备份、日志、快照和导出是否包含不应共享的内容。

## 构建与扩展

- `textflow.config.json` 是版本来源。`bun run build` 默认在 `dist/native/` 生成 Windows x64 Studio 便携 ZIP 和 `SHA256SUMS`。安装程序和独立 Compute ZIP 分别按明确请求生成。Studio 自带 Compute。每个包都提供推理程序、校验过的 8 个模型、`bundled-models.json` 和 `model-licenses/`。模型权重不入源码库。可选加速库由用户另行安装。
- `graph/catalog.rs` 按用途组织节点。`forms/library.rs` 维护搜索、分组和当前选择，展示节点用途、输入输出和内置示例。浏览不改动草稿，点“添加到画布”或按 Enter、Ctrl+Enter 才会添加节点。新建语义方案和独立模型节点读取“设置 → 本机计算 → 推理引擎”的偏好，已有节点保留原配置。
- `native_index::catalog` 校验静态目录中的 49 项定义，合入 `semantic_nodes::definitions()` 提供的 14 个语义节点，再由工作区加载已启用的 Wasm 插件。新增内置节点还应实现编译校验、执行逻辑、参数 UI、结果和测试。见[节点目录](node-catalog-schema.md)和[工作流运行时](workflow-runtime.md)。
- 运行 `bun run test:workflows` 检查工作流。用 `bun run smoke:desktop:real` 验证窗口操作与真实项目读写。安装验证和运行环境见[开发说明](development.md)。
