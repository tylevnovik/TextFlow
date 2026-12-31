# 多 Agent 并行开发

先用[架构地图](../architecture.md)找所属模块。每人只读根 [AGENTS.md](../../AGENTS.md)、路径上的局部说明和当前契约。涉及数值或数据存储再查[契约表](contracts.md)。无需把整个审查历史放进每个任务。

## 先冻结行为，再拆写入范围

1. 集成人检查 `git worktree list --porcelain`、`git branch -vv`、`git log -10 --oneline`。对候选工作树分别运行 `git status --short --branch --untracked-files=all`、`git diff --stat` 和 `git diff --cached --stat`。用 `git merge-base --is-ancestor` 确认其它必需成果已经合入。未提交内容不会进入新 worktree。遇到在制任务，先约定基线、排除路径或由原作者交接完整提交。禁止代为清理、回退或暂存。
2. 以一个能失败的例子确定边界。写清数据类型、缺失值、顺序、错误、取消、缓存失效以及如何判断结果没变。跨层先提交可编译的共同约定和样本，示例是项目写入后失败仍要保留数据的 `engine::Failure`。工作分支均指向确认过的同一提交。
3. 分配文件或具体函数。每个共享符号只设一名写者。`Cargo.toml`、对应锁、`textflow.config.json`、根导出、命令表、节点族入口、生成清单、发布脚本和全局文档由指定负责人修改。新增族内实现可先单独成文件，合并时才由负责人拼接注册。新增依赖先说明原因、平台、许可证和构建成本。独立工具也可能有自己的锁。
4. 任务中遇到边界变化，先给依赖方最小例子、签名及旧新语义，重划范围后再改。其它独立代码和测试继续进行。不要让两个分支分别补同名临时接口。只共享只读输入和已校验的模型源。

一份任务卡写 5 行即可。

```text
基线    提交、分支、工作目录、依赖的前置提交
目的    具体反例和预期行为
写入    文件或函数、接口负责人、预留给其他人的入口
不变量  序列化、顺序、缓存、资源所有权与失败处置
验收    独立命令、成对基准、最终联调负责人
```

## Windows 隔离示例

在已选定基线的仓库根目录运行。下面使用唯一名称，保留既有检出和用户设置。每个任务用单独的 PowerShell 进程。先确认基线确实包含任务依赖。

```powershell
$base = git rev-parse HEAD
$tag = 'tf-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
$tree = Join-Path (Split-Path (git rev-parse --show-toplevel) -Parent) $tag
git worktree add -b "agent/$tag" $tree $base
if ($LASTEXITCODE) { throw 'worktree creation failed' }
Set-Location -LiteralPath $tree
if ((git rev-parse HEAD) -ne $base) { throw 'wrong baseline' }
$env:CARGO_TARGET_DIR = Join-Path $tree 'target'
$local = Join-Path $env:CARGO_TARGET_DIR 'session'
$env:TEXTFLOW_WORKSPACE_ROOT = Join-Path $local 'workspace'
$env:TEXTFLOW_MODEL_DIR = Join-Path $local 'user-models'
$env:TEXTFLOW_NATIVE_RESOURCES = Join-Path $tree 'resources'
$env:TEMP = Join-Path $local 'tmp'
$env:TMP = $env:TEMP
New-Item -ItemType Directory -Force -Path $env:TEMP | Out-Null
Remove-Item Env:TEXTFLOW_INFER_BIN, Env:TEXTFLOW_REFRESH_NODE_AUDIT -ErrorAction SilentlyContinue
git status --short --branch
cargo xtask architecture
```

- Cargo 的下载缓存可由 Cargo 管理。编译目录、打包输出、工作区、数据库、用户模型库、向量缓存、回放帧和性能数据按任务分开。不要将另一个分支编出的 worker 或插件当成本分支的实现。开发机并发时可以用 `CARGO_BUILD_JOBS` 限制各自编译作业。分析的线程预算另行设置。
- 标准验收命令会自己创建隔离区。离线实模或打包使用[开发说明](../development.md)指定的模型源，记录是否使用便携包自带模型。不要把权重复制进 Git。操作模型中心写入时必须使用可丢弃的用户库。
- 图形桌面回放、GPU 作业和正式计时在同一机器上排队执行。并发编译期间的运行仅证明功能。每轮隔离输入，预热后交替旧新版本，检查同一后端、线程、语料摘要、精度、结果顺序和截断，再比较中位数、尾延迟及峰值。报告 CPU 内存与显存各自测量能力。
- 各分支独立提交前先核对 `git status`、`git diff --check` 和 `git diff --cached`。只暂存自己负责的路径。检查预期新增文件，未跟踪文件不会出现在普通 `git diff` 中。清理仅限已确认归属的临时产物，保留日志和用户验收材料。工作树退出前由集成人确认没有未合并修改。

## 六种真实拆法

|目的|可并行的写入者|先约定或串行部分|合并后必须看|
|---|---|---|---|
|优化 CPU 并交付 GPU 路径|专用 CPU 分桶与 SIMD、Vulkan 分波与着色器、独立数值探针|同一权重形状、模型标识、精度和顺序。`backend.rs` 由后端集成人写|多波、短末批、半精度与回退、错误后重试、实际 kernel、加载与热运行峰值。统计内核另走 Kernels|
|图优化与新增分析|Core 计划和绑定、Compute 算法、独立资源估算测试|`AnalysisPass`、消费者、掩码、输出地址、初始默认与中间量所有权|串并行、部分命中、重排、零输入、低内存/取消。排序、分母和命中来源相等|
|桌面交互与教学|页面写者负责普通表单与测量，教学写者负责状态判断，回放写者用实际控件|约定角色、定位 ID、取消和成功信号。窗口构造器和入口由一人连接|关闭教学独立做一遍，宽窄布局、改标题、恢复、快捷键、真实导出内容|
|推理与语义算法|Infer 内核、Language 组批和缓存、Semantic 数学分析|Neural 协议由一人维护，先冻结错帧和规范帧、词元与 embedding 维度|协议和模型核验、相同输入的单批与分组、向量缓存命中和真实上层任务|
|存储与性能优化|Core 归档读取和事务、Files 编码、Compute 内存复用|先约定表身份、列序、空列、来源、摘要与释放时点|重开旧档、损坏/错绑、外部写入、重复导出、取消前后。不能只比行数|
|同时加两个节点|各自实现算法、字段说明及独立测试|先预留唯一 kind、端口和结果基名。族负责人合并 `frame` 声明和穷尽匹配，另设一人生成清单|两节点同图、同类两实例、旁路、历史、图表与悬浮球。配置停用不能继续影响执行|

## 集成和交接

各分支交付提交号、实际改动文件、行为差异与兼容性、执行过的命令和结果、未跑项与原因、性能条件、未接入的调用点。集成人比较 `git diff --name-only 基线...分支`、检查差异和真实消费者。先合契约，再合提供者、消费者、验收与生成物。验证合入的是审查过的提交。发现冲突先比语义，用实际用例解决，不机械选整侧版本。合入后检查未被文本冲突提示的交叉条件。

最低联调为 `cargo xtask lint`、`cargo xtask test-desktop`。工作流、I/O、插件或迁移增加 `cargo xtask test-workflows`，工具增加 `cargo xtask test-tools`。首用、回放、例库、打包按[根规则](../../AGENTS.md)和[命令表](../development.md)执行。独立分支的局部通过不能代替最终联调。提交报告需分开记录自动化通过、实机观察、跳过或未验证以及后续建议。
