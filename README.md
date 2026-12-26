# TextFlow Studio

TextFlow 是一款用 Rust 编写的本地文本分析工作台。把论文、专利或访谈记录导入项目，在画布上连接清洗、分词、统计和语义分析节点。选中一条结果，就能回到原文核对上下文、词表规则和运行参数。

[桌面入门](docs/native-start.md) · [命令行](docs/compute.md) · [迁移旧项目](docs/migration.md) · [模型中心](docs/model-center.md) · [文档索引](docs/README.md) · [GitHub Wiki](https://github.com/tylevnovik/TextFlow/wiki)

**[v0.3.0 · Windows x64](https://github.com/tylevnovik/TextFlow/releases/tag/v0.3.0)**　[Studio 安装程序](https://github.com/tylevnovik/TextFlow/releases/download/v0.3.0/TextFlow-Studio-0.3.0-windows-x64-setup.exe) · [Studio 便携包](https://github.com/tylevnovik/TextFlow/releases/download/v0.3.0/TextFlow-Studio-0.3.0-windows-x64-portable.zip) · [Compute 命令行](https://github.com/tylevnovik/TextFlow/releases/download/v0.3.0/TextFlow-Compute-0.3.0-windows-x64.zip) · [SHA256SUMS](https://github.com/tylevnovik/TextFlow/releases/download/v0.3.0/SHA256SUMS)

> 从 [v0.2.0](https://github.com/tylevnovik/TextFlow/releases/tag/v0.2.0) 升级时，请先备份项目。打开原生版的“全部项目”，选择“迁移旧项目”，再核对[迁移报告](docs/migration.md)。

![从项目概览查看年度分布、高频词、处理步骤和最近运行](docs/screens/home.png)

[图解案例 · 同一对词，为什么多了 799 次共现？](docs/native-tour.md) 把窗口宽度从 5 改到 11，命中次数从 536 增至 1,335，命中文档始终是 134 篇。跟着截图复算，再回到原文看看哪些窗口多算了一次。

## 选择使用方式

| 目的 | 从哪里开始 |
| --- | --- |
| 在桌面上探索数据 | **Studio** 使用 GPUI 和 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass)。Windows 10/11 x64 需要支持 Direct3D 11 的显卡。选择安装程序，或完整解压便携包后运行 `textflow-studio.exe` |
| 批量处理文件、复算历史结果 | **Compute** 可独立解压运行。它与桌面端共用 Rust 分析库，能读取保存的 `request.json.gz`。[试跑两篇文档](docs/compute.md#先试两篇文档) |
| 使用旧版项目 | 先备份，在“全部项目”中选择“迁移旧项目”。检查副本和[迁移报告](docs/migration.md)。旧 Python 插件需要换用内置节点或改写为 [Rust/Wasm 表格插件](docs/wasm.md) |

安装和便携运行都无需另装 Python、Node.js 或 Rust。普通文本分析可以离线完成。语义分析由随包的 `textflow-infer.exe` 在本机运行，模型单独下载或离线导入。

## 先完成一次分析

1. 首次启动时，如果工作区还没有项目目录，Studio 会准备[三个合成数据教学项目](docs/examples.md)。打开示例 01，按 **F5** 运行。
2. 在“分析结果”选择“词频统计”。选中一个词，按 **Ctrl+E** 查语境。进入“运行记录”，查看输入快照、执行计划、节点耗时和导出文件。
3. 按 **Ctrl+N** 新建自己的项目。按 **Ctrl+I** 导入文件，也可以将文件拖到项目概览或语料库。预览字段映射后再确认导入。

按 **Ctrl+P** 搜索“结果 词频”或“节点 词频”，可在表格和工作流之间切换。按 **F1** 查看当前页面的离线指南。

## 从摘要到主题地图

在[模型中心](docs/model-center.md)选择中文 BGE 或多语言 E5。进入工作流，点“语义分析 → 主题地图”，确认输入和模型，按 F5 运行。从图上的点可以回到文献，也可以复用这些向量检索、查重和提取短语。默认使用 Rust CPU 推理引擎 RTen，Windows x64 可选装 ONNX Runtime CPU 与 DirectML。

![同一组教学摘要的语义地图和文献列表](docs/screens/semantic-map.png)

[九种任务和操作步骤](docs/semantic.md) · [研究指标与解释边界](docs/semantic-research.md) · [真实模型与语料测试](docs/benchmark-inference.md)

## 常用操作

| 需求 | 入口 |
| --- | --- |
| 整理多个来源 | 用 TXT、CSV/TSV、XLS/XLSX、JSON/JSONL 导入器逐文件设置编码、分隔符、工作表和表头，预览映射后拼接正文 |
| 先看看选中语料的特点 | 筛选后运行快速统计，或点“设为流程输入”把本批编号固定到草稿 |
| 查看工作流 | Home 查看全图，F 高亮上下游，L 自动整理，Ctrl+Z 撤销 |
| 复跑正式流程 | 在画布配置节点、端口和参数。Ctrl+K 检查原生流程，Ctrl+S 保存，F5 运行 |
| 解释处理过程 | 从词表查看规则命中，从节点追溯预览、缓存、批次和输入快照 |
| 在本机理解文本 | 文档、段落与句子向量，混合检索、重排、语义去重、聚类、地图、主题、关键词、情感、实体、自定义分类与立场识别 |
| 比较主题与机构 | 使用词频、文档和年度关系、共现网络、特征词、关键词、聚类、主题模型和机构统计 |
| 提交人工修改 | 在分析结果选择一行，提交复核。核对建议后再应用到项目 |
| 对照两张表 | 在词频、文档、年度或共现表按 Ctrl+D，按变化筛选，核对左右语境并导出 CSV |
| 比较不同参数 | 在画布选中预处理或分析节点，按 Ctrl+D 添加对照路径。需要分别保存多次运行时用对照实验 |
| 交付或复算 | 导出 CSV、XLSX、PNG 和离线 HTML。使用 Compute 重放保存的 `request.json.gz` |

原生版支持 [YAKE 和 TF-IDF](docs/yake.md)、[正则环视与分组替换](docs/regex.md)和 [Rust/Wasm 表格插件](docs/wasm.md)。在设置中点“查看随包示例”即可试用词频占比。复算旧实验时，请查看[算法差异和限制](docs/current-status.md)。

## 在命令行生成一份报告

完整解压 Compute 包，在解压目录打开 PowerShell。下面的命令会处理随包的 18 篇合成文本，输出目录 `study` 必须尚不存在。

```powershell
.\textflow-compute.exe --input example.csv --all --reports --export study
```

打开 `study\report.html` 查看摘要，用 `study\tables.xlsx` 核对数据。批量调用可用[词表会话](docs/compute.md#多次查询共用词表)复用同一份词表。[执行计划与复现](docs/native-engine.md)介绍了图编译、算子融合、并行和增量复用的条件。

## 从源码开发

Windows 开发环境需要 Git、Rust MSVC、Visual Studio C++ 构建工具、Windows SDK 和 Bun 1.3.14。Rust 版本和 WebAssembly 目标由 `rust-toolchain.toml` 固定。Bun 只运行仓库脚本，不需要安装前端依赖。生成安装程序时另需 NSIS 3。

```powershell
git clone https://github.com/tylevnovik/TextFlow.git
Set-Location TextFlow
bun run config:check
bun run dev
```

在仓库根目录执行常用验证与打包命令。图形回放需要可用的 Windows 桌面。

```powershell
bun run lint
bun run test:desktop
bun run test:tools
bun run test:workflows
bun run smoke:desktop:real
bun run build
bun run test:package
```

`bun run build` 在 `dist/native` 生成一份安装程序、一个 Studio 便携包、一个独立 Compute 压缩包和 `SHA256SUMS`。只构建命令行和推理程序可用 `bun run build:compute`。模型、加速包、个人工作区和开发用归档目录均不进入发行物。

版本由 [textflow.config.json](textflow.config.json) 管理。旧前端、Python 引擎和历史文档保存在 [deprecated/](deprecated/README.md)，已退出构建、测试和发行流程。

[开发、构建与验证](docs/development.md) · [架构](docs/architecture.md) · [计算性能](docs/benchmark.md) · [版本记录](CHANGELOG.md) · [TextFlow Studio Source-Available License](LICENSE)
