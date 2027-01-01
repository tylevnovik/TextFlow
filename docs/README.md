# TextFlow Studio 文档

这里介绍 [TextFlow 主分支](../README.md)的 Rust 原生版。首次打开时，[操作精灵](native-start.md#悬浮球和点选解释)先用生活中的材料介绍软件，再指出工作台的入口。可以跟着精灵比较两条法条、保存统计表，也可以按 Esc 跳过。以后点“开屏导览”重看全局介绍，点“认识本页”了解当前界面。

练习时使用平常的控件和快捷键。点悬浮球收起引导，当前项目和未提交的表单内容会保留。想换一项，点“选择练习”。按 F2 能找回隐藏的精灵球，也能[用中文提问、查找节点和预填参数](native-start.md#用-f2-提问和预填参数)。按 F1 阅读当前页面的离线指南。

## 开始分析

- [桌面入门](native-start.md) · 安装或解压、导入、词表、工作流与复核
- [从第一份文件到工作流](first-analysis.md) · 在消费者权益保护法中查“退货”，再练习导入、分篇、试切和端口连线
- [核对关键词、词对与机构贡献](word-analysis.md) · 识别词项来源、解释分母、对比排名和导出结果
- [选择分组数与核对主题](cluster-topics.md) · 原始向量、多轮稳定性、主题命名与按年对齐
- [分类证据与检索结果复核](model-review.md) · 长文分窗、人工改判、混合排名和回退原因
- [资源监控与内存预估](resources.md) · 系统预留、计算并行度、低内存处置与命令行检查
- [操作精灵的 18 步练习](tutorial-samples.md) · 选轨道交通、电池回收或海绵城市的公开文件，导入、建表、连线、回查证据并比较两次运行
- [分析我自己的资料](tutorial-samples.md#分析我自己的资料) · 14 步完成真实文件的预览、导入、词频分析和导出
- [八个进阶工坊](tutorial-samples.md#八个进阶工坊) · 在已有项目练习筛选、停用词、复核、对照、语义分析和运行检查
- [组合工作流与追溯原文](workflow-system.md) · 表格整理、矩阵、网络、跨图选择、可复用流程和分支状态
- [工作流节点怎么调](workflow-parameters.md) · 按用途找节点、核对输入输出，调整处理步骤和分析参数
- [从表格做词云和排行](workflow-parameters.md#从表格做词云和排行) · 直接接词频表、粘贴数据或复用历史表，选择权重并保存当前图
- [三个参考项目](examples.md) · 用 NASA 光学论文和专利的英文题名检查抽样和分析结果
- [同一对词为什么会多次共现](native-tour.md) · 在一条工作流里对照两个窗口，区分命中次数和文档数
- [Compute 命令行](compute.md) · 处理文件、复用词表、生成报告与重放请求
- [迁移旧项目](migration.md) · 备份、创建副本、核对历史结果与迁移报告
- [当前能力与限制](current-status.md) · 辨认旧版安装包，核对算法差异与插件支持

## 查验练习材料

- [消费者权益保护法原文](consumer-source.md) · 2013 年修正本、63 条法条和逐条校对方法
- [三套法规摘录](workshop-sources.md) · 轨道交通、电池回收和海绵城市的文件、条款及发布机关
- [NASA 光学论文和专利题录](reference-data.md) · 原始编号、选取条件、机构字段和复查方法

## 规则与扩展

- [关键词与术语提取](yake.md) · 选算法、读分数、核对原文与去冗余
- [图排序关键词](keywords-graph.md) · TextRank、PositionRank、TopicRank 与 MultipartiteRank
- [短语与领域术语](keywords-terms.md) · RAKE、C-Value 与 NC-Value
- [正则规则](regex.md) · 环视、反向引用和分组替换
- [Rust/Wasm 表格插件](wasm.md) · 安装、示例、SDK 与离线复算

## 本机语义分析

- [模型中心](model-center.md) · 十一个内置模型、用户库、离线导入、文件校验与选装加速包
- [本地朗读与语音合成](tts.md) · 开屏和精灵球的按需朗读、音量与语速、按列生成 WAV、历史试听与导出
- [语义分析向导](semantic.md) · 从轨道交通条文生成主题地图，复用向量查重与检索
- [算法与结果复核](semantic-algorithms.md) · 近邻、聚类、投影、主题和短语
- [研究趋势与关联](semantic-research.md) · 论文与专利、跨学科比较、机构距离与时间趋势

## 开发与构建

- [工作流重构验收](node-audit/acceptance.md) · 实际研究路径、数据来源与复算步骤
- [0.4.6 工作流审查与重构提案](node-audit/README.md) · 逐节点映射、参数与端口实测、研究任务、可视化设计和迁移验收
- [开发、测试和打包](development.md) · 从源码运行、交互回放、发行验证与 Wiki 同步
- [产品范围](product-scope.md) · 桌面操作与对应的验证入口
- [首次使用设计](first-use-design.md) · 从认识软件、看懂工作台到自己分析新资料，逐步核对教学和实际操作
- [从按钮到结果](technical-overview.md) · 沿一条具体操作理解模块分工
- [练习资料与参考项目](sample-projects.md) · 核对原始出处、首次加载和完整性校验
- [节点目录](node-catalog-schema.md) · 端口、参数、界面字段和注册
- [工作流运行时](workflow-runtime.md) · 执行计划、复用与运行记录
- [原生执行引擎](native-engine.md) · 图编译、算子融合、并行、增量和复现

## 维护与协作

- [架构与维护入口](architecture.md) · 从用户操作找到模块、调用路径和本地验证
- [项目任务看板](architecture/board.md) · 待办、计划、认领、阻塞与验收记录
- [并行开发与交接](architecture/parallel.md) · 分工、独立工作区和集成
- [数据契约与失效规则](architecture/contracts.md) · 工作流、缓存、推理、历史和文件
- [产品直接依赖](architecture/dependencies.md) · 从 Cargo 元数据生成
- [重构前的实际调用与冲突](architecture/review.md) · 典型任务、资源归属和历史共同修改
- [工作流和计算边界决策](adr/2026-12-31-boundaries.md) · 契约、实施顺序与后续能力
- [已完成的解耦与限制](architecture/changes.md) · 可以独立修改的部分和联合验收条件
- [架构验证与复测](architecture/validation.md) · 实测结果、方法与适用范围

## 性能与选型

- [四批算法审查与优化报告](algorithm-optimization-report-2026-12-30.md) · CPU、GPU、语义推理与核心文件读写的实测结果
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
