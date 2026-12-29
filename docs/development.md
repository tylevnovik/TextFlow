# 开发、构建与验证

桌面用户请先看[入门](native-start.md)。开发者在 Windows PowerShell 或 PowerShell 7 的仓库根目录中执行下面的命令。所有开发、测试和打包步骤都可以在不含 `deprecated/` 的检出中运行。

## 开发机

- 安装 Git、rustup、Visual Studio 的“使用 C++ 的桌面开发”工作负载和 Windows SDK。选择 x64 MSVC 目标。D3D11 着色器构建使用 SDK 的 `fxc.exe`。
- `rust-toolchain.toml` 固定 Rust 1.101.0、rustfmt、Clippy 和示例插件所需的 `wasm32-unknown-unknown`。Bun 1.3.14 运行仓库脚本，无需安装前端依赖。
- 生成安装程序需要 NSIS 3。脚本从 PATH、Program Files (x86) 和当前用户的 Programs 目录寻找 `makensis.exe`，也可以显式传入 `-MakeNSIS`。
- 首次构建要下载 Rust 依赖并编译 GPUI。磁盘紧张时，可在新终端将 `$env:CARGO_TARGET_DIR` 设为另一个卷的绝对路径。临时工作区和模型库可分别通过 `TEXTFLOW_WORKSPACE_ROOT`、`TEXTFLOW_MODEL_DIR` 隔离。
- 工作区和独立开发工具使用各自的 Cargo 锁文件。控件库和 D3D11 渲染器都直接引用 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass)。升级时同步更新 [Cargo.toml](../Cargo.toml) 两处 `rev` 和锁文件，执行组件库测试和 `-PickersOnly`、`-ModalsOnly` 原生回放。发行清单会检查二者实际解析到的提交号。
- 版本以 `textflow.config.json` 为准。修改后执行 `bun run config:sync` 并核对锁文件。`scripts/prepare-native.ps1` 指向已入库的[教学资源](sample-projects.md)，不会访问开发者语料。

```powershell
rustup show active-toolchain
bun run config:check
$env:TEXTFLOW_WORKSPACE_ROOT = Join-Path $env:TEMP ("tf-dev-" + [guid]::NewGuid())
bun run dev
```

## 回归测试

| 命令 | 检查范围 |
| --- | --- |
| `bun run lint` | Rust 格式和所有特性、目标的 Clippy，警告视为错误 |
| `bun run test:desktop` | 工作区的全部特性，包括原生回放和打包工具 |
| `cargo test --locked --workspace` | 默认特性 |
| `bun run test:tools` | 第三方清单、独立推理计时、语义与插件验收工具、Wiki 转换 |
| `cargo test --locked --manifest-path plugins/rust/Cargo.toml` | 插件 SDK 和示例 |
| `cargo test --locked -p gpui-liquid-glass --lib` | 组件库与长菜单回归 |
| `cargo run --locked -p textflow-dist -- resources` | 校验三份完整练习 CSV 和一份短练习 CSV，从公共模板与分项目增量恢复三个参考项目并核对内容 |
| `bun run test:workflows` | 项目、迁移、三条教学流程、节点连接、增量、Wasm、重放和语义任务 |
| `bun run smoke:desktop:real` | 需要图形桌面，执行窗口操作、工作流及项目读写对照 |

图形回放使用带 `capture` 特性的专用程序和临时目录。查看末尾输出的 `frames` 目录、`verified.txt` 以及桌面和紧凑窗口的截图。正式发行程序不启用回放。每次给 `./scripts/smoke-native.ps1` 传入一个场景开关，分别检查对应的报告和截图。以下命令可直接从源码运行，前四组覆盖首次介绍、手动重看、弹窗交互和首次完整练习。`-CoachLabsOnly` 另需完整 Studio 包中的 `bundled-models` 和 `term-share.wasm`，按[Windows 分发](#windows-分发)中的命令传入 `-ApplicationRoot`。

```powershell
./scripts/smoke-native.ps1 -IntroductionOnly
./scripts/smoke-native.ps1 -PageToursOnly
./scripts/smoke-native.ps1 -AssistantLayersOnly
./scripts/smoke-native.ps1 -FirstCourseOnly
./scripts/smoke-native.ps1 -NodeLibraryOnly
./scripts/smoke-native.ps1 -CoachOnly
./scripts/smoke-native.ps1 -FilesOnly
./scripts/smoke-native.ps1 -CoachManualOnly
./scripts/smoke-native.ps1 -CoachManualExtraOnly
./scripts/smoke-native.ps1 -CoachToolsOnly
./scripts/smoke-native.ps1 -OrbOnly
./scripts/smoke-native.ps1 -CoachPathsOnly
./scripts/smoke-native.ps1 -CoachSearchOnly
./scripts/smoke-native.ps1 -CoachIndexOnly
```

| 开关 | 场景 |
| --- | --- |
| `-IntroductionOnly` | 首次认识“全部项目”后，选择新建普通空项目，拖入“阅读笔记.csv”。检查项目名、空语料库、18 条预览和正文映射，确认介绍不会提交数据。小窗口重看介绍、关闭自动介绍并手动打开“认识本页”。核对 `introduction.csv` 和 `intro-`、`compact-intro-` 截图 |
| `-PageToursOnly` | 关闭自动介绍，在未运行的参考项目中分别以 1280×800 和 724×501 逐页点“认识本页”。逐站测量 11 个主页面的高亮区域、精灵卡和球的位置。再打开新建项目、两级复核和两级对照实验表单，逐个认识字段后取消。核对输入框、按钮全部露出，介绍期间未提交表单，工作区和草稿未改动。查看 `page-tours.csv` 和文件名含 `page-tour-`、`form-tour-` 的原生截图 |
| `-AssistantLayersOnly` | 在两种窗口尺寸下打开表单、全局查找、指南、资源监控、确认框和下拉菜单。核对悬浮球与卡片的位置、拖动时没有误点底层按钮、查找字段保留草稿、隐藏球后 F2 能找回。检查 `layers.csv` 和 `layers-`、`compact-layers-` 截图 |
| `-FirstCourseOnly` | 保留“首次自动介绍”，看完项目页后切换三门课，确认浏览课程不会创建项目。点“手动搭建”，自行命名并创建普通空项目，逐项完成“城市交通”，期间检查页面介绍不会打断练习。完成后按 Ctrl+N 检查普通介绍恢复，取消新建后仍保留两次运行。核对 `introduction.csv`、`coach-manual.csv`、`manual-targets.jsonl` 和 `first-choose-course` 截图 |
| `-OrbOnly` | 在真实窗口用悬浮球提问、查找、定位和代开设置。检查点选说明与连续点击不会操作底层控件，表单草稿和焦点保留，表格、页面和工作流说明对应实际所指元素。查看 `orb-` 和 `compact-orb-` 截图，覆盖浅色、深色、玻璃和纯色 |
| `-NodeLibraryOnly` | 在两种窗口尺寸检查“常用”6 项和 8 个用途分组、跨组搜索、空结果、改名、左右切组和上下浏览。分别用按钮、Enter、Ctrl+Enter 添加节点，核对撤销和重做。切换 RTen 与并行 RTen，检查新方案和新节点读取默认值，已有流程保持不变。这组不执行模型推理。查看 `node-library.jsonl` 和 `node-library-common-tokenize`、`compact-node-library-search-preview`、`compact-node-library-enter`、`compact-node-library-ctrl-enter`、`node-library-complete` 截图 |
| `-NodesOnly` | 打开已存模板与目录中的每个节点，验证原样应用、分页表单、有效参数、默认值、项目候选和小地图。查 `node-editors.csv` 及两种尺寸的 `controls-`、`compact-`、`map-` 截图。回放逐项检查表单焦点和目标可见性，定位结果写入 `node-coach.csv`。直接、依赖、组合、只读的总项数应与当次内置及动态节点的全部参数相符，不应出现“未找到” |
| `-PortsOnly` | 点选端口，核对两组输入输出、条件路由的五个输出、反向发起连线、说明、取消、撤销、缩放和保存重开。撤销第二条连接，再用原菜单恢复，对照四个端点标识。查 `paired`、`menu`、`five-outputs`、`bridge`。 |
| `-FeedbackOnly` | 向空项目拖入合成门店评价 `fixtures/feedback.csv`。从 9 行中导入 7 篇，筛出城东 3 篇，在快速统计和点选端口搭出的工作流中分别核对“充电”出现 2 次、涉及 2 篇。检查精灵让开重试按钮，并通过 F2 从三篇试切转为七篇统计、恢复单字评价、继续调整。 |
| `-TopicsOnly` | 运行 NMF 和 LDA，核对主题质量、代表与边界文档、逐年分布和历史比较。查 `topic-`、`compact-topic-years`。 |
| `-CoachOnly` | 三套示例各做 18 步，再核对完成状态。从普通新建项目开始，进入“导入语料 → 示例数据”，选择对应的 CSV 并打开，手填正文列。检查点错位置和无关快捷键不会跳步，取消关闭和升级确认会保留当前步骤，撤销节点后能继续，恢复已导出的练习不会再次写文件，核对 18 篇资料、两次运行、对比和四种格式的导出。同时回放已有短语被改写和停用两种情况，确认回看完成记录时不会锁住已改动的项目。查看 `coach-steps.csv` 和 `coach-`、`compact-coach-` 截图 |
| `-CoachToolsOnly` | 检查拖动精灵球时主页面保持原位，练习时自动滚动到目标，按 Esc 或点“退出练习”后仍保留表单内容和进度。退出后测试表单内 F2 找字段、切换项目和继续练习。核对 `coach-placement.csv`、`coach-playback.csv`、`coach-playback-steps.csv` 和 `coach-resumed` 截图 |
| `-CoachPathsOnly` | 将 `fixtures/native-smoke.csv` 复制为“自选语料.csv”模拟拖入。走个人资料 14 步，核对首行词频及语境、取消导出和只导出 CSV。再做历史产物、快速统计和项目停用词三个工坊。查 `coach-paths.json` 中四条进度和 `paths-`、`paths-compact-` 截图。这组回放仅覆盖八个工坊中的三项 |
| `-CoachLabsOnly` | 用完整 Studio 包另测五个工坊。核对原文与待复核建议、保存的语料视图、资源与插件权限、BGE Small 中文 FP32 文件校验和语义流程预检、两组对照实验。检查 `coach-labs.json` 和 `paths-review-`、`paths-compact-view-`、`paths-plugin-permissions`、`paths-semantic-preflight`、`paths-experiment-comparison` 截图。此处取消安装示例插件，语义流程只做预检并撤销草稿 |
| `-FilesOnly` | 在两种窗口尺寸下选择本地文件、搜索、多选、进入文件夹、重试错误路径、创建目录、保存、取消和确认覆盖。通过 F2 打开文件窗口的“认识本页”，分别检查打开、另存、创建目录和选目录的提示。用“指着问”点已启用的按钮和文件行，断言没有打开文件、更改选择或执行写入。检查 `files-` 和 `compact-files-` 截图 |
| `-CoachManualOnly` | 用 1280×800 窗口完成“城市交通”，并抽查小窗口。使用与普通项目相同的表单。手动输入项目名和正文列，从应用内文件浏览器打开语料，选择短语词表、节点和下游端口，勾选导出格式。查看 `coach-manual.csv`。按 `manual-targets.jsonl` 里的步骤、点击序号、命中区域和截图逐次核对。再隐藏精灵，重建一个普通空项目，按同一顺序点击，通过滚轮查找屏外的控件。核对 `manual-independent.csv` 中的 18 处对照结果 |
| `-CoachManualExtraOnly` | 用 724×501 窗口完成“电池专利”，用 1280×800 窗口完成“机构研究”并抽查小窗口。核对共现窗口、每文档关键词数和逐篇原文。查看 `coach-manual-extra.csv`、`manual-targets.jsonl` 和 `manual-patents-`、`manual-institutions-` 截图。另两个 `*-independent.csv` 分别记录这两课隐藏精灵后的逐步对照 |
| `-CoachIndexOnly` | 独立运行，在宽窗口对全部操作逐一按 F2、按名称检索、进入「带我去」，核对到达页面或指南章节。`coach-locations.json` 记录入口和当前前置条件。另将 63 种节点各添加到草稿一次并用 Ctrl+Z 还原，生成 `coach-additions.json`。导航检查不执行需确认的动作 |
| `-CoachSearchOnly` | 可独立运行。检查 `coach-index.json`，按操作或课程全名、“添加＋节点名”、“节点名 字段名”搜索时，目标都应排第一（`rank` 为 1）。参数另验“节点 ID 字段 ID”。回放取消删除和追加导入、保护练习草稿、中文提问、设置及依赖字段定位、撤销重做。核对数字、开关和下拉选项的定位、预填、取消及应用。查看 `verified.txt`、`search-` 和 `compact-search-` 截图 |
| `-TutorialOnly` | 进入三个参考项目，核对首篇原文、教程给出的数字和目标表。在小窗口用键盘分别改最小词频、共现窗口和每文档关键词数，重跑并比较两次归档。检查 `tutorial-runs.csv` |
| `-PickersOnly` | 逐帧检查语料库长菜单、取消、重开、鼠标、减少动画和键盘操作。175% 缩放下对照 `positions.csv` 和 `opening-040.png`。小窗口选择末项时，用 `last-positions.csv` 检查文字跟随展开边缘的轨迹 |
| `-ModalsOnly` | 在项目概览和语料库检查弹窗开关、叠加指南、后台忙碌、延时提示和文件拖放。宽屏深色玻璃与紧凑浅色窗口的 `modal-layout.csv` 记录布局和相对弹窗打开前的最大边缘位移（物理像素）。`wide-home-hover.png` 应没有背景按钮提示，`wide-home-foreground-tip.png` 应显示查找框内的关闭提示 |
| `-RoutesOnly` | 按[图解案例](native-tour.md)构造对照路径，保存 `routes.json.gz` |
| `-ExtensionsOnly` | 迁移与复核、安装随包插件，在节点库按插件标识搜索并添加，核对 `plugin-node-library` 截图。从 YAKE 长菜单键盘选择 NC-Value、保存、执行并检查术语和 Wasm 结果 |
| `-ModelsOnly`、`-SemanticOnly` | 模型中心或语义向导。提供测试模型后检查 EmbedRank、MMR、词序和原文查证 |

全量回放也运行弹窗检查。概览和语料库的拖放区带有透明边框。打开弹窗或执行任务时，保留拖放区，只禁用拖放命中。这样可以维持页面尺寸、滚动位置和子控件状态。回放的 `left`、`top`、`width`、`height` 使用逻辑像素，概览记录首张卡片，语料库记录范围选择器。`drift_px` 还会比较其余概览区块的四条边。

插件与算法验收可使用完整或扩展回放的根目录。`--report` 必须是新文件。若同时传入 `--dist`，脚本会从发行物中提取 Compute 进行对照。示例程序以 [Wasm 指南](wasm.md)为准。

```powershell
$replay = 'D:\tests\tf-replay-xxxxxxxxxxxx'
$report = Join-Path $env:TEMP ("tf-plugin-" + [guid]::NewGuid() + ".json")
bun scripts/verify-extension-replay.mjs $replay --dist dist/native --report $report
```

## 语义分析回归

常规测试不下载模型。将下列环境变量指向一份已校验的 BGE Small 中文 INT8 模型目录，可在隔离工作区导入副本，完成真实推理、地图、追加检索与向量复用测试。原模型保持只读。

```powershell
$env:TEXTFLOW_TEST_MODEL_SOURCE = 'D:\TextFlowModels\bge-small-zh-v1.5-int8'
bun run test:workflows
bun run smoke:desktop:real
```

若要复核语义节点里的阈值、候选数和聚类迭代，按[在本机复核语义参数](workflow-parameters.md#在本机复核语义参数)运行 `bun scripts/verify-node-semantic.mjs`。它使用已经下载并校验的模型，对照独立复算的余弦与排序，并检查重复运行的结果。

对随包程序做八模型验收时，可将 `--model-dir` 指向新建的空目录，核对报告里的 `bundled` 字段。独立计时程序和源码推理测试仍需单独准备用户模型库，参阅[推理评测](benchmark-inference.md#复现)。性能对照见[计算引擎基准](benchmark.md)。[中英文关键词评测](benchmark-keywords.md)说明如何准备两个固定测试集、复算 F1 和去重指标、比较 1 与 6 线程的结果表和冷暖缓存。评测语料留在仓库外。两种分发包仅附带评测汇总 `tools/inference-bench/results/keywords-windows-x64.csv`。更新时先复核列名、测试集指纹、统计值和隐私字段，再按 LF 换行计算 SHA-256，更新 `tools/native-dist/src/package.rs` 的允许值并跑打包验收。

### 验证 Vulkan 两条计算路径

需要兼容的 Windows x64 设备、已核验的本地模型库和含模型的 Studio 便携目录。运行前将 `TEXTFLOW_MODEL_DIR` 指向已安装的模型库，将 `$app` 设为解压后的便携目录。日常测试默认无需显卡。单独设置 `TEXTFLOW_TEST_VULKAN=1` 后，缺少模型或无法初始化 GPU 会导致对应专项测试失败。

```powershell
$env:TEXTFLOW_TEST_MODEL_SOURCE = Join-Path $app 'bundled-models\bge-small-zh-v1.5-int8'
$env:TEXTFLOW_TEST_VULKAN = '1'
try {
    foreach ($mode in '0','1') {
        $env:TEXTFLOW_GPU_FORCE_TILED = $mode
        cargo test --locked --release -p textflow-infer --test specialized gpu_models -- --ignored --nocapture
        if ($LASTEXITCODE) { throw 'GPU model test failed' }
        bun run test:workflows -ApplicationRoot $app -ReleaseTests
        if ($LASTEXITCODE) { throw 'GPU workflow test failed' }
        bun run smoke:desktop:real -ApplicationRoot $app -ReleaseCapture -SemanticOnly
        if ($LASTEXITCODE) { throw 'GPU desktop replay failed' }
    }
} finally {
    $env:TEXTFLOW_TEST_VULKAN = $null
    $env:TEXTFLOW_TEST_MODEL_SOURCE = $null
    $env:TEXTFLOW_GPU_FORCE_TILED = $null
}
```

自动模式只有在设备满足要求时才会选用 `vk-coop`。强制分块模式必须显示 `vk-tiled` 和 FP32。回放从下拉菜单选取真实选项，检查主题地图的 18 篇文档，再复用 18 条文档向量完成一次新查询。协议 2 的普通客户端仍收到 `ready`。本机宿主显式传入 `--defer-gpu-weights` 时，先接收 `gpu_ready` 和设备配置，首个请求才触发权重加载。

## Windows 分发

默认只生成 Studio 便携 ZIP 和 `SHA256SUMS`。便携包自带 Compute、推理程序和 8 个本地模型，无需安装 NSIS。模型、分词器及配置合计约 1.54 GB。构建机默认按固定修订从模型仓库获取并校验，用户首次使用无需联网。若已准备好本地文件，可在打包前设置 `$env:TEXTFLOW_BUNDLE_SOURCE = 'D:\TextFlowModels'`。指定绝对路径，下面按模型编号分目录存放三个文件，可直接使用已安装的模型库或完整发行包的 `bundled-models`。显式指定时缺失或校验失败会终止构建，绝不回退到联网下载。构建机要为应用目录、压缩包、临时副本和验证解压预留空间。

```powershell
bun run build
bun run test:package
```

仅在明确要求时添加对应开关，两项互相独立。每次构建后仍执行 `bun run test:package`。

| 额外产物 | 构建命令 |
| --- | --- |
| Windows 安装程序 | `bun run build -Installer` |
| 独立 Compute 压缩包 | `bun run build -StandaloneCompute` |

明确需要两项时可同时传入两个开关。自定义 NSIS 路径可用 `bun run build -Installer -MakeNSIS 'D:\tools\NSIS\makensis.exe'`。只编译 Compute 和推理程序可用 `bun run build:compute`。

构建脚本编译静态 MSVC 运行库版本、示例插件和第三方清单。Rust 工具 `textflow-dist` 检查程序导入表、教学资源和压缩包内容。只分发本次 `dist/native/SHA256SUMS` 列出的文件和清单本身。目录中同版本的旧可选包会保留，未选中时不进入清单。不同版本的安装文件和压缩包请分目录保存。打包只选取 `tools/native-dist/src/bundles.rs` 核准的清单文件，生成 `bundled-models.json` 和 `model-licenses/`，跳过用户安装记录、加速库和其他文件。更新模型时需复核来源、摘要、再分发条件与声明。权重不进入 Git。

多个检出目录可以共用 `CARGO_TARGET_DIR`。请在要构建的检出目录里运行打包和校验命令。工具在启动时查找当前工作区，清单与发行文件均以这份源码为准。

`bun run test:package` 按清单校验本次发行物，默认运行便携版内的 Compute、Wasm 和 Studio 自检。逐件检查模型文件和来源，在空用户库运行中文 FP32 检索和 INT8 样例。清单含独立 Compute 包时从该包运行命令行测试。清单含安装程序时还会用 NSIS 测试模式在临时目录验证安装、损坏检出、重装修复和卸载保护。需要 JSON 报告时使用 `cargo run --locked --release -p textflow-dist -- verify dist/native <新报告路径>`。

构建完成后，复制日志末尾 `Staged application` 指向的目录，对实际资源再做一次交互验收。

```powershell
$app = 'D:\build\target\native-stage-xxxxxxxxxx\studio'
./scripts/test-native-workflows.ps1 -ApplicationRoot $app -ReleaseTests
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -FilesOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -PickersOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -ModalsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -NodesOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -PortsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -FeedbackOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -TopicsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -NodeLibraryOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -IntroductionOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -PageToursOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -AssistantLayersOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -FirstCourseOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachManualOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachManualExtraOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachToolsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -OrbOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachPathsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachLabsOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachSearchOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -CoachIndexOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -TutorialOnly
```

## 版本与发布

合入 `main` 会运行 [Windows CI](../.github/workflows/ci.yml)。[标签发行工作流](../.github/workflows/release.yml)只构建并附加 Studio 便携 ZIP 和 `SHA256SUMS`，推送 `main` 本身不会替换已发布的文件。

1. 为新版本选择未使用的版本号。历史标签 `v0.2.0` 对应 2026 年 5 月发布的旧版，保留该标签和文件供历史项目核对。
2. 修改 `textflow.config.json`，执行 `bun run config:sync`。核对工作区及相关工具的 Cargo 锁文件，运行 `bun run config:check`，更新[变更记录](../CHANGELOG.md)和用户文档。
3. 完成上面的测试和打包验证后，在准备发布的提交上使用与产品版本一致的 `v<版本号>` 标签。推送标签会触发构建并创建 GitHub Release 草稿。核对便携 ZIP、`SHA256SUMS` 和版本说明后再发布。

## 文档和 Wiki

维护[文档索引](README.md)及各主题的 Markdown 源文件。桌面 F1 帮助会在编译时嵌入用户手册，打包工具也会整理离线副本。`WORKFLOW-PARAMETERS.md` 随两种程序分发，Studio 另附 `START.md` 和 `TUTORIAL-SAMPLES.md`，分别来自 `docs/native-start.md` 和 `docs/tutorial-samples.md`。验收时会检查相互链接，并直接从 `COMPUTE.md` 读取词频示例，核对按文档数筛选不会删掉另一张表的词项。变更用户手册后需要重新构建并执行 `bun run test:package`。

`bun run wiki` 在本地生成 `out-wiki`。用 `bun test ./scripts/tests/wiki.test.mjs` 检查链接、页面冲突和手工编辑保护。推送文档到 `main` 后，[同步工作流](../.github/workflows/wiki-sync.yml)会更新 [GitHub Wiki](https://github.com/tylevnovik/TextFlow/wiki)。它只清理能确认由工具生成且未经人工编辑的旧页。同步遇到同名手写页面时会停止，请先对照源文件和 Wiki 历史保留需要的修改。

## 新手操作与导入回放

工作流和回放都使用独立项目。请同时运行 `./scripts/smoke-native.ps1 -PortsOnly`，分别核对两端点选、双表连接、路由的五个输出、非法端口、撤销、重做、保存与重新打开。使用 `-FilesOnly` 时会读取合成的 `fixtures/reader-stores.xlsx`，第二张表含三行资料，首列为带补零格式的整数。回放检查读取设置的切换与入库值。

### 从一句问题到第一张能解释的表

新增短练习文件为 `resources/coach/short.csv`，构建时核对文件清单、长度、摘要、表头和行数。原生回放用隔离工作区中的实际控件、表单和结果。

| 回放 | 核验点 |
| --- | --- |
| `-IntroductionOnly` | 项目搜索命中与空搜恢复，短练习的空项目、预览、统计、命中原文和退出后保留结果。覆盖 1280×800 和 724×501。 |
| `-FirstCourseOnly` | 手动搭建完整课程。核对两次正式运行，取消新建后转入个人练习，检查原项目未变，个人项目为空。 |
| `-CoachSearchOnly` | 原问题、对应术语及其他说法的 F1 首篇、F2 首选与候选数、精灵回答，口语触发快速统计、实际导出，以及转为草稿时预览和取消。见 `beginner-questions.json`。 |
| `-CoachToolsOnly` | 粘贴含末尾换行的正文列，暂停后只提交部分映射，再确认修复并建词表。 |
| `-CoachPathsOnly` | 提前保存两个输入节点、继续补至 7 和 9 个节点，筛选非首词后核对次数、篇数与原文，导出实际 CSV。 |

完整手动搭建的校验仍走原有的三套课程与独立操作回放。

### 小窗口里的操作精灵

使用 `scripts/smoke-native.ps1` 分别运行下列模式。验证程序在同一帧比对真实控件、卡片和小球的边界，随后通过 GPUI 派发输入事件。尺寸为逻辑像素。

| 模式 | 核对内容 |
| --- | --- |
| `-NodeLibraryOnly` | 从 720 × 500 到 1280 × 800，搜索“统一写法”、重新展开卡片、点击“添加到画布”。检查草稿只增加一个规范化节点，撤销后恢复原图。 |
| `-ModelsOnly` | 用 `-ApplicationRoot` 指向含内置模型的 Studio，覆盖 11 种尺寸。每次点 BGE 中文 INT8 的“校验”后检查验证状态，刷新后再测下一个尺寸。未提供内置模型时检查详情、导入和下载入口的边界，无须下载。 |
| `-IntroductionOnly` | 在 724 × 501、800 × 600 和 1050 × 670 核对焦点输入框及“更新预览”，退出后检查预览与模板未改变。 |
| `-CoachPathsOnly` | 在紧凑图表中核对数值、选中项和图表切换，点击第二根图条后检查返回表格的记录及数字列，再按 Ctrl+F 检查搜索框焦点与位置。 |
| `-AssistantLayersOnly`、`-OrbOnly` | 检查主动拖动、收放、弹窗层级、点选说明和偏好设置。 |

### 导入语料前先核对记录数

运行 `bun run test:workflows` 覆盖问卷三种策略、缺少正文、混合表、超出前三行的有效记录、编号冲突和事务回滚。运行 `./scripts/smoke-native.ps1 -FilesOnly` 可在普通及紧凑窗口复现混合导入，验证无法直接提交零行文件，使用建议后能切换到按编号去重并保留每份答卷。

### 从快速统计转入工作流

在备好原生资源的工作区执行 `bun run test:workflows`。其中的 `quick_draft_reopens_with_the_same_order_rules_and_actual_results` 在临时项目中从 7 篇选取 3 篇，保存、重启并运行转换出的流程，核对文档顺序、原流程及八张输出表。「充电」应为 2 次，覆盖 2 篇。两张机构表中的贡献应为对应篇数的一半。

`bun run smoke:desktop:real` 的原生 GPUI 回放覆盖试切后统计全部、隐藏并恢复关键词设置、继续调整、取消转换、三种返回路径、排序、新草稿、Ctrl+K 和撤销。可检查 `compact-quick-trial.png`、`compact-quick-draft.png` 和 `quick-draft-check.png`。

### 立场、情感与零样本分类的输入、证据和人工核定

- 单元测试覆盖模型输入切换、中文和混合字符的分窗、超长窗口重试、分差阈值、归档定位、旧版分数、重复送审、跨节点及跨运行隔离、人工更正、重新打开与 CSV 防公式处理。
- 在独立测试目录中设置 TEXTFLOW_NATIVE_RESOURCES、TEXTFLOW_INFER_BIN 和 TEXTFLOW_TEST_CLASSIFIER_SOURCE，分别指向资源目录、已编译的推理程序和获准的 minilm-xnli FP32 离线模型目录。不要使用个人模型库。运行 `cargo test --locked -p textflow-core --test semantic_workflow classification_review_real_model_archive_and_reopen -- --ignored --nocapture` 即可复测 12 条停车意见、长文尾句、8 条重复送审、重新打开和复核 CSV。
- 带随包模型运行标准 GPUI 语义回放时，也会验证分类输入、紧凑窗口、分窗证据、两次送审、核定和实际导出内容。
