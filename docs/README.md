# TextFlow Studio 文档

这里介绍 [TextFlow 主分支](../README.md)的 Rust 原生版。初次使用先跟着[操作精灵](native-start.md#悬浮球和点选解释)认识项目页。想先看词频和原文，选“三句短练习”。想搭建流程，选“城市交通”，点“手动搭建”，自己给空项目起名。在“语料库”点“导入语料”，到“示例数据”选 `transport.csv`，点“打开”。跟着精灵的提示填写表单、添加节点、连线和运行。按 Esc 退出练习会保留当前项目、表单和进度。

平时点精灵的“从空白项目练习”可重新选课。按 F2 能找回隐藏的精灵球，也能[用中文提问、查找节点和预填参数](native-start.md#用-f2-提问和预填参数)。按 F1 阅读当前页面的离线指南。

介绍的第一项可点“关闭自动介绍”。想恢复时，在卡片右上角的“精灵设置”选“首次自动介绍”。

## 开始分析

- [桌面入门](native-start.md) · 安装或解压、导入、词表、工作流与复核
- [从第一份文件到工作流](first-analysis.md) · 三句短练习、问卷去重、分篇、试切、流程草稿和端口连线
- [核对关键词、词对与机构贡献](word-analysis.md) · 识别词项来源、解释分母、对比排名和导出结果
- [选择分组数与核对主题](cluster-topics.md) · 原始向量、多轮稳定性、主题命名与按年对齐
- [分类证据与检索结果复核](model-review.md) · 长文分窗、人工改判、混合排名和回退原因
- [资源监控与内存预估](resources.md) · 系统预留、计算并行度、低内存处置与命令行检查
- [操作精灵的 18 步练习](tutorial-samples.md) · 从一份模拟 CSV 开始，导入、建表、连线、回查证据并比较两次运行
- [分析我自己的资料](tutorial-samples.md#分析我自己的资料) · 14 步完成真实文件的预览、导入、词频分析和导出
- [八个进阶工坊](tutorial-samples.md#八个进阶工坊) · 在已有项目练习筛选、停用词、复核、对照、语义分析和运行检查
- [工作流节点怎么调](workflow-parameters.md) · 按用途找节点、核对输入输出，调整处理步骤和分析参数
- [三个参考项目](examples.md) · 查看已搭好的论文、专利和融合分析流程，核对抽样和复算结果
- [为什么多了 799 次共现？](native-tour.md) · 跟随截图复算，区分命中次数和文档数
- [Compute 命令行](compute.md) · 处理文件、复用词表、生成报告与重放请求
- [迁移旧项目](migration.md) · 备份、创建副本、核对历史结果与迁移报告
- [当前能力与限制](current-status.md) · 辨认旧版安装包，核对算法差异与插件支持

## 规则与扩展

- [关键词与术语提取](yake.md) · 选算法、读分数、核对原文与去冗余
- [图排序关键词](keywords-graph.md) · TextRank、PositionRank、TopicRank 与 MultipartiteRank
- [短语与领域术语](keywords-terms.md) · RAKE、C-Value 与 NC-Value
- [正则规则](regex.md) · 环视、反向引用和分组替换
- [Rust/Wasm 表格插件](wasm.md) · 安装、示例、SDK 与离线复算

## 本机语义分析

- [模型中心](model-center.md) · 八个内置模型、用户库、离线导入、文件校验与选装加速包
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

- [中英文关键词评测](benchmark-keywords.md) · 真实摘要命中率、MMR 去冗余和性能对照
- [计算基准](benchmark.md) · 测试口径、复现命令与结果
- [推理引擎评测](benchmark-inference.md) · ATEC、LCQMC、T2Retrieval 与 XNLI 的测试条件及结果
- [本地 CPU 推理引擎](cpu-inference.md) · 在“设置 → 本机计算 → 推理引擎”选默认值，已有流程在画布上双击模型节点修改
- [CPU 推理优化实测](cpu-inference-optimization-2026-12-28.md) · 集成前的专项记录
- [GPU 推理优化实测](gpu-inference-optimization-2026-12-28.md) · 集成前的专项记录
- [后续性能优化路线图](optimization-roadmap-2026-12-28.md) · 集成前的专项记录
- [全栈性能优化总结报告](full-optimization-report-2026-12-28.md) · 集成前的专项记录
- [推理架构决策](adr/2026-12-26-semantic-runtime.md) · CPU 后端选择、工作进程和缓存约束
- [自行测试推理性能](../tools/inference-bench/README.md) · 用自己的文本比较后端、批次与线程数

[更新记录](../CHANGELOG.md) · [许可证](../LICENSE)
