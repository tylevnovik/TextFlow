# 产品范围与验证入口

TextFlow 在本机完成文本预处理、统计挖掘和语义分析。Windows x64 用户可以在 [Studio 桌面端](native-start.md)编辑项目，也可以用 [Compute 命令行](compute.md)批处理文件或重放已保存的计算请求。两者共用 Rust 分析库。完整包提供 10 个模型，统计和语义分析均可离线运行。

项目保留原始语料、映射方案、词表、工作流、结果和运行记录。分享项目包或请求快照前，请检查其中的原文、元数据与词表。

| 任务 | 桌面入口及数据 | 主要验证入口 |
| --- | --- | --- |
| 管理项目 | 创建、打开、复制、删除、模板、项目包和最近访问 | `textflow-core/tests/standalone.rs`，安装验证 |
| [迁移旧项目](migration.md) | 全部项目 → 迁移旧项目，核对副本、历史记录和迁移报告 | `textflow-core/tests/migration.rs`，迁移报告与历史产物对照 |
| 汇集语料 | TXT、CSV/TSV、XLS/XLSX、JSON/JSONL，来源规格、元数据与别名、多字段正文、预览、视图 | `textflow-files`，`textflow-core/src/native/corpus`，导入回放 |
| 清洗与分词 | 清洗、[正则规则与替换](regex.md)、规范化、短语保护、切词、停用词、同义词、标准词、排除和规则命中 | `textflow-compute` 的预处理与增量测试，项目生命周期 |
| 管理词表 | 集合与分表、按类型编辑、启停、批量处理、导入导出、审计 | `textflow-core` 的词表和审计测试，语料与词表回放 |
| 配置并执行 | 编辑节点和连线、调参、预检、运行、取消、进度和增量复用 | `textflow-core/tests/native_samples.rs`，工作流回放 |
| 查看统计 | 词频、词项与文档、词项与年份、共现、按词追溯语境与导出 | `textflow-kernels`，`textflow-core` 的语境与长表测试 |
| 进一步分析 | 特征词、[关键词与术语提取](yake.md)与聚类、文档聚类、机构关键词与机构主题、主题、相似文档（余弦、Jaccard、Dice）、分组与网络分析 | `textflow-compute`，三条教学流程与内置节点连接图 |
| [本机语义分析](semantic.md) | 内置模型和用户库管理、文件校验、向量、检索与重排、主题和地图、研究指标、情感、实体、零样本分类与立场 | `textflow-core/tests/semantic_workflow.rs`、`textflow-compute/tests/semantic_branches.rs`、`tools/xtask/src/semantic/mod.rs` 和桌面回放 |
| [扩展表格计算](wasm.md) | 设置 → 表格插件，检查来源和版本后启用，在工作流中连接输入表、设参数、导出结果 | `textflow-wasm`，`textflow-core/tests/wasm_plugins.rs`，桌面与独立引擎对照 |
| 解释与复算 | 图表和行详情、节点预览、快照、日志、历史比较、人工复核、参数实验与独立重放 | 项目生命周期、图形回放、`textflow-compute.exe` |
| 导出 | CSV、XLSX、PNG 和离线 HTML，按已保存的结果补齐导出 | `textflow-files`，归档和安装包验证 |

表中 Rust 路径均相对 `crates/`。`apps/native/src/replay` 的窗口回放用于补充核心逻辑测试，检查常用操作、长表、浅色与深色、窄窗口和焦点。图形回放需要支持 Direct3D 的桌面。自动测试无法穷举所有数据、图形设备和插件组合。

## 范围限制

- Rust 本机计算支持内置节点和单表输入、单表输出的 Wasm 节点，连接方式见[当前状态](current-status.md)。旧项目保留历史元数据与产物。旧 Python 插件无法执行，需在副本中替换为内置节点或改写为 Wasm 表格插件。
- 提供面向文本分析的工作流画布。通用可视化编程、托管计算、云同步、多用户协作和移动客户端不在本版范围。
- 安装包、便携版和独立 Compute 默认使用本机 CPU，Windows x64 可选 Vulkan GPU，仅 ONNX Runtime CPU 需[单独安装加速包](model-center.md)。macOS 仍需要单独适配和验收。

[操作入门](native-start.md) · [开发与验证](development.md) · [性能数据](benchmark.md) · [工作流运行时](workflow-runtime.md)
