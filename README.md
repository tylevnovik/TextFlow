# TextFlow Studio

TextFlow Studio 是一款在本机运行的文本分析工作台。导入论文、专利或访谈记录后，可以提取关键词、查找经常一起出现的词，也可以用本机模型按意思给文档分组。选中一条结果，就能回到原文核对。保存工作流后，下一批资料可以沿用同一套处理步骤。

[桌面入门](docs/native-start.md) · [命令行](docs/compute.md) · [迁移旧项目](docs/migration.md) · [模型中心](docs/model-center.md) · [文档索引](docs/README.md) · [GitHub Wiki](https://github.com/tylevnovik/TextFlow/wiki)

**[v0.4.6 · Windows x64](https://github.com/tylevnovik/TextFlow/releases/tag/v0.4.6)**　[下载 Studio 离线便携包](https://github.com/tylevnovik/TextFlow/releases/download/v0.4.6/TextFlow-Studio-0.4.6-windows-x64-portable.zip) · [SHA256SUMS](https://github.com/tylevnovik/TextFlow/releases/download/v0.4.6/SHA256SUMS)

**[本次更新](CHANGELOG.md)**　跟着开屏导览认识工作台，再用 63 条法条做第一次分析。精灵会指给你看该点哪里。你可以亲手查出“退货”出现了多少次、写在哪几条里，再对照原文。

> 从 [v0.2.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.2.0) 升级时，请先备份项目。打开原生版的“全部项目”，选择“迁移旧项目”，再核对[迁移报告](docs/migration.md)。

> **开始使用**　将 ZIP 完整解压到新文件夹，双击 `textflow-studio.exe`。计算引擎和 11 个模型已随包提供。升级后想看新导览，点精灵球里的“开屏导览”。隐藏了精灵球可以按 **F2** 找回。

## 选择使用方式

| 目的 | 从哪里开始 |
| --- | --- |
| 在桌面上探索数据 | **Studio** 使用 GPUI 和 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass)。Windows 10/11 x64 需要支持 Direct3D 11 的显卡。完整解压便携包后运行 `textflow-studio.exe` |
| 批量处理文件、复算历史结果 | **Compute** 已随 Studio 提供，可直接在解压目录运行。它与桌面端共用 Rust 分析库，能读取保存的 `request.json.gz`。[试算轨道交通条文](docs/compute.md#先试一份轨道交通文件) |
| 使用旧版项目 | 先备份，在“全部项目”中选择“迁移旧项目”。检查副本和[迁移报告](docs/migration.md)。旧 Python 插件需要换用内置节点或改写为 [Rust/Wasm 表格插件](docs/wasm.md) |

便携版无需另装 Python、Node.js 或 Rust。完整离线包中的模型、分词器和配置合计约 1.74 GB，直接从程序目录读取。换到无法联网的电脑时，带上完整压缩包即可。需要单独补齐文件时，见[模型中心](docs/model-center.md)。

## 先完成一次分析

第一次打开 Studio 时，点“认识 TextFlow”。从课程反馈、文献和商品评论看起，了解软件能帮你整理哪些文字、得到什么结果。随后，[操作精灵](docs/native-start.md#悬浮球和点选解释)在左侧导航栏指出放原文、保存步骤和查看结果的位置。按自己的速度翻页，点“显示全文”可以直接阅读，随时按 **Esc** 跳过。以后点精灵里的“开屏导览”可以重看。

[![TextFlow Studio 首次启动时的开屏导览](docs/screens/opening.png)](docs/native-start.md#第一次做分析)

末页可以点“了解其他工具”继续浏览，也可以点“开始案例”。跟着指针找到“新建项目”，亲手打开文件、选正文、检查分词，读完原文再导出统计表。精灵只指出位置，操作由你完成。做完后，试着[换一份材料独立分析](docs/first-analysis.md#自己再做一次)。点精灵里的“选择练习”，还能任选下列任务。

| 精灵里的入口 | 操作和要核对的内容 |
| --- | --- |
| 查法条里的“退货” | 在《消费者权益保护法》的 [63 条原文](docs/first-analysis.md#查法条里的退货)中查这个词，再从词频表打开语境，读两条全文，比较各自写明的退货条件 |
| 从头搭一个工作流 | 选“轨道交通”“电池回收”或“海绵城市”。从空白项目导入 18 条公开文件摘录，按[18 步练习](docs/tutorial-samples.md)搭建流程、比较两次运行，导出一张 CSV 或 Excel 表 |
| 看已搭好的参考项目 | 在“全部项目”打开对应的 [NASA 光学论文或专利项目](docs/examples.md)。先读题名，再按 **F5** 运行。试着[改变词对窗口](docs/native-tour.md)，检查命中次数和文档数怎么变 |
| 用自己的文件 | 在新项目里按 **Ctrl+I** 选择文件。跟着[个人资料的 14 步练习](docs/tutorial-samples.md#分析我自己的资料)核对正文、搭工作流、查原文并导出。示例资料和运行记录留在原项目 |

**练习用的就是平时的界面。** 精灵在原控件旁提示下一步，可以随时换页、撤销或用快捷键。点悬浮球收起卡片，当前项目和未提交的表单输入仍在原处。按 **F2** 选“练习”，还可以从[八个进阶工坊](docs/tutorial-samples.md#八个进阶工坊)挑一项继续。

平时按 **F2** 搜操作、节点和参数。可以问“怎么把标题和摘要拼成正文？”，或粘贴 `请把最小词频设置为 3`。选中参数后，“带我去”只定位，“帮我填入”可预填数字、开关或下拉选项。核对后点“应用修改”。[复制三种 F2 提问示例](docs/native-start.md#用-f2-提问和预填参数)

隐藏精灵球后按 **F2** 找回。想了解当前页面的控件，点“认识本页”。

点“指着问”或按 **Shift+F1** 查看控件说明。在表单输入框里，**Shift+F1** 解释当前字段，**F2** 查找其他字段。

按 **Ctrl+P** 搜索“结果 词频”或“节点 词频”，可在表格和工作流之间切换。按 **F1** 查看当前页面的离线指南。

## 点两个端口连线

节点左边是输入，右边是输出。点圆点或旁边的名称，再点另一端高亮的位置即可连接。比如把“构建网络”接到“网络指标”时，先从“网络节点表”接到“节点表输入”。第二条线可以反过来，从“边表输入”点回“网络边表”。

| 节点表、边表分别接入 | 条件路由的两个输入和五个输出 |
| --- | --- |
| ![两条线分别连接节点表和边表](docs/screens/network-ports.png) | ![条件路由为每个输入、输出显示独立端口](docs/screens/route-ports.png) |

按 **Esc** 取消，按 **Ctrl+Z** 撤销。按 **Shift+F1** 再点端口可查数据类型和相邻节点。原来的“从选中节点连线”菜单仍可使用。[连线与补齐切词步骤](docs/first-analysis.md#点击端口连线)

## 用条文做主题地图

新建项目时勾选“加入基础工作流和内置词表”，导入随包的 `example.csv`。将“摘要”列用作正文，核对 18 条轨道交通条文。进入工作流，选中“语料输入”，点“语义分析 → 主题地图 → 下一步”。保留 BGE Small 中文（FP32）、文档和 RTen，点“添加到工作流”，按 F5 运行。在“分析结果 → 语义地图”选相邻的两个点，回看条文，找出它们共同讨论的问题。

要换推理引擎，打开 **设置 → 本机计算 → 推理引擎**，或按 F2 搜“切换默认推理引擎”。新设置只影响新建的语义方案和独立模型节点。已有流程请在画布上双击对应的模型节点。清洗、分词和词频统计会自动优化。

同一份向量还可用于检索、查重和提取短语。批量处理可选[并行 RTen 或实验性专用 CPU 引擎](docs/cpu-inference.md)，均随程序提供。当前源码也支持在 Windows x64 试用 [Vulkan GPU](docs/semantic.md#vulkan-gpu)。默认使用 RTen CPU，仅 ONNX Runtime CPU 需要[单独安装 ort-cpu-x64](docs/model-center.md)。

[九种任务和操作步骤](docs/semantic.md) · [研究指标与解释边界](docs/semantic-research.md) · [真实模型与语料测试](docs/benchmark-inference.md)

## 常用操作

| 需求 | 入口 |
| --- | --- |
| 整理多个来源 | [逐文件核对](docs/first-analysis.md#导入语料前先核对记录数)分篇、字段、编号、正文和跳过数。问卷中相同的回答可保留为独立行 |
| 先看看选中语料的特点 | 筛选后试切前三篇，运行快速统计。可继续调整或把本批编号和统计参数[转为流程草稿](docs/first-analysis.md#从快速统计转入工作流) |
| 连接节点 | [点一个输入或输出圆点](docs/first-analysis.md#点击端口连线)，再点另一端。每个端口各有一个圆点和名称。按 Esc 取消，按 Shift+F1 再点圆点查看说明 |
| 查看工作流 | Home 查看全图，F 高亮上下游，L 自动整理，Ctrl+Z 撤销 |
| 添加一个节点 | 点“工作流 → 添加节点”。先看“常用”里的 6 项，或在顶部搜“分词”“词频”“Excel”。点左侧名称，看右侧的用途和输入输出示例，再点“添加到画布”或按 Enter |
| 调整流程参数 | 双击节点，按 F1 查看[当前节点的参数说明](docs/workflow-parameters.md)。从项目选择字段、文档和词表，直接编辑筛选条件、词表规则和分组权重 |
| 复跑正式流程 | 拖动右下角小地图的蓝框定位，在画布连接节点。Ctrl+K 检查流程，Ctrl+S 保存，F5 运行 |
| 确认能否跑完 | Ctrl+Shift+M 打开[资源监控](docs/resources.md)，查看当前工作流的内存预估、给系统预留空间、观察 CPU 和推理进程占用 |
| 解释处理过程 | 从词表查看规则命中，从节点追溯预览、缓存、批次和输入快照 |
| 在本机理解文本 | 文档、段落与句子向量，混合检索、重排、语义去重、聚类、地图、主题、关键词、情感、实体、自定义分类与立场识别 |
| 比较主题与机构 | 使用词频、文档和年度关系、共现网络、特征词、关键词、聚类、主题模型和机构统计 |
| 提交人工修改 | 在分析结果选择一行，提交复核。核对建议后再应用到项目 |
| 对照两张表 | 在词频、文档、年度或共现表按 Ctrl+D，按变化筛选，核对左右语境并导出 CSV |
| 比较不同参数 | 在画布选中预处理或分析节点，按 Ctrl+D 添加对照路径。需要分别保存多次运行时用对照实验 |
| 交付或复算 | 导出 CSV、XLSX、PNG 和离线 HTML。使用 Compute 重放保存的 `request.json.gz` |

原生版支持[正则环视与分组替换](docs/regex.md)和 [Rust/Wasm 表格插件](docs/wasm.md)。在设置中点“查看随包示例”即可试用词频占比。复算旧实验时，请查看[算法差异和限制](docs/current-status.md)。

## 从论文中提取关键词和术语

在“语料库 → 快速统计”中试选算法，或在“工作流 → 关键词提取”中保存参数、按 Ctrl+D 复制一条对照分支。按 Ctrl+E 能回看一条短语对应的词序范围和原文。

| 需求 | 可以先试 |
| --- | --- |
| 不运行神经模型，找出有代表性的词和短语 | [TF-IDF、YAKE](docs/yake.md) 或 [RAKE](docs/keywords-terms.md) |
| 关注文档开头、词语联系或主题覆盖 | [TextRank、PositionRank、TopicRank、MultipartiteRank](docs/keywords-graph.md) |
| 从整批资料中整理专业术语 | [C-Value、NC-Value](docs/keywords-terms.md)，在全库重新统计独立用法和上下文 |
| 避免前几名都在说同一件事 | 在“语义分析 → 关键词”选择 [KeyBERT 或 EmbedRank](docs/semantic.md#提取语义关键词减少同义重复)，开启 MMR 去冗余 |
| 只比较两篇文档用了哪些词 | 在相似度分析中选择 [Jaccard 或 Dice](docs/compute.md#同时提取关键词和比较文档)，同一词只计一次 |

[中英文关键词评测](docs/benchmark-keywords.md)对照了 1,000 篇中文和 500 篇英文摘要的参考词命中、去冗余效果、并行耗时和向量缓存，包含复现方法。

## 在命令行生成一份报告

在当前源码构建的 Studio 便携包中，`example.csv` 含 18 条交通法规摘录。完整解压，在解压目录打开 PowerShell。请为本次导出指定一个尚不存在的目录，例如 `study`。

```powershell
.\textflow-compute.exe --input example.csv --all --reports --export study
```

打开 `study\report.html` 查看摘要，用 `study\tables.xlsx` 核对数据。按默认的“标题＋摘要”统计，“轨道交通”有 21 次，分布在 10 条材料中。[对照只统计条文的版本](docs/compute.md#先试一份轨道交通文件)，看看文件名怎样影响结果。批量调用可用[词表会话](docs/compute.md#多次查询共用词表)复用同一份词表。[执行计划与复现](docs/native-engine.md)介绍了图编译、算子融合、并行和增量复用的条件。

## 从源码开发

Windows 开发环境需要 Git、Rust MSVC、Visual Studio C++ 构建工具、Windows SDK。Rust 版本和 WebAssembly 目标由 `rust-toolchain.toml` 固定。仓库工具由 Rust 编写，首次运行 `cargo xtask --help` 会按独立锁文件编译。生成安装程序时另需 NSIS 3。

```powershell
git clone https://github.com/tylevnovik/TextFlow.git
Set-Location TextFlow
cargo xtask config-check
cargo xtask dev
```

在仓库根目录执行常用验证与打包命令。图形回放需要可用的 Windows 桌面。

```powershell
cargo xtask lint
cargo xtask test-desktop
cargo xtask test-tools
cargo xtask test-workflows
cargo xtask smoke
cargo xtask build
cargo xtask test-package
```

`cargo xtask build` 默认在 `dist/native` 只生成 Studio 便携 ZIP 和 `SHA256SUMS`。便携包包含 Compute、推理程序和 11 个校验过的模型。只有明确需要时才用 `--installer` 加打 Windows 安装版或用 `--standalone-compute` 加打独立 Compute ZIP，详见[Windows 分发](docs/development.md#windows-分发)。模型权重不进入源码库，加速包、个人工作区和开发用归档目录不进入发行物。仅编译命令行和推理程序用 `cargo xtask build-compute`。直接开发运行或只编译时，可从模型中心离线导入所需模型。

版本由 [textflow.config.json](textflow.config.json) 管理。旧前端、Python 引擎和历史文档保存在 [deprecated/](deprecated/README.md)，已退出构建、测试和发行流程。

[开发、构建与验证](docs/development.md) · [架构与维护入口](docs/architecture.md) · [项目看板](docs/architecture/board.md) · [并行开发](docs/architecture/parallel.md) · [计算性能](docs/benchmark.md) · [版本记录](CHANGELOG.md) · [TextFlow Studio Source-Available License](LICENSE)
