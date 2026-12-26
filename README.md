# TextFlow Studio

TextFlow 是本地运行的文本预处理和文本挖掘工作台。把论文、专利、访谈记录或其他文本导入项目，配置词表与处理流程，核对结果、追溯规则并导出分析报告。

桌面端使用 Rust 和 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass)。Windows x64 版使用同一套原生界面和本地计算引擎，可安装或直接解压运行，无需另配运行环境。

![从项目概览查看年度分布、高频词、处理步骤和最近运行](docs/screens/home.png)

[图解案例 · 同一对词，为什么多了 799 次共现？](docs/native-tour.md) 打开教学项目，添加一组对照，循着两张表里的差值找到对应文档。

## 从摘要到主题地图

在[模型中心](docs/model-center.md)选择中文 BGE 或多语言 E5。进入工作流，点“语义分析 → 主题地图”，确认输入和模型，按 F5 运行。可以从图上的点回到文献，也可以复用这些向量检索、查重和提取短语。模型按需下载或离线导入。默认使用 Rust CPU 引擎 RTen，Windows x64 可选装 ORT CPU 与 DirectML。

![同一组教学摘要的语义地图和文献列表](docs/screens/semantic-map.png)

[九种任务和操作步骤](docs/semantic.md) · [研究指标与解释边界](docs/semantic-research.md) · [真实模型与语料测试](docs/benchmark-inference.md)

## 先完成一次分析

1. 在构建产物中选择 `TextFlow-Studio-<版本>-windows-x64-setup.exe`。便携版请先完整解压。
2. 首次打开空工作区会得到三个使用合成数据的教学项目。打开其中一个，按 F5，在结果页选择“词频统计”或“词项与文档”。选中词项后按 Ctrl+E，核对原文和每次命中的上下文。
3. 按 Ctrl+P 输入“结果 词频”或“节点 词频”，可以直接跳到表格和流程中的对应位置。进入“运行记录”，查看执行计划、各阶段耗时、节点预览、日志和文件。用自己的数据时，按 Ctrl+N 新建项目，按 Ctrl+I 导入，也可以将文件拖入概览或语料库。

操作时按 F1 查看当前页面的离线指南，可以搜索“共现 窗口”“乱码”“线程”等关键词，或复制命令行示例。

也可单独解压 TextFlow Compute，运行 `textflow-compute.exe --input example.csv --all --reports --export study`。批量调用时，[词表会话](docs/compute.md#多次查询共用词表)支持加载一次并按摘要引用，省去每次重发和编译大型词表的开销。

[桌面使用说明](docs/native-start.md) · [命令行示例](docs/compute.md) · [计算与复现](docs/native-engine.md) · [测试与性能记录](docs/benchmark.md)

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

新流程默认使用 Rust。先备份早期项目，再从“全部项目”选择[迁移旧项目](docs/migration.md)。程序会创建独立副本并生成报告。原生版支持 [YAKE 和 TF-IDF](docs/yake.md)、[正则环视与分组替换](docs/regex.md)及 [Rust/Wasm 表格插件](docs/wasm.md)。在设置中点“查看随包示例”即可试用词频占比。

迁移时会列出需要复核或替换的节点。历史结果可保留，重新执行前请先查看[迁移边界](docs/current-status.md)。

## 从源码开发

Windows 开发环境需要 Git、Rust MSVC、Visual Studio C++ 构建工具、Windows SDK 和 Bun 1.3.14。Rust 版本和 WebAssembly 目标由 `rust-toolchain.toml` 固定。Bun 只运行仓库脚本，不需要安装前端依赖。生成安装程序时另需 NSIS 3。

```powershell
bun run config:check
bun run dev
```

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

版本由 `textflow.config.json` 管理。更改后执行 `bun run config:sync` 并核对锁文件。

[开发、构建与验证](docs/development.md) · [架构](docs/architecture.md) · [文档索引](docs/README.md) · [版本记录](CHANGELOG.md) · [许可证](LICENSE)
