# TextFlow Studio 文档

这里介绍 [TextFlow 主分支](../README.md)的 Rust 原生版。第一次使用，建议打开示例 01，按 F5 运行，再选中一个高频词按 Ctrl+E 核对原文。遇到操作问题，可以按 F1 查离线指南。

## 开始分析

- [桌面入门](native-start.md) · 安装或解压、导入、词表、工作流与复核
- [三个教学项目](examples.md) · 论文、专利和融合语料的练习
- [为什么多了 799 次共现？](native-tour.md) · 跟随截图复算，区分命中次数和文档数
- [Compute 命令行](compute.md) · 处理文件、复用词表、生成报告与重放请求
- [迁移旧项目](migration.md) · 备份、创建副本、核对历史结果与迁移报告
- [当前能力与限制](current-status.md) · 辨认旧版安装包，核对算法差异与插件支持

## 规则与扩展

- [YAKE 和 TF-IDF](yake.md) · 关键词提取、评分和结果对照
- [正则规则](regex.md) · 环视、反向引用和分组替换
- [Rust/Wasm 表格插件](wasm.md) · 安装、示例、SDK 与离线复算

## 本机语义分析

- [模型中心](model-center.md) · 按需下载、离线导入、文件校验与选装加速包
- [语义分析向导](semantic.md) · 从摘要生成主题地图，复用向量查重与检索
- [算法与结果复核](semantic-algorithms.md) · 近邻、聚类、投影、主题和短语
- [研究趋势与关联](semantic-research.md) · 论文与专利、跨学科比较、机构距离与时间趋势

## 开发与构建

- [开发、测试和打包](development.md) · 从源码运行、交互回放、发行验证与 Wiki 同步
- [产品范围](product-scope.md) · 桌面操作与对应的验证入口
- [从按钮到结果](technical-overview.md) · 沿一条具体操作理解模块分工
- [系统架构](architecture.md) · GPUI、Rust 工作区、项目和本机推理
- [教学资源](sample-projects.md) · 合成数据、首次加载和完整性校验
- [节点目录](node-catalog-schema.md) · 端口、参数、界面字段和注册
- [工作流运行时](workflow-runtime.md) · 执行计划、复用与运行记录
- [原生执行引擎](native-engine.md) · 图编译、算子融合、并行、增量和复现

## 性能与选型

- [计算基准](benchmark.md) · 测试口径、复现命令与结果
- [推理引擎评测](benchmark-inference.md) · ATEC、LCQMC、T2Retrieval 与 XNLI 的测试条件及结果
- [推理架构决策](adr/2026-12-26-semantic-runtime.md) · CPU 后端选择、工作进程和缓存约束
- [自行测试推理性能](../tools/inference-bench/README.md) · 用自己的文本比较后端、批次与线程数

[更新记录](../CHANGELOG.md) · [许可证](../LICENSE)
