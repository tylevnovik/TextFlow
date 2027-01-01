# TextFlow Studio 架构与维护入口

TextFlow 把本地文件组织为项目。用户用可保存的图重复处理一批材料，统计词频、共现、关键词、聚类、主题和机构关系，运行本机语义分析，从图表回查原文，导出表格、图片或报告。独立 Compute 可以在没有桌面和项目索引的情况下运行同一份计算请求。

## 维护者先读这里

1. **看一次运行。** 下图是控制和数据的流向。实线在同一进程内，虚线表示进程或文件边界。编译依赖看[由 Cargo 生成的图](architecture/dependencies.md)。
2. **找任务所在行。** 先查[共享任务看板](architecture/board.md)中的负责人和冲突范围。修改前执行 `cargo xtask architecture --for <包名或路径>`，读[根规则](../AGENTS.md)和查询列出的局部说明，完成[开工前检查](architecture/parallel.md#开工前检查)。要改跨层数据，先查[格式、缓存与失效](architecture/contracts.md)。需要多人分工时看[任务卡与六组示例](architecture/parallel.md)。
3. **判断变更影响。** 查[原有问题与历史证据](architecture/review.md)、[取舍和未来计算图](adr/2026-12-31-boundaries.md)、[本轮调整和剩余限制](architecture/changes.md)以及[实测验收](architecture/validation.md)。构建、测试和回放命令见[开发说明](development.md)。

~~~mermaid
flowchart TB
    User["用户操作"] --> UI["Studio 画布、表单、结果"]
    UI -->|"Action / RunControl"| S["Core 引擎线程和项目会话"]
    UI -->|"可见控件与实际回执"| Coach["可选教学覆盖层"]
    S -->|"进度、回执、工作区"| UI
    S --> Plan["已检查的图、选中出口、项目绑定"]
    Plan -->|"请求、分支、实例"| C["Compute 计算与复用"]
    CLI["Compute CLI"] --> C
    C --> K["CPU 统计内核"]
    C --> W["受限 Wasm 表格插件"]
    C --> L["Language 分段、分批和向量缓存"]
    L -. "Neural 协议 2" .-> I["Infer 进程"]
    I -. "带行序、精度和设备身份的结果" .-> L
    I --> B["RTen、专用 CPU、Vulkan、可选 ORT"]
    L --> V["Semantic 向量和研究分析"]
    C -->|"表、指标、来源和执行记录"| R["Core 归档与发布"]
    S -. "导入和编辑" .-> P["项目清单、SQLite、运行目录"]
    R -. "提交" .-> P
    P -. "历史证据" .-> S
    R --> F["Files 图、表、报告"]
    CLI --> F
~~~

### 按任务进入源码

|要做的事|主要写入点|第一个独立检查|
|---|---|---|
|项目、导入、工作台命令|[Studio](../apps/native/AGENTS.md) 的 `ingest`、`shell/tasks` 和 [Core](../crates/textflow-core/AGENTS.md) 的 `engine/action`、`native/corpus`|`cargo test --locked -p textflow-studio --features capture shell::`，Core 的 `engine::`|
|画布、端口、参数和新节点|[节点族和增量开发](node-catalog-schema.md)、[真实节点清单](node-audit/current/README.md)、[计划和作用域](../crates/textflow-core/src/native/pipeline/AGENTS.md)|`cargo test --locked -p textflow-core --test table_contract --test target_planning`|
|清洗、规则、关键词、分析和图调度|[Compute](../crates/textflow-compute/AGENTS.md) 的 `prepare`、`branches`、`passes`、`projection`。词项窗口、稀疏相似度与线程池在 [Kernels](../crates/textflow-kernels/AGENTS.md)|`cargo test --locked -p textflow-kernels -p textflow-compute --lib`，多实例另跑 `analysis_passes`|
|模型、协议、缓存、语义算法|模型来源在 [Models](../crates/textflow-models/AGENTS.md)，消息在 [Neural](../crates/textflow-neural/AGENTS.md)，组批、子进程和复用见 [Language](../crates/textflow-language/AGENTS.md)，向量到指标见 [Semantic](../crates/textflow-semantic/AGENTS.md)|`cargo test --locked -p textflow-neural -p textflow-models -p textflow-language -p textflow-semantic`|
|推理内核、分桶和设备|[Infer](../crates/textflow-infer/AGENTS.md) 的 `backend`、`schedule`、`specialized`。仅改变物理层时，保持逻辑批次、精度、模型指纹和行序|`cargo test --locked -p textflow-infer`，再用只读模型库跑真实后端|
|保存、历史、兼容和复现|[存储](../crates/textflow-core/src/native/AGENTS.md)、[归档身份](../crates/textflow-core/src/archive.rs)、[只读投影](../crates/textflow-core/src/repository.rs)。写入同一项目先经过工作区锁|`cargo test --locked -p textflow-core --test composition`，跨版本用 `archive_probe`|
|表、词云、交互图和文件|[Files](../crates/textflow-files/AGENTS.md) 拥有导出格式和场景，Core 负责选表、度量和归档，`apps/native/src/results` 负责屏幕交互|`cargo test --locked -p textflow-files`，核对实际文件内容及来源|
|练习、定位与首用|[Coach](../apps/native/src/coach/AGENTS.md) 和[首用设计](first-use-design.md)。普通项目功能先脱离引导验收|`cargo xtask smoke --opening-only` 与相关练习回放，检查宽窄窗口|
|扩展、依赖和交付|[Wasm 宿主](../crates/textflow-wasm/AGENTS.md)、[插件 SDK](wasm.md)、[编排工具](../tools/xtask/AGENTS.md)、[分发校验](../tools/native-dist/AGENTS.md)|`cargo xtask architecture`、`cargo xtask test-tools`，其余见[开发说明](development.md)|

### 一次运行经过哪些边界

1. **编辑与提交。** 工作台维护未保存的图。普通按钮、快捷键和搜索命令使用相同的编辑操作。前台任务交给引擎线程，界面只在对应保存成功且项目和图仍一致时接续运行。中断、拒绝、已写入后失败、连接丢失分别处理。教学读取同一运行的结果。
2. **编译与绑定。** `Workflow` 保存真实节点，`CheckedGraph` 校验拓扑，`Plan::compile` 生成当前作用域内的路由、分析批次和结果绑定。预览和执行共用出口规则。运行时重新核验画布、外部输入、历史制品和审批。画布位置与折叠状态不会改变计算语义。
3. **调度与物理执行。** Compute 先排除已命中的计算，再按尚需执行的消费者决定是否共享词项矩阵。Language 保留逻辑批次，推理程序按词元和设备限制安排实际工作。只在合适的边界上共享只读数据或重用工作缓冲。时间、命中和输出实例随实际运行记录。
4. **发布与核对。** 文本图和纯表图都通过 `RunRecord::stage` 形成记录。可识别的局部失败仅重建独立目标，部分结果需确认再生成整份报告。完成记录关联具体节点、结果键、快照及证据。从历史表重导出不会借用当前表。查看详细例子可沿[四条操作路径](architecture/review.md#四条实际操作)逐步追踪。

## 原生扩展和项目升级

- 项目管理层在暂存目录中[迁移旧项目](migration.md)，核对清单、语料、数据库和文件引用后发布独立副本。
- [textflow-wasm](../crates/textflow-wasm/src/lib.rs) 隔离表格扩展，Studio 维护本机模块和启用状态，Compute 只加载显式提供的文件。图及复算请求只保存内容标识和参数。见 [Rust SDK 与接口限制](wasm.md)。
- [九种无模型关键词方法](yake.md)和[正则兼容层](regex.md) 在 Compute 原生库中执行。普通正则优先走线性匹配路径。关键词算法按节点配置，支持多分支和自动选择。

## 进程和运行方式

- Studio 直接调用 Rust 库编辑项目、运行工作流、保存批次和导出文件。[Cargo.toml](../Cargo.toml) 将控件库与 D3D11 渲染补丁固定到同一提交。TextFlow Studio 使用 [GPUI Liquid Glass 0.3.2](https://github.com/tylevnovik/gpui-liquid-glass/tree/34838d6f023d0088ae89738b047e981b3a6bd8de)。UI 库的排行条、对话框和原生输入配合工作台的表格、节点画布和可选中图表。
- [本机语义分析](semantic.md)从原始文本、过滤词项和文献元数据生成模型输入。CPU 后端在缓存未命中时启动独立的 Rust 推理程序。Vulkan 后端先通过可取消的子进程确定设备与内核，只有缓存未命中才校验并加载权重。设备型号、驱动版本和子组算术能力与内核一起区分向量缓存。输入与结果走本机有界消息，协调线程在等待时可以响应取消。安装来源、文件摘要与目录由[模型中心](model-center.md)管理。设计理由见[架构决策](adr/2026-12-26-semantic-runtime.md)。
- 工作流只通过 Rust 本机执行。历史记录保留原有算法和执行标记。未标注 `rust-v1` 的旧流程运行前需要确认，用户可在工作流设置中另存为原生副本。旧 Python 插件不能执行，需要用内置节点替代或改写为 Wasm 表格插件。
- 独立工具读取本地表格、文档、请求对象或请求快照，输出文件或 JSON。常规计算可独立于桌面工作区运行。语义任务与 Studio 共用用户模型库，各自从程序旁的 `bundled-models/` 读取内置模型。见[使用方法](compute.md)。

## 交互和任务

GPUI 拥有视图、焦点、表单和工作流草稿。`engine::Engine` 运行单独的命令线程，保留项目来源、可丢弃的缓存和请求的取消状态。每个请求单独接收进度和最终响应。计算和文件读写在后台完成。未保存的工作流会阻止切换项目。运行会先保存工作流草稿，保存失败时不继续。

[操作精灵](native-start.md#悬浮球和点选解释)是 GPUI 窗口内的覆盖层，11 个主页面共用悬浮球和卡片。首次打开时，开屏导览先说明软件名、材料和用途，再指向现有导航。用户选择案例以后才开始实际操作。翻页无需打开项目或执行分析。可以跳过、重看，也能点“认识本页”单独查看当前页面。介绍偏好和练习进度保存在本机，按项目标识区分各条练习。F2 可找回隐藏的精灵球，在主界面查操作和练习，在表单中查字段。

示例提供资料、问题和练习。工作台沿用通用页面、控件、节点、执行请求、结果表和项目格式。需要扩展工作台时，关闭精灵也应能独立使用新增功能。查法条和三套搭建练习分别由用户确认创建空白项目。查法条使用 `consumer.csv` 的 `text` 列，三套搭建练习用普通文件预览和字段映射拼接标题与条文。查看参考项目时，用户在“全部项目”打开实际选中的现有项目。从示例转入个人资料练习时，先处理临时统计、导入预览和工作流修改，再由用户确认创建独立空项目。

精灵根据可见控件的位置提示下一步。用户通过原控件或快捷键编辑、运行和确认，可随时取消、撤销、换页。点悬浮球收起引导时，当前项目、表单输入和草稿留在原处。Esc 仍可关闭当前表单、退出语境或取消连线。进度取自实际预览、词表、画布、所选结果和运行记录。搭建练习按导出回执核对运行编号、目标表、行数和文件，完整的 CSV 或 XLSX 任一种即可。

讲解、提示和用户操作由不同的状态驱动。开屏的阅读进度只影响精灵，翻页不切换真实页面。`coach/orb/pointer.rs` 从可见的精灵球移动到已测量的目标，暂停后可继续或重播。目标变化时按新位置重新计算，减弱动效时直接标出位置。指针只参与绘制，不能发送输入事件。案例的讲解与提示见 `coach/short/guide.rs`，导出确认和迁移见 `coach/short/transfer.rs`。分阶段原则见[首次使用设计](first-use-design.md)。

精灵卡片、表单、节点库及文件窗口通过 `widgets/surfaces.rs` 使用组件库的 `surfaces::panel`、外观和阴影。玻璃按钮用 `ActionButton`，按下、释放、悬停与键盘焦点由库处理。文档和主工作区按材质使用 `CARD_RADIUS` 与 `PANE_RADIUS`。画布的接缝为直边，露出的右下角按主工作区半径留出空间。文字回退和正文层级见 `widgets.rs`，不使用额外的边缘纹理或第二层玻璃描边。

工作流调用方可显式传入 `require_dictionary_from_run`，值为同一项目的已完成运行编号。引擎在事务内先生成请求快照，核对词表版本与实际规则摘要，一致后再执行。校验失败时临时目录会回收，已有运行记录保持原样。精灵不自动添加这个条件。第二次运行仍按用户的工作流执行，完成后精灵对照两次记录中的词表版本、摘要和参数，判断能否用来解释本次改动。

Windows 上其他程序短暂占用工作区索引时，原子替换操作会在 10、20、40、80 毫秒后重试，始终复用已刷写的临时文件。若始终无法替换，返回原来的错误并保留旧文件。重试不重复提交数据库事务。

工作区快照由 `Arc` 共享。结果首屏只取预览，表格以可见索引驱动虚拟列表。后台筛选任务在新查询到来时失效。大型、结构固定的表直接从 JSON 解码成字典编码列，聚合图与筛选共用字段。用户打开某行时再还原对象。稀疏字段、嵌套对象和有序结构不一致的 JSON 使用通用读取。列选择器扫描已加载记录，列宽与可显示数量随窗口调整。

`workflow::Workflow` 对应持久化的图。`native/pipeline/plan` 校验端口、拓扑与节点参数，将连线翻译成计算请求。`textflow-compute` 只接收文档、规则、选项、路由及可选的进度、缓存、取消接口。执行器不读取窗口或平台偏好。[原生引擎说明](native-engine.md)介绍优化条件和复算方法。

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

新增历史表把实体身份与压缩内容、预览、可选的来源索引分别绑定。查证按需检查实际读取的成员，原文另外保留摘要。已打开项目只缓存一份按清单字节校验的归档索引，界面选择列式读取时若遇到变长列，直接用同一次查询的压缩字节还原行。旧项目保留原有读法及可用的证据检查，不能靠重算补写旧摘要。

同一张词项表可同时服务词频、旧算法和短语排名。仅在保留词序、自动追加组合且有关键词分支排除追加项时，查证才需要按文档记住原始词项的范围。`keyword_prefixes` 记录每个流的快照版本、行数、压缩大小与未压缩内容的 SHA-256。文件按词项表行序存放小端 `u64` 长度，不复制语料。旧记录缺少标记时沿用原词项表。新快照损坏时只阻止依赖它的查证。

工作区写入持有文件锁。项目变更在 SQLite 即时事务内完成，提交时记录待发布的元数据。通过临时文件替换项目清单后清除待发布标记。中断后再次打开时根据 `schema_meta.native_pending_v1` 恢复。文件锁和事务降低多写入者竞争，不提供多用户同步或数据库之外的完整崩溃回滚。外部应用修改 v2 文件前应关闭 Studio。

发行程序从同目录的 `resources/` 加载 `native-catalog.json`、`coach/` 和 `bundled_sample_workspace/`。开始练习后，用户在“新建项目”中给空项目命名。练习进度按项目标识保存。导入文件、另存文件和选择目录共用应用内文件浏览器。导入语料时可在“示例数据”中选取 `coach/` 里的 CSV，核对映射并确认导入后才写入文档。开发构建可使用仓库根目录下的 `resources/`。`TEXTFLOW_NATIVE_RESOURCES` 可显式指定该资源目录。教学模板采用 `sqlite-delta-v1` 格式。仅当工作区不存在 `projects/` 时，程序才在暂存目录还原并检查教学项目，成功后整体发布。已有工作区不会重新填充示例。

模型查找与教学模板恢复独立。`textflow-models` 优先检查用户模型库中对应编号的目录。该目录不存在时，从程序旁的 `bundled-models/<编号>/` 读取清单列出的文件。语义模型需要 `config.json`、`tokenizer.json` 与 `model.onnx`，[语音模型](tts.md)需要 LVD、拼音权重与拼音转换模块。程序只读这些内置文件，不向工作区复制或写入安装记录。推理时按固定清单校验载入的字节。`TEXTFLOW_MODEL_DIR` 与界面中的位置选择只改变用户库。

导入项目包时校验成员路径和项目结构，分配新项目标识。操作敏感语料前应检查备份、日志、快照和导出是否包含不应共享的内容。

## 构建与扩展

- `textflow.config.json` 是版本来源。`cargo xtask build` 默认在 `dist/native/` 生成 Windows x64 Studio 便携 ZIP 和 `SHA256SUMS`。安装程序和独立 Compute ZIP 分别按明确请求生成。Studio 自带 Compute。每个包都提供推理程序、校验过的 11 个模型、`bundled-models.json` 和 `model-licenses/`。模型权重不入源码库。可选加速库由用户另行安装。
- `graph/catalog.rs` 按用途组织节点。`forms/library.rs` 维护搜索、分组和当前选择，展示节点用途、输入输出和内置示例。浏览不改动草稿，点“添加到画布”或按 Enter、Ctrl+Enter 才会添加节点。新建语义方案和独立模型节点读取“设置 → 本机计算 → 推理引擎”的偏好，已有节点保留原配置。
- `native_index::register_nodes` 合并静态目录、语义节点、文档节点和视图。经过分层参数和重复标识检查后，工作区再加入启用的 Wasm 插件。内置数量和逐项覆盖看[生成清单](node-audit/current/README.md)，修改方式看[节点目录](node-catalog-schema.md)和[工作流运行时](workflow-runtime.md)。
- 运行 `cargo xtask test-workflows` 检查工作流。用 `cargo xtask smoke` 验证窗口操作与真实项目读写。安装验证和运行环境见[开发说明](development.md)。
