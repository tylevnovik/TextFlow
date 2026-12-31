# 项目任务看板

同一个 Git 仓库的主工作树和关联工作树共用一份本地看板。先确认哪项工作已经有人处理、哪里还在等接口，再决定认领或登记新任务。查看看板无需设置身份。阅读、排查和回答问题无需建卡。

## 打开看板

在仓库根目录运行。第一次使用时任务库为空。可直接在终端查看，也可以用 PowerShell 打开生成的页面。

```powershell
cargo xtask board
cargo xtask board list --ready
$views = cargo xtask board export --json | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Board export failed' }
Invoke-Item -LiteralPath $views.html
```

- `board paths` 列出本机文件位置。`board export` 从数据库重新生成完整视图。每次任务登记成功也会生成，无需启动服务器。
- 在原目录打开 `index.html`，可切换看板和列表，按负责人、模块、可认领或需协调筛选。按 `/` 搜索，点卡片检查依赖、阻塞、写入范围和历史，按 Esc 关闭。页面在前台每 5 秒检查一次相邻的 `updates.js`。单独复制 HTML 可离线查看生成时的快照。
- `BOARD.md` 可在编辑器中查看。手改 HTML 或 Markdown 的内容会在下次生成时被替换。**通过 CLI 登记进度。** 页面上的完成比例只按已登记任务数计算。
- 接手任务时运行 `cargo xtask board show TF-001 --json`，替换为实际编号。`list` 还支持 `--module`、`--owner` 和 `--status`。`--json` 返回整板版本 `revision` 和筛选后的 `tasks`。每项包含自身的 `version`、`history`、`waiting_on`、`conflicts` 和 `ready`。修改命令只返回受影响的任务。

## 先查再认领

每个写入者使用一个稳定且能区分的名称。可以在当前终端设置 `TEXTFLOW_AGENT`，或对单次命令传 `--agent`。名称用于协作登记，没有身份认证。同一个 Git 用户下的多个 Agent 不能共用一个名字。

先运行[依赖检查](parallel.md#开工前检查)，阅读真实调用点和契约。下面以推理协议为例说明命令，执行时替换为本次真实任务。已有对应卡片时沿用编号，跳过新增步骤。

```powershell
$env:TEXTFLOW_AGENT = 'protocol-editor'
cargo xtask board list --module neural
cargo xtask architecture --for crates/textflow-neural/src/frame.rs
```

登记待办只需标题和 `--module`。已明确范围时，可一次写入计划和验收标准。未指定优先级时为 P2，P0 优先级最高，P3 最低。描述使用单行文本，较长的计划可引用仓库内的设计文档。

按[派工模板](parallel.md#派工模板)分清本卡回归和统一联调。认领记录当前分支和提交，串行任务可以复用同一检出。卡片仅列出工作区套件、未指定执行阶段时，默认纳入集成验收。需要每个分支独立执行的检查应写明阶段和原因。已有专项用例、阈值及明确的分支要求仍须满足。

```powershell
$added = cargo xtask board add '复核截断帧的错误分类' --module neural --priority P1 --planned --scope crates/textflow-neural/src/frame.rs --plan '核对 Language、Infer 和独立 worker 的读取结果' --accept '本卡验证空流、错帧和正常帧，两个调用端的结果一致。集成人统一跑工作区检查和 cargo xtask test-tools。' --json | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Registration failed' }
$id = $added.tasks[0].id
```

已有卡片用其实际编号设置 `$id`。先读卡片，确认基线、接口负责人和预留给其他人的文件，再用**这张卡的版本号**认领。新任务也可以在 `add` 时用 `--claim` 直接认领，省去中间步骤。

```powershell
$item = cargo xtask board show $id --json | ConvertFrom-Json
if ($LASTEXITCODE -or !$item.tasks[0].ready) { throw 'Check scope, acceptance and dependencies first' }
cargo xtask board claim $id --if-version $item.tasks[0].version
if ($LASTEXITCODE) { throw 'Read the task again before editing' }
```

认领会记录工作分支和基线提交。`--if-version` 也可用于后续修改。版本不匹配时先读最新记录，不能照旧覆盖。保留同一张卡继续工作，不要重复认领。

## 修改范围与前置任务

- `plan` 将待办列入计划。`edit` 只改内容。两者可用 `--title`、`--module`、`--plan`、`--priority`、`--accept`、`--scope` 和 `--depends-on`。未提供的字段保持原值。**提供范围或前置任务时会整体替换原列表**，需保留的项也要写进命令。`--clear-deps` 清空依赖。
- 用 `--depends-on TF-001,TF-002` 指定任务前置条件。登记时会拒绝不存在的编号和循环依赖。前置任务未完成时不能认领。任务完成后下游卡会自动重算可认领状态。看板不合并代码，仍须用 `git merge-base --is-ancestor` 确认目标分支包含所需成果。
- `--scope` 可重复，填写仓库相对路径。目录覆盖所有子路径，文件覆盖全部符号。双方已约定互不重叠时，可用 `--scope 'src/file.rs#module::function'` 细分。路径按分隔符和大小写归一，禁止绝对路径、上级跳转和通配符。新增文件可预先登记。若修改会触及公共入口，单独列出该入口。
- 写入范围和验收标准都明确，前置任务已完成且无人占用，未认领的任务才会出现在 `list --ready`。进行中、阻塞和待验收都保留范围。两个 Agent 同时认领同一任务或重叠范围时，SQLite 在同一事务内检查并登记，只有一个能成功。看板不锁定源文件，实际写入仍需遵守[分工约定](parallel.md)。
- 范围扩大先重查依赖，再用 `edit` 更新整组路径。修改被拒绝时，原卡片和原范围保持不变。先协调同一接口的写者，不要缩小登记范围来回避冲突。

## 进度、阻塞和验收

以下子命令均接在 `cargo xtask board` 后，`$id` 表示实际编号。示例中的 `HEAD` 分别指送审和集成验收时实际测试的提交，证据应换成实测记录。正常路径为待规划、已计划、进行中、待验收、已完成。遇到问题时从进行中转入阻塞。

|操作|登记命令|结果|
|---|---|---|
|安排工作|`plan $id --plan '先复现，再做两端回归'`|未认领任务列入计划|
|记录进展|`update $id '已复现错帧，下一步联测读取端'`|追加记录并更新进展，保持原状态|
|登记阻塞|`blocked $id '需要接口负责人确认截断定义'`|保留负责人和写入范围，记录具体原因|
|恢复或返工|`resume $id '定义已确认，开始回归'`|从阻塞或待验收回到进行中|
|移交工作|`release $id '已提交复现用例，交接读取端验证'`|回到已计划并释放范围，交接说明保留在原卡|
|提交验收|`review $id --evidence 'cargo test --locked -p textflow-neural 和两端帧回归通过，待集成人跑工作区和工具套件' --commit HEAD`|保留范围，等待本人或集成人核验|
|验收归档|`done $id --evidence '已核对本卡送审提交，集成版 lint、test-desktop、test-tools 通过，配置和同批编号见验收记录' --commit HEAD`|保留验收证据和提交，释放范围|
|重开|`reopen $id '发现未覆盖的空帧边界'`|回到已计划，保留原历史。若已有后续任务开始或验收，应另开修复任务|

只有当前负责人可更新、阻塞、调整在制任务或释放范围。接手人先核对已有提交和遗留改动，原负责人 `release` 后再 `claim`。中断会话可用原身份恢复，但必须先确认原写者已停止。待验收任务可由集成人 `done`，负责人自行完成全部验收时也可从进行中直接 `done`。

`review` 和 `done` 必须写 `--evidence`。送审时用 `--commit` 指定任务提交，写明本卡实测命令、结果及交给谁补验哪些项目。集成人核对各项改动确实包含在受测版本中，按[集成和交接](parallel.md#集成和交接)统一验证。每张卡分别 `done`，用 `--commit` 指定实际受测的集成提交，在证据中关联本卡提交、同批编号、配置和结果。看板只记录证据，不会自动执行测试或批量完成任务。

`--commit` 会解析为本地完整提交号。验收时省略它会沿用送审时的提交，集成提交变化时必须显式指定。补录既有成果用 `add` 加 `--completed <提交> --evidence <依据>`，只留一条补录记录，不推测过去的负责人和时间。

## 共享范围与恢复

- 数据保存在 `git rev-parse --path-format=absolute --git-common-dir` 下的 `textflow-board/board.sqlite3`。同一仓库的工作树实时共享任务，独立克隆和其他机器各自独立。任务数据不进入 Git、Wiki、Studio 安装包或用户项目。不要记录凭据、私有语料、个人路径。删除主仓库前若需保留历史，停止写入后备份整个看板目录。
- 查询以 SQLite 为准。生成失败时命令会说明任务是否已登记。若已登记，先解除文件占用再运行 `cargo xtask board export`，不要重复新增。视图不能替代数据库备份。
- 旧分支没有 `board` 子命令时，保持终端位于**当前项目的工作树**，使用同一仓库中已升级的工具。`$tool` 填写包含新命令的实际清单绝对路径。登记分支和基线取自调用目录。

```powershell
$tool = Resolve-Path '..\已升级的工作树\tools\xtask\Cargo.toml'
cargo run --quiet --locked --manifest-path $tool -- board --json
```

- 若暂时无法运行看板，在已有交接消息中写明原因、负责人、路径和进度，核对并避开其他人的范围。恢复后先读现状再补登记。不能把查询失败当成无人占用。
