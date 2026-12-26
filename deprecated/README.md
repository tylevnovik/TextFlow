# TextFlow 历史归档

这里保存已停止维护的源文件和迁移前的设计资料。当前产品、构建和测试均从仓库根目录进入。此目录可以从检出中排除，发布流水线也会排除它。

| 路径 | 用途 |
| --- | --- |
| `apps/desktop`、`packages` | 旧 Tauri / React 工作台与共享类型 |
| `services/python-engine`、`plugins/nodes` | 旧 Python 执行引擎、插件、测试与工具 |
| `crates`、`scripts`、`tools` | 已退役的绑定、构建、验收与基准程序 |
| `.github/workflows`、`docs` | 历史自动化、设计决策、测试和文档 |
| `README.original.md`、`AGENTS.original.md`、根目录配置副本 | 迁移前的操作说明及构建背景 |

归档保留历史相对路径，若干旧文档引用的文件已在主工程中重构。这些材料只供查阅，不保证可以独立构建。请勿在此运行旧入口或发布旧制品。当前用户请看[仓库说明](../README.md)和[项目迁移](../docs/migration.md)。

未纳入版本管理的本地构建缓存和工作区应继续保持忽略。不要把本地数据、凭据、模型和虚拟环境随归档提交。
