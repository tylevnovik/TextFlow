# 教学项目的制作和校验

三个教学项目分别练习论文关键词与主题、专利技术与网络、论文专利融合。[操作练习](examples.md)列出数据规模和默认入选数。请用自己的授权数据开展研究，教学记录均为虚构。

## 内容从哪里来

原生发行使用 `services/python-engine/app/samples/teaching.py` 生成确定的中英文行，沿用 WoS、IncoPat 风格的字段，同步生成标题、机构、年份和模拟引用。文档编号以 `DEMO-` 开头。`projects.py` 用内置样例流程及词表建立三个标准项目，`bundled_workspace.py` 生成 `source_set = generated-teaching` 的清单，并附带建新项目用的 `blank/project.json` 和 `blank/project.db.gz`。构建原生发行物不需要论文、专利原始导出文件或本机已打开的项目。

旧构建路径中的本地种子、下载和改写来源配置仅用于兼容测试。`--teaching` 不读取这些文件。请勿把旧种子目录或自己的工作区复制到发行包。旧路径的说明已[归档](archive/tauri/sample-projects.md)。

## 对照两次构建

新建教学项目时，示例附加词条按项目代号、词表类别、来源和目标生成稳定的 UUID。改变条目顺序不会改变这些编号。普通用户新增词条仍分配新编号。不会追溯修改旧项目里的规则和历史记录。

两次独立制作后，在两份空白工作区中执行同一份模板。比较解压后的 `request.json.gz`，以及相同算法下的结果表、规则命中记录。项目 ID、创建时间、数据库布局、压缩文件和安装包可能不同。对旧版本的教学项目，也请检查规则编号后再比较输入摘要。

## 本地制作

正常开发或纯原生打包由 `scripts/prepare-native.ps1` 调度。开发用工作区位于 `target/native-dev/teaching-v4-<修订号>-<目录摘要>`。变更模板、词表或生成规则时需要更新样例修订或缓存标识，并用新的空目录验证。需要单独检查中间结果时，在仓库根目录执行以下命令。

```powershell
.\scripts\bootstrap-python.ps1 -Locked
$sample = Join-Path $env:TEMP ("tf-teaching-" + [guid]::NewGuid())
Push-Location services/python-engine
try {
    & .\.venv\Scripts\python.exe -m app.samples.bundled_workspace --teaching --output $sample
    if ($LASTEXITCODE -ne 0) { throw "教学数据生成失败" }
    Get-Content (Join-Path $sample "bundled_workspace.json") -Encoding UTF8
} finally {
    Pop-Location
}
```

## 安装后如何恢复

- 纯原生程序的 `resources/bundled_sample_workspace` 携带一个公用空库和三个项目的差异库。`scripts/native_resources.py` 校验共享表、只读资源、文档标识与项目数，写入 `sqlite-delta-v1`。每个 `seed.db` 仅包含语料、结果表与需要写入的词条。
- 兼容版的 `engine/_internal/app/bundled_sample_workspace` 含常规项目库，供冻结的兼容进程与原生读取器共用。
- 首次初始化时，Rust 在工作区内的临时目录复制项目。遇到差异库时，在各自的空库副本中执行 SQLite 事务并校验。只有完整的工作区才会发布到 `projects`。已有用户项目不会按模板覆盖。教学模板、不同项目和新建项目使用独立数据库。
- 查看初始数据可指定全新的 `TEXTFLOW_WORKSPACE_ROOT`。请勿删除正在使用的工作区来重置样例。个人实验建议复制项目或先导出项目包。

## 回归

`bun run test:engine:full` 覆盖 Python 引导、样例、导入导出和模板。`bun run test:workflows` 在隔离路径运行三个教学项目、项目生命周期和内置节点连接图，重放请求并核对结果。`scripts/verify_native_package.py` 还用确定顺序的 SQLite 行值摘要对比 3 个项目的 8 张表，避免把数据库页布局差异误判为内容差异。完整构建、安装、兼容进程实测命令见[开发说明](development.md)。
