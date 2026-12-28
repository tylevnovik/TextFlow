# TextFlow Studio 更新记录

## [v0.4.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.4.0) · 离线模型与操作精灵

2026-12-28 · Windows x64。完整解压 Studio 便携包后运行 `textflow-studio.exe`。

- Windows 默认提供 Studio 便携版和 SHA256SUMS。随包提供[八个本地模型](docs/model-center.md)，直接从程序目录读取，经 SHA-256 校验后在 CPU 上运行。用户模型库、离线导入和加速包仍可选用。
- [液态玻璃悬浮球](docs/native-start.md#悬浮球和点选解释)可拖动，自动记住位置，展开时保持画布大小。按 Shift+F1 点选控件、单元格、节点或端口查看解释。用“带我去”定位设置，核对后再让精灵执行操作。
- 首次启动显示[操作精灵](docs/tutorial-samples.md)。三个练习都从空项目开始，可以亲手操作、让精灵完成当前步或连续演示。导入、词表、编排、运行、查原文、改参对照和导出使用真实工作区。三个完整参考项目保留在项目列表。
- 新建项目默认不添加文档、词表规则或工作流节点。可选基础工作流，或让精灵带着分析自己的文件。八个进阶练习覆盖语料视图、快速统计、词表、复核、归档、对照实验、语义分析和资源设置。
- 按 F2 查找操作、节点和参数。可以用常见问句查找，让精灵预填数字、开关或下拉选项，在表单里按 F2 查找字段。使用原生控件显示进度、折叠参考项目、定位实际操作位置和调整参数。

- 重新整理[工作流节点设置](docs/workflow-parameters.md)。分析参数优先显示，名称、启停与上下游单列。支持数字微调、恢复默认、按算法切换选项和 F1 上下文帮助。字段、分组、指定文档和分表可以搜索选择。多条件筛选、词表规则、元数据映射和语料切分可以逐行编辑。
- 增加分词模式、抽样与切分策略、计数门槛、选词排序、关键词候选与汇总、聚类和主题迭代、网络分析、语义阈值和导出选项。修复部分小数被当成整数校验、关闭词库后仍影响中文切词和机构分隔符无法替换的问题。
- 工作流小地图支持拖动视框、滚轮平移和拖动顶端横条移动面板。修正圆角面板与视框边缘重叠的问题。

- 新增[资源监控与内存预估](docs/resources.md)。Ctrl+Shift+M 查看 CPU、进程工作集、系统可用内存和工作流预估，直接设置系统预留量。自动线程上限从 6 提升至 16。内存紧张时优先选择能容纳的最高并行度，仍不足时停止并提示原因。运行记录和 Compute 都可核对当次预估与决策。

- Studio 与 Compute 新增[并行 RTen 和专用 CPU 推理](docs/cpu-inference.md)，覆盖模型中心的八个模型。中文 BGE Small 和 MiniLM XNLI 的 FP32 版本还可选运行时 INT8 量化。默认仍用 RTen，运行详情记录实际引擎、权重与计算精度。不同引擎的向量缓存分别保存。

- “关键词提取”和“快速统计”新增 TextRank、PositionRank、TopicRank、MultipartiteRank、RAKE、C-Value 与 NC-Value。保留旧流程的默认方法与自动选择条件。七种新增算法可用原文间隔阻止短语跨标点或被过滤的连接词拼接。
- “语义分析 → 关键词”新增 EmbedRank，KeyBERT 和 EmbedRank 都可开启 MMR 去冗余。运行记录和导出保留方法与相关性权重，结果分列显示相关性和 MMR 选择分。
- 关键词结果支持 Ctrl+E 核对多词短语的起止词序和原文。语义关键词按所属文档查证。文档相似度新增 Jaccard、Dice，修复余弦阈值为 1 时漏掉相同向量的情况。
- 增加[关键词选型指南](docs/yake.md)、[真实语料评测](docs/benchmark-keywords.md)、多分支复算与桌面交互回归。新增算法无需 Python。

## [v0.3.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.3.0) · Rust 原生版

2026-12-26 · Windows x64。旧版项目请先[备份并迁移](docs/migration.md)。

- 统一为 Rust / GPUI 桌面、独立 Compute 和按需调用的推理程序。Windows x64 提供安装程序、便携包、独立命令行包和完整性校验文件。
- 修复长下拉菜单展开时选中值突然跳动或淡出的现象。桌面端与 D3D11 渲染器一起升级到 [GPUI Liquid Glass v0.3.2](https://github.com/tylevnovik/gpui-liquid-glass/releases/tag/v0.3.2)，让靠近窗口边缘的菜单在分数缩放下保持稳定。逐帧回放覆盖选中行位置、取消、重开和键盘选择。
- 修复在项目概览、语料库打开全局查找等弹窗时背景位置变化的问题，避免被遮住的按钮继续显示提示。新增弹窗开关、叠加和拖放的布局回放。
- 加入语料筛选、字段映射、词表、图形工作流、对照实验和可追溯导出。支持执行计划编译、算子融合、线程池、预处理索引和增量复用。
- 以副本迁移旧项目，保留历史结果和复核信息。新增原生 YAKE、正则环视与分组替换、Rust/Wasm 表格插件和示例。
- 模型中心支持按需下载、离线导入、摘要校验和移除。默认使用 RTen，可选装 ORT 与 DirectML。向量可用于检索、去重、聚类、语义地图、主题和研究指标，另有重排、情感、实体、分类与立场分析。
- 统一开发、测试和发行使用的教学资源。退役的引擎、前端、旧构建及历史文档集中归档到 `deprecated/`。不再构建兼容版。

参阅[当前能力与迁移边界](docs/current-status.md)、[性能记录](docs/benchmark.md)和[推理评测](docs/benchmark-inference.md)。

## 已发布的历史版本

- [v0.2.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.2.0) · 2026-05-26。Tauri / React 工作台与 Python 引擎。需要在新版使用原有数据时，请先[备份并迁移项目](docs/migration.md)。
- [v0.1.1](https://github.com/tylevnovik/TextFlow/releases/tag/v0.1.1) · 2026-04-25。
- [v0.1.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.1.0) · 2026-04-22。
