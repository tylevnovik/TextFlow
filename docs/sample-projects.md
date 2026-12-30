# 教学项目的制作和校验

## 先分清三种材料

- 在操作精灵里点“查法条里的‘退货’”。点“新建项目”，命名并创建空项目。在语料库点“选择文件”，到“示例数据”打开 `consumer.csv`。在“字段映射与正文”中把正文列改成 `text`，更新预览，核对 63 条。确认导入后用[快速统计查原文](first-analysis.md#查法条里的退货)。材料来自[《中华人民共和国消费者权益保护法》2013 年修正本](consumer-source.md)。
- 选“从头搭一个工作流”，从轨道交通、电池回收、海绵城市中选一课。新建空项目，在语料库点“选择文件”，从“示例数据”打开对应的 [CSV](workshop-sources.md)。点“使用建议”，核对标题在前、条文在后。整套[18 步练习](tutorial-samples.md)都使用工作台的表单和画布。点悬浮球收起精灵，已打开的表单和未提交的输入会保留。
- 选“看已搭好的参考项目”，在“全部项目”点要查看的项目的“进入”。三份[NASA 题录](reference-data.md)分别有 240 条会议论文、240 条专利及两者各 180 条的合集。默认抽样分别选入 180、180、260 条。正文只用英文原题，机构取首位署名人所属单位。按 F5 运行后才有结果。操作步骤见[项目练习](examples.md)。


## 所用资源

开发启动、测试和安装包使用同一份 [resources](../resources/) 快照。准备资源时无需下载语料或读入开发者工作区。

- `coach/consumer.csv` 的列为 `id`、`title`、`text`。快速统计中“退货”出现 13 次，分布在 6 条法条里。第二十四条和第二十五条各 4 次。
- `coach/transport.csv`、`coach/batteries.csv`、`coach/institutions.csv` 各有 18 条记录，列为编号、标题、摘要、年份、机构。摘要是条文摘录，标题包含文件名和条号。CSV 保持 UTF-8 和 LF。`tools/native-dist/src/resources.rs` 校验文件大小、行数和 SHA-256。更新时还应核对原文、参数变化和真实回放结果。
- `native-catalog.json` 保存内置节点、端口和导入方案。`dictionaries/manifest.json` 保存词典来源和许可信息。
- `bundled_sample_workspace/bundled_workspace.json` 指定 `nasa-ntrs-public`、修订号、项目顺序与 `sqlite-delta-v1`。
- `blank/project.json` 和 `blank/project.db.gz` 提供没有用户文档或运行历史的基础模板，包含公用词典。
- `projects/workspace.json` 和三个项目目录提供项目定义、元数据映射、语料视图和 `seed.db`。每份增量库只放文档、词条差异和空结果表。导入时在目标工作区恢复基础库并合并对应增量。随包快照保持只读。
- `teaching-checksums.json` 仅供开发与打包校验。三份完整数据库各记录八张表的摘要。按首列排序，逐单元格编码类型、字节长度和数据后计算 SHA-256。这样可比较逻辑内容，不受 SQLite 文件页布局影响。

## 复核或更新

```powershell
cargo run --locked -p textflow-dist -- resources
cargo xtask test-workflows
```

第一条命令在临时目录中恢复三个项目，对照文件清单、元数据、文档、词条、表结构与摘要。第二条命令运行新工作区、节点执行、导出、复跑和迁移检查。发布时对实际打包资源再执行[安装验收](development.md#windows-分发)。

更新教学内容时应同时检查示例编号、来源、默认筛选、词表、输入模板和工作流。保留稳定的规则标识，更新修订号。仅在核实数据差异后更新基准摘要与预期行数。不能从已使用的工作区直接复制运行历史、用户语料或模型。测试请另建空工作区，不要覆盖原项目。
