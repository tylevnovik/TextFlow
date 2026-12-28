# 教学项目的制作和校验

操作精灵从三份 CSV 开始，按[19 步练习](tutorial-samples.md)在空项目中建立工作流。在“全部项目”点“查看参考”能看到另外三个已有完整流程的项目，分别练习论文关键词与主题、专利技术与网络、论文专利融合。它们包含 240、240、360 条合成记录，默认工作流分别选入 180、180、260 条。导入字段仿照常见的 WoS、IncoPat 记录。文献、机构和引用为教学示例。操作步骤见[项目练习](examples.md)。

## 所用资源

开发启动、测试和安装包使用同一份 [resources](../resources/) 快照。准备资源时无需下载语料或读入开发者工作区。

- `coach/transport.csv`、`coach/patents.csv`、`coach/institutions.csv` 各含 18 行模拟资料，列为编号、标题、摘要、年份、机构。保持 UTF-8 和 LF。`tools/native-dist/src/resources.rs` 校验文件大小、行数和 SHA-256。修改练习数据后，还需核对首篇证据、参数变化和真实回放结果，再更新校验值。
- `native-catalog.json` 保存内置节点、端口和导入方案。`dictionaries/manifest.json` 保存词典来源和许可信息。
- `bundled_sample_workspace/bundled_workspace.json` 指定 `generated-teaching`、修订号、项目顺序与 `sqlite-delta-v1`。
- `blank/project.json` 和 `blank/project.db.gz` 提供没有用户文档或运行历史的基础模板，包含公用词典。
- `projects/workspace.json` 和三个项目目录提供项目定义、元数据映射、语料视图和 `seed.db`。每份增量库只放文档、词条差异和结果表。导入时在目标工作区恢复基础库并合并对应增量。随包快照保持只读。
- `teaching-checksums.json` 仅供开发与打包校验。三份完整数据库各记录八张表的摘要。按首列排序，逐单元格编码类型、字节长度和数据后计算 SHA-256。这样可比较逻辑内容，不受 SQLite 文件页布局影响。

## 复核或更新

```powershell
cargo run --locked -p textflow-dist -- resources
bun run test:workflows
```

第一条命令在临时目录中恢复三个项目，对照文件清单、元数据、文档、词条、表结构与摘要。第二条命令运行新工作区、节点执行、导出、复跑和迁移检查。发布时对实际打包资源再执行[安装验收](development.md#windows-分发)。

更新教学内容时应同时检查示例编号、来源、默认筛选、词表、输入模板和工作流。保留稳定的规则标识，更新修订号。仅在核实数据差异后更新基准摘要与预期行数。不能从已使用的工作区直接复制运行历史、用户语料或模型。测试请另建空工作区，不要覆盖原项目。
