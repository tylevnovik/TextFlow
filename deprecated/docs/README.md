# TextFlow 文档

## 从项目开始

- [桌面入门](native-start.md) · 安装、导入、词表、快速统计、工作流和复核
- [同一对词，为什么多了 799 次共现？](native-tour.md) · 跟随截图添加对照、计算差值并查阅原文
- [教学项目](examples.md) · 论文、专利和融合语料的练习
- [选择版本与迁移边界](current-status.md) · 已有项目、旧算法和插件
- [迁移旧项目](migration.md) · JSON 与 SQLite 副本、历史结果和报告
- [YAKE 关键词](yake.md) · 算法选择、评分和结果对照
- [正则规则](regex.md) · 环视、反向引用和分组替换
- [Rust/Wasm 表格插件](wasm.md) · 安装、示例、SDK、离线复算
- [模型中心](model-center.md) · 本机存放位置、按需下载、离线导入与选装加速包
- [语义分析](semantic.md) · 九个工作流向导、模型输入与人工复核
- [语义分析方法与复核](semantic-algorithms.md) · 近邻、去重、检索、聚类、投影、主题和短语
- [研究趋势与关联](semantic-research.md) · 论文与专利、跨学科比较、机构距离与时间趋势
- [产品范围](product-scope.md) · 基本功能与验证入口
- [独立 Compute 引擎](compute.md) · 命令行、参数、批处理和请求重放

## 运行与验证

- [从按钮到结果](technical-overview.md) · 沿一条具体操作理解模块分工
- [系统架构](architecture.md) · GPUI、Rust 工作区、项目和兼容进程
- [原生执行引擎](native-engine.md) · 图编译、算子融合、并行、增量、复现
- [性能记录](benchmark.md) · 测试口径、复现命令与结果
- [推理引擎评测](benchmark-inference.md) · ATEC、LCQMC、T2Retrieval 与 XNLI 的测试条件及结果
- [本机推理架构决策](adr/2026-12-26-semantic-runtime.md) · CPU 选择、工作进程和缓存约束
- [开发与构建](development.md) · 编译、测试、交互回放和打包
- [样例制作](sample-projects.md) · 合成数据、首次加载和校验

## 兼容与历史资料

- [节点目录](node-catalog-schema.md) · 定义、端口、界面字段和注册
- [兼容引擎运行时](workflow-runtime.md) · Python 执行、插件与缓存
- [插件节点接口](../plugins/nodes/README.md) · 兼容版的本地 Python 扩展
- [架构决策](adr/) · [历史方案](archive/README.md) · [原 Tauri 工作台](archive/tauri/README.md)
