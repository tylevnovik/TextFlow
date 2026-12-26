# TextFlow Studio 更新记录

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
