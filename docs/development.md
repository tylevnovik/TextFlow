# 开发、构建与验证

桌面用户请先看[入门](native-start.md)。开发者在 Windows PowerShell 或 PowerShell 7 的仓库根目录中执行下面的命令。所有开发、测试和打包步骤都可以在不含 `deprecated/` 的检出中运行。

先用 `cargo xtask board` 查已有任务，再从[架构地图](architecture.md)定位职责，按[开工前检查](architecture/parallel.md#开工前检查)核对直接依赖、使用方、运行时约定和写入范围。工作区和锁文件只由当前任务的负责人修改。依赖方向由 [architecture.rs](../tools/xtask/src/architecture.rs) 限制，覆盖产品成员间的目标条件、可选依赖、构建和测试依赖。工具检查读取声明，不负责运行时的文件访问、协议或缓存一致性。节点注册另由 `cargo test --locked -p textflow-studio --features capture current_node_inventory` 校验，见[节点清单](node-audit/current/README.md)。

## 开发机

- 安装 Git、rustup、Visual Studio 的“使用 C++ 的桌面开发”工作负载和 Windows SDK。选择 x64 MSVC 目标。D3D11 着色器构建使用 SDK 的 `fxc.exe`。
- `rust-toolchain.toml` 固定 Rust 1.101.0、rustfmt、Clippy 和示例插件所需的 `wasm32-unknown-unknown`。在仓库根目录运行 `cargo xtask --help` 查看任务，给任意子命令加 `--help` 查看参数。首次运行会按 [独立锁文件](../tools/xtask/Cargo.lock) 编译 [Rust 开发工具](../tools/xtask/src/main.rs)。
- 生成安装程序需要 NSIS 3。构建工具从 PATH、Program Files (x86) 和当前用户的 Programs 目录寻找 `makensis.exe`，也可以显式传入 `--make-nsis`。
- 首次构建要下载 Rust 依赖并编译 GPUI。磁盘紧张时，可在新终端将 `$env:CARGO_TARGET_DIR` 设为另一个卷的绝对路径。临时工作区和模型库可分别通过 `TEXTFLOW_WORKSPACE_ROOT`、`TEXTFLOW_MODEL_DIR` 隔离。
- 工作区和独立开发工具使用各自的 Cargo 锁文件。控件库和 D3D11 渲染器都直接引用 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass)。升级时同步更新 [Cargo.toml](../Cargo.toml) 两处 `rev` 和锁文件，执行组件库测试和 `--pickers-only`、`--modals-only` 原生回放。发行清单会检查二者实际解析到的提交号。
- 版本以 `textflow.config.json` 为准。修改后执行 `cargo xtask config-sync` 并核对锁文件。开发和回放命令使用已入库的[教学资源](sample-projects.md)，不会访问开发者语料。

```powershell
rustup show active-toolchain
cargo xtask config-check
$env:TEXTFLOW_WORKSPACE_ROOT = Join-Path $env:TEMP ("tf-dev-" + [guid]::NewGuid())
cargo xtask dev
```

## 回归测试

先按[分工和验收阶段](architecture/parallel.md#集成和交接)选命令。开发时跑受影响包、调用方和专项回归。集成人在最终版本上统一执行适用套件。下表列出检查范围，单张任务卡无需逐行执行。仓库根目录的 [Cargo 别名](../.cargo/config.toml) 启动独立工具包，开发工具的依赖不会进入 Studio 或 Compute 的发行包。

| 命令 | 检查范围 |
| --- | --- |
| `cargo xtask board` | 从当前 Git 仓库的[本地项目看板](architecture/board.md)查看任务状态、依赖与冲突。用 `board list --ready` 筛选可认领任务，`board export` 生成交互看板与 Markdown |
| `cargo xtask architecture --for compute apps/native/src/coach` | 从本地清单查询直接与间接依赖、反向使用者、适用引导和候选测试。加 `--json` 可供脚本读取 |
| `cargo xtask architecture` | 离线读产品 Cargo 元数据，检查直接依赖、GPUI 双重固定和[架构图](architecture/dependencies.md)。仅在确认变更后用 `--write` 重建图 |
| `cargo xtask lint` | 先做架构检查，再检查应用工作区及开发工具包的 Rust 格式和所有特性、目标的 Clippy，警告视为错误 |
| `cargo xtask test-desktop` | `cargo test --locked --workspace --all-features`，覆盖整个应用工作区的普通测试。实际窗口回放另选 `smoke` |
| `cargo test --locked --workspace` | 默认特性 |
| `cargo xtask test-tools` | 第三方清单、独立推理计时、配置同步、教学语料、关键词评测、语义与插件验收工具、Wiki 转换 |
| `cargo test --locked --manifest-path plugins/rust/Cargo.toml` | 插件 SDK 和示例 |
| `cargo test --locked -p gpui-liquid-glass --lib` | 组件库与长菜单回归 |
| `cargo run --locked -p textflow-dist -- resources` | 校验法条全文和三份法规摘录 CSV，从公共模板与分项目增量恢复三个 NASA 题录项目并核对内容 |
| `cargo xtask test-workflows` | Core 七组集成测试中默认忽略的用例，排除外部 `field_cases::`。包括项目、迁移、教学流程、节点连接、增量、Wasm、重放和语义任务 |
| `cargo xtask smoke` | 需要图形桌面，执行窗口操作、工作流及项目读写对照 |

### 查询改动影响

`--for` 接受包名（可省略 `textflow-`）和当前检出内的已有路径。每次从产品工作区以及 `tools/`、`plugins/` 下的独立工作区读取本地依赖声明，条件、可选、构建和测试依赖都计入。输出不包含第三方库。包级查询只列到包目录，传入文件可继续找到子目录规则，包括 `pipeline.rs` 同级的 `pipeline/AGENTS.md`。

`--json` 的 `targets` 按输入顺序给出 `dependencies` 和 `consumers`，二者各分 `direct` 和 `indirect`。`guides` 从根到局部排列，`review` 摘取各文件 `## 开工前核对` 下的第一段。`local_test` 和 `consumer_tests` 提示本包和直接使用者的测试，命令不会自动执行，仍须按实际影响完成联调。

新增包时在负责该包的局部 `AGENTS.md` 中写明要核对的运行时约定。`cargo xtask test-tools` 会逐包检查是否能找到这段说明。同一目录下共用接口的多个包可以共享一份说明。

`product_map_current` 只表示产品依赖图是否与当前声明一致。查询不写图，不能与 `--write` 合用。任一目标无法定位时整次查询失败。产品检查和 `--write` 保持独立，新增开发工具不会因此成为允许的产品依赖。

### 原生回放

不指定场景的 `cargo xtask smoke` 在窗口回放成功后还会执行工作流套件。相同提交、资源、模式和输入下，默认回放完整通过即可记录这项覆盖。只需工作流测试时直接跑 `cargo xtask test-workflows`。带 `--files-only` 等场景开关的回放不含该套件，回放中断也不能据此认定工作流通过。

图形回放使用带 `capture` 特性的专用程序和临时目录。查看末尾输出的 `frames` 目录、`verified.txt` 以及桌面和紧凑窗口的截图。正式发行程序不启用回放。每次给 `cargo xtask smoke` 传入一个场景开关，分别检查对应的报告和截图。原有的 `scripts/smoke-native.ps1` 和 `scripts/test-native-workflows.ps1` 只转发参数，仍兼容旧命令。以下命令可直接从源码运行，前五组覆盖开屏导览、法条练习、主动查看页面介绍、弹窗交互和首次完整练习。`--coach-labs-only` 另需完整 Studio 包中的 `bundled-models` 和 `term-share.wasm`，按[Windows 分发](#windows-分发)中的命令传入 `--application-root`。

```powershell
cargo xtask smoke --opening-only
cargo xtask smoke --introduction-only
cargo xtask smoke --page-tours-only
cargo xtask smoke --assistant-layers-only
cargo xtask smoke --first-course-only
cargo xtask smoke --node-library-only
cargo xtask smoke --coach-only
cargo xtask smoke --files-only
cargo xtask smoke --coach-manual-only
cargo xtask smoke --coach-manual-extra-only
cargo xtask smoke --coach-tools-only
cargo xtask smoke --orb-only
cargo xtask smoke --coach-paths-only
cargo xtask smoke --coach-search-only
cargo xtask smoke --coach-index-only
```

要保存手动练习中每次指向控件时的截图，可在当前 PowerShell 会话将 `$env:TEXTFLOW_CAPTURE_MANUAL_ALL = '1'`，再运行 `--coach-manual-only` 和 `--coach-manual-extra-only`。按 `manual-targets.jsonl` 的 `frame` 字段查同名 PNG。默认只对节点搭建和连线阶段抽取部分截图，仍会核对每个目标。每次输入、滚动或按键不单独计为一个目标。

| 开关 | 场景 |
| --- | --- |
| `--opening-only` | 在 1280×800 和 724×501 核对欢迎动画、开屏导览、其他工具、查法条与独立分析。对照[开屏与案例截图](#从一句问题到第一张能解释的表)，检查阅读时工作台状态不变，操作后提示跟随真实结果。 |
| `--introduction-only` | 跳过开屏导览，核对“选择练习”的四个入口。点“认识本页”检查项目页，浏览练习后按 Ctrl+N 新建普通空项目。拖入“阅读笔记.csv”，核对 18 条法规摘录的预览和正文映射，确认取消后未导入。小窗口另查 63 条原文中的“退货”，检查取消、重开与临时统计。转到空白个人项目并收起精灵，独立导入阅读笔记，查“乘客”的 7 次命中和 4 条原文。核对 `introduction.csv` 和 `intro-`、`compact-intro-`、`compact-short-`、`independent-notes-` 截图 |
| `--page-tours-only` | 关闭自动介绍，在未运行的参考项目中分别以 1280×800 和 724×501 逐页点“认识本页”。逐站测量 11 个主页面的高亮区域、精灵卡和球的位置。再打开新建项目、两级复核和两级对照实验表单，逐个认识字段后取消。核对输入框、按钮全部露出，介绍期间未提交表单，工作区和草稿未改动。查看 `page-tours.csv` 和文件名含 `page-tour-`、`form-tour-` 的原生截图 |
| `--assistant-layers-only` | 在两种窗口尺寸下打开表单、全局查找、指南、资源监控、确认框和下拉菜单。核对悬浮球与卡片的位置、拖动时没有误点底层按钮、查找字段保留草稿、隐藏球后 F2 能找回。检查 `layers.csv` 和 `layers-`、`compact-layers-` 截图 |
| `--first-course-only` | 保留“首次自动介绍”，在“选择练习”里选“从头搭一个工作流”，切换三个主题，确认浏览不会创建项目或消耗页面介绍。点“搭建 · 轨道交通”，自行命名并创建空项目，完成 18 个阶段。按 Ctrl+N 检查普通介绍恢复，取消新建后仍保留两次运行。转入个人练习，核对新旧项目相互独立。查看 `introduction.csv`、`coach-manual.csv`、`manual-targets.jsonl` 和 `first-choose-course`、`first-own-files` 截图 |
| `--orb-only` | 在真实窗口用悬浮球提问、查找、定位和代开设置。检查点选说明与连续点击不会操作底层控件，表单草稿和焦点保留，表格、页面和工作流说明对应实际所指元素。查看 `orb-` 和 `compact-orb-` 截图，覆盖浅色、深色、玻璃和纯色 |
| `--node-library-only` | 在两种窗口尺寸检查“常用”6 项和 8 个用途分组、跨组搜索、空结果、改名、左右切组和上下浏览。分别用按钮、Enter、Ctrl+Enter 添加节点，核对撤销和重做。切换 RTen 与并行 RTen，检查新方案和新节点读取默认值，已有流程保持不变。这组不执行模型推理。查看 `node-library.jsonl` 和 `node-library-common-tokenize`、`compact-node-library-search-preview`、`compact-node-library-enter`、`compact-node-library-ctrl-enter`、`node-library-complete` 截图 |
| `--nodes-only` | 打开已存模板与目录中的每个节点，验证原样应用、分页表单、有效参数、默认值、项目候选和小地图。查 `node-editors.csv` 及两种尺寸的 `controls-`、`compact-`、`map-` 截图。回放逐项检查表单焦点和目标可见性，定位结果写入 `node-coach.csv`。直接、依赖、组合、只读的总项数应与当次内置及动态节点的全部参数相符，不应出现“未找到” |
| `--ports-only` | 点选端口，核对两组输入输出、条件路由的五个输出、反向发起连线、说明、取消、撤销、缩放和保存重开。撤销第二条连接，再用原菜单恢复，对照四个端点标识。查 `paired`、`menu`、`five-outputs`、`bridge`。 |
| `--feedback-only` | 向空项目拖入合成门店评价 `fixtures/feedback.csv`。从 9 行中导入 7 篇，筛出城东 3 篇，在快速统计和点选端口搭出的工作流中分别核对“充电”出现 2 次、涉及 2 篇。检查精灵让开重试按钮，并通过 F2 从三篇试切转为七篇统计、恢复单字评价、继续调整。 |
| `--topics-only` | 运行 NMF 和 LDA，核对主题质量、代表与边界文档、逐年分布和历史比较。查 `topic-`、`compact-topic-years`。 |
| `--coach-only` | 三套法规练习各做 18 步。在空项目中选对应 CSV，核对正文、18 条摘录、两次运行、对比和目标表导出。练习期间点侧栏换页，用快捷键返回，确认仍可继续。检查取消确认、恢复映射、撤销节点和短语冲突，恢复已导出的练习不应再次写文件。查看 `coach-steps.csv` 和 `coach-`、`compact-coach-` 截图 |
| `--coach-tools-only` | 在映射表单中输入两行正文列，点“收起引导”，确认表单、焦点和输入保留，预览未变。再按 Esc 取消编辑，恢复时应能点“使用建议”，等待用户确认导入。另查拖动精灵、表单内 F2 找字段、切换项目和恢复进度。核对 `coach-placement.csv`、`coach-playback.csv`、`coach-playback-steps.csv` 和 `compact-coach-paused-mapping` 截图 |
| `--coach-paths-only` | 与“阅读笔记.csv”一样，“自选语料.csv”从 `resources/coach` 下的 `transport.csv`、`batteries.csv`、`institutions.csv` 各取前 6 条，编号加 `NOTE-`，列名统一为 `id,title,text,year,institution`。把这份独立文件拖入空白项目。用普通控件和快捷键完成个人资料 14 步，检查提前保存、收起后继续编辑、撤销与重做、筛选词项和原文。首行“城市”应为 33 次、12 篇，筛选“乘客”应为 7 次、4 篇。取消导出后重试并核对 CSV。再做历史产物、快速统计和项目停用词三个工坊。查 `coach-paths.json` 中四条进度和 `paths-`、`paths-compact-` 截图。另五项工坊见下一组 |
| `--coach-labs-only` | 用完整 Studio 包另测五个工坊。核对原文与待复核建议。保存 2018 年语料视图，只显示 6 条轨道交通摘录，原项目仍有 18 条。另查资源与插件权限、BGE Small 中文 FP32 文件校验和语义流程预检、两组对照实验。检查 `coach-labs.json` 和 `paths-review-`、`paths-compact-view-`、`paths-plugin-permissions`、`paths-semantic-preflight`、`paths-experiment-comparison` 截图。此处取消安装示例插件，语义流程只做预检并撤销草稿 |
| `--files-only` | 在两种窗口尺寸下选择本地文件、搜索、多选、进入文件夹、重试错误路径、创建目录、保存、取消和确认覆盖。通过 F2 打开文件窗口的“认识本页”，分别检查打开、另存、创建目录和选目录的提示。用“指着问”点已启用的按钮和文件行，断言没有打开文件、更改选择或执行写入。检查 `files-` 和 `compact-files-` 截图 |
| `--coach-manual-only` | 用 1280×800 窗口完成“轨道交通”，并抽查小窗口。手动输入项目名，从文件浏览器打开语料，点“使用建议”后检查标题和摘要。添加短语、节点和连线，查看 T08 和 T10，比较两次运行。选“仅当前表”，只留 CSV，核对 31 行数据和“轨道交通”的 21 次、10 篇。按 `coach-manual.csv` 和 `manual-targets.jsonl` 逐次核对操作、命中区域和截图。再收起精灵，在独立空项目复做，核对 `manual-independent.csv` 的 18 处对照结果 |
| `--coach-manual-extra-only` | 用 724×501 窗口完成“电池回收”，用 1280×800 窗口完成“海绵城市”并抽查小窗口。核对 P01 标题与条文里的词距、R01 逐篇排名和机构统计。查看 `coach-manual-extra.csv`、`manual-targets.jsonl` 和 `compact-manual-batteries-`、`manual-batteries-`、`manual-institutions-` 截图。另两个 `*-independent.csv` 分别记录这两课隐藏精灵后的逐步对照 |
| `--coach-index-only` | 独立运行，在宽窗口对全部操作逐一按 F2、按名称检索、进入「带我去」，核对到达页面或指南章节。`coach-locations.json` 记录入口和当前前置条件。另将当前可添加的节点逐一加入草稿并用 Ctrl+Z 还原，生成 `coach-additions.json`。导航检查不执行需确认的动作 |
| `--coach-search-only` | 可独立运行。检查 `coach-index.json`，按操作或课程全名、“添加＋节点名”、“节点名 字段名”搜索时，目标都应排第一（`rank` 为 1）。参数另验“节点 ID 字段 ID”。回放取消删除和追加导入、保护练习草稿、中文提问、设置及依赖字段定位、撤销重做。核对数字、开关和下拉选项的定位、预填、取消及应用。查看 `verified.txt`、`search-` 和 `compact-search-` 截图 |
| `--tutorial-only` | 在“全部项目”逐一打开三个 NASA 题录项目，检查提示与实际文档、运行和结果表一致。在小窗口退出证据视图后，保持精灵卡片展开。即使它指向“工作流”，也应能点“项目概览”返回。分别改最小词频、共现窗口和每文档关键词数，重跑并比较两次归档。检查 `tutorial-runs.csv` |
| `--pickers-only` | 逐帧检查语料库长菜单、取消、重开、鼠标、减少动画和键盘操作。175% 缩放下对照 `positions.csv` 和 `opening-040.png`。小窗口选择末项时，用 `last-positions.csv` 检查文字跟随展开边缘的轨迹 |
| `--modals-only` | 在项目概览和语料库检查弹窗开关、叠加指南、后台忙碌、延时提示和文件拖放。宽屏深色玻璃与紧凑浅色窗口的 `modal-layout.csv` 记录布局和相对弹窗打开前的最大边缘位移（物理像素）。`wide-home-hover.png` 应没有背景按钮提示，`wide-home-foreground-tip.png` 应显示查找框内的关闭提示 |
| `--routes-only` | 按[多路径练习](native-tour.md)构造对照路径，保存 `routes.json.gz` |
| `--extensions-only` | 迁移与复核、安装随包插件，在节点库按插件标识搜索并添加，核对 `plugin-node-library` 截图。从 YAKE 长菜单键盘选择 NC-Value、保存、执行并检查术语和 Wasm 结果 |
| `--models-only`、`--semantic-only` | 模型中心或语义向导。提供测试模型后检查 EmbedRank、MMR、词序和原文查证 |

全量回放也运行弹窗检查。概览和语料库的拖放区带有透明边框。打开弹窗或执行任务时，保留拖放区，只禁用拖放命中。这样可以维持页面尺寸、滚动位置和子控件状态。回放的 `left`、`top`、`width`、`height` 使用逻辑像素，概览记录首张卡片，语料库记录范围选择器。`drift_px` 还会比较其余概览区块的四条边。

**核对圆角和材质**

Windows 的 `cargo xtask dev`、`cargo xtask smoke` 和 `cargo xtask build` 从 Cargo 锁定的 D3D11 源码生成着色器。工具在构建目录应用 [G3 转角](../tools/xtask/src/build/corners.hlsl)，调用 Windows SDK 的 FXC 编译并通过 `GPUI_SHADERS_DIR` 传给渲染器。缓存键含编译器与修改后的源码摘要。此过程不改 Cargo 源码缓存。直接用 Cargo 启动 Studio 会使用依赖自己的默认着色器，视觉验收请走上述入口。组件库与渲染器升级时需核对替换位置和生成的轮廓。

矩形直边与转角交界处的切向、曲率和曲率变化率连续。留足空间时延长过渡区，使对角线处的留白接近旧值。胶囊按短边限制过渡区。正圆保持原样。检查实体底色、边框、图片遮罩、玻璃轮廓和高光，尤其注意浅色窗口的语音浮层及展开的长音色菜单。

- 在 `--opening-only` 里对照同一页“文档频次”的小窗截图。先看浅色主题下的流动玻璃 `compact-reading-21-documents.png`，再看 `compact-reading-documents-dark.png`（深色玻璃）、`compact-reading-documents-solid.png`（浅色主题、纯色材质）和 `compact-reading-documents-restored.png`（恢复浅色玻璃）。切换时卡片、精灵球和高亮列的位置应保持不变。三张补充截图都对应第 21 段，`reading.json` 分别记录两个窗口的 34 段讲解。
- 对照 `--assistant-layers-only` 的 `layers-editor`、`layers-finder`、`layers-guide`、`layers-resources` 和带 `compact-` 前缀的小窗截图。再抽查 `--node-library-only` 的 `compact-node-library-dark` 和 `node-library-common-added`（检查画布与主工作区相接的右下角）、`--nodes-only` 的 `controls-years`、`--files-only` 的 `files-open`，以及 `--modals-only` 中主工作区与项目概览的卡片。
- 先按原尺寸观察，再放大四角，尤其检查 175% 显示缩放下的画面。直边接入转角时应平顺，高光与描边没有断点、亮缝、重影或露底。对照短提示和换行后的长提示，检查转角是否因卡片高度变化而变形。

插件与算法验收可使用完整或扩展回放的根目录。`--report` 必须是新文件。工具默认从 `dist/native` 中校验并提取 Compute，也可重复传入 `--dist` 对照多份发行物。示例程序以 [Wasm 指南](wasm.md)为准。

```powershell
$replay = 'D:\tests\tf-replay-xxxxxxxxxxxx'
$report = Join-Path $env:TEMP ("tf-plugin-" + [guid]::NewGuid() + ".json")
cargo xtask verify-extension-replay $replay --dist dist/native --report $report
```

## 语义分析回归

常规测试不下载模型。将下列环境变量指向一份已校验的 BGE Small 中文 INT8 模型目录，可在隔离工作区导入副本，完成真实推理、地图、追加检索与向量复用测试。原模型保持只读。

```powershell
$env:TEXTFLOW_TEST_MODEL_SOURCE = 'D:\TextFlowModels\bge-small-zh-v1.5-int8'
cargo xtask test-workflows
cargo xtask smoke
```

若要复核语义节点里的阈值、候选数和聚类迭代，按[在本机复核语义参数](workflow-parameters.md#在本机复核语义参数)运行 `cargo xtask verify-node-semantic`。它使用已经下载并校验的模型，对照独立复算的余弦与排序，并检查重复运行的结果。

在 Windows x64 上可用独立测试库验证 ORT CPU。将 `TEXTFLOW_TEST_MODEL_SOURCE` 指向 BGE Small 中文 INT8 模型目录，`TEXTFLOW_TEST_ORT_SOURCE` 指向 `microsoft.ml.onnxruntime.1.24.4.nupkg`，运行 `cargo xtask test-workflows`，检查离线安装、保存的引擎切换、七篇文档的缓存隔离和查询重算。另可在已安装 `ort-cpu-x64` 的测试库执行 `cargo xtask verify-semantic-release` 并加 `--accelerated`，对照 RTen、ORT CPU 和热缓存。

对随包程序做八模型验收时，可将 `--model-dir` 指向新建的空目录，核对报告里的 `bundled` 字段。独立计时程序和源码推理测试仍需单独准备用户模型库，参阅[推理评测](benchmark-inference.md#复现)。性能对照见[计算引擎基准](benchmark.md)。[中英文关键词评测](benchmark-keywords.md)说明如何准备两个固定测试集、复算 F1 和去重指标、比较 1 与 6 线程的结果表和冷暖缓存。评测语料留在仓库外。两种分发包仅附带评测汇总 `tools/inference-bench/results/keywords-windows-x64.csv`。更新时先复核列名、测试集指纹、统计值和隐私字段，再按 LF 换行计算 SHA-256，更新 `tools/native-dist/src/package.rs` 的允许值并跑打包验收。

### 验证 Vulkan 两条计算路径

需要兼容的 Windows x64 设备、已核验的本地模型库和含模型的 Studio 便携目录。运行前将 `TEXTFLOW_MODEL_DIR` 指向已安装的用户模型库，将 `$app` 设为解压后的便携目录。源码专项通过 Cargo 启动独立 worker，要求用户库的模型子目录含 `textflow-model.json` 安装记录。`$app/bundled-models` 由随包程序按只读来源校验，直接把它指定为用户库会在检测显卡之前报缺少安装记录。日常测试默认无需显卡。单独设置 `TEXTFLOW_TEST_VULKAN=1` 后，缺少模型或无法初始化 GPU 会导致对应专项测试失败。

```powershell
$env:TEXTFLOW_TEST_MODEL_SOURCE = Join-Path $app 'bundled-models\bge-small-zh-v1.5-int8'
$env:TEXTFLOW_TEST_VULKAN = '1'
try {
    foreach ($mode in '0','1') {
        $env:TEXTFLOW_GPU_FORCE_TILED = $mode
        cargo test --locked --release -p textflow-infer --test specialized gpu_models -- --ignored --nocapture
        if ($LASTEXITCODE) { throw 'GPU model test failed' }
        cargo xtask test-workflows --application-root $app --release-tests
        if ($LASTEXITCODE) { throw 'GPU workflow test failed' }
        cargo xtask smoke --application-root $app --release-capture --semantic-only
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

两版 Kokoro 共用 `textflow-infer` 内的 Rust CPU 实现，各自使用独立的 W8 权重。发布工作流在打包前准备两版文件。手动构建时下载以下两个 sherpa-onnx 归档，核对 SHA-256 后分别解压。

| 归档 | SHA-256 |
| --- | --- |
| [kokoro-multi-lang-v1_1.tar.bz2](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-multi-lang-v1_1.tar.bz2) | `6875844c082121da6e448dcb1e7f22f579042589e48611907a7d4913e88bed62` |
| [kokoro-multi-lang-v1_0.tar.bz2](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-multi-lang-v1_0.tar.bz2) | `554078e536e7f426be00f3bda601307dbc26b3baa3607af962abe61fe167c25c` |

仅转换时使用隔离的 Python 环境、NumPy 2.6 和 ONNX 1.24。在仓库根目录运行 `python tools/kokoro/pack.py <1.1解压目录> <1.0解压目录> models`。工具校验输入、逐输出通道量化大矩阵、提取中英音色并建立英语词典索引。1.1 的 Michael、Fenrir 从 1.0 归档提取，对应单独发布的同名音色。按模型目录校验 `models/kokoro-zh` 的七个文件与 `models/kokoro-v1` 的六个文件。不要提交权重。已有同版完整目录时可跳过转换。

绿豆使用工作进程内的原生内核，构建机需支持 C++20 的工具链，Windows 使用与 Rust MSVC 相同的构建工具。无需为用户安装编译器。语音资源的文件名和许可见[语音说明](tts.md)。在已导入绿豆和两版 Kokoro 模型的隔离用户库中设置 `TEXTFLOW_MODEL_DIR`，并将 `TEXTFLOW_INFER_BIN` 设为本次构建的推理程序绝对路径，运行 `cargo test --locked -p textflow-core --test speech -- --ignored --test-threads=1` 校验双实例和历史原件。

默认只生成 Studio 便携 ZIP 和 `SHA256SUMS`。便携包自带 Compute、推理程序和 11 个本地模型，无需安装 NSIS。模型、分词器及配置合计约 1.74 GB。构建机默认读取本地转换的 Kokoro，其他模型按固定修订从模型仓库获取并校验，用户首次使用无需联网。若已准备好本地文件，可在打包前设置 `$env:TEXTFLOW_BUNDLE_SOURCE = 'D:\TextFlowModels'`。指定绝对路径，下面按模型编号分目录存放该模型的所有文件，可直接使用已安装的模型库或完整发行包的 `bundled-models`。显式指定时缺失或校验失败会终止构建，绝不回退到联网下载。构建机要为应用目录、压缩包、临时副本和验证解压预留空间。

```powershell
cargo xtask build
cargo xtask test-package
```

若 `dist/native` 已保存其他版本，用 `--output-dir` 把本次压缩包和校验清单放在单独的目录。验包时指定同一目录。工具仍会拒绝在同一个目录混放不同版本。

```powershell
$version = (Get-Content textflow.config.json -Raw | ConvertFrom-Json).product.version
cargo xtask build --output-dir "dist/$version"
cargo xtask test-package --output-dir "dist/$version"
```

安装程序和独立 Compute 包仅在明确要求时构建，两项开关互相独立。每次构建后仍执行 `cargo xtask test-package`。

| 额外产物 | 构建命令 |
| --- | --- |
| Windows 安装程序 | `cargo xtask build --installer` |
| 独立 Compute 压缩包 | `cargo xtask build --standalone-compute` |

明确需要两项时可同时传入两个开关。自定义 NSIS 路径可用 `cargo xtask build --installer --make-nsis 'D:\tools\NSIS\makensis.exe'`。只编译 Compute 和推理程序可用 `cargo xtask build-compute`。

构建脚本编译静态 MSVC 运行库版本、示例插件和第三方清单。Rust 工具 `textflow-dist` 检查程序导入表、教学资源和压缩包内容。只分发本次 `dist/native/SHA256SUMS` 列出的文件和清单本身。目录中同版本的旧可选包会保留，未选中时不进入清单。不同版本的安装文件和压缩包请分目录保存。打包只选取 `tools/native-dist/src/bundles.rs` 核准的清单文件，生成 `bundled-models.json` 和 `model-licenses/`，跳过用户安装记录、加速库和其他文件。更新模型时需复核来源、摘要、再分发条件与声明。权重不进入 Git。

多个检出目录可[串行复用编译目录](architecture/parallel.md#选择工作树和编译目录)。并发构建时分开设置 `CARGO_TARGET_DIR`，打包输出始终隔离。请在要构建的检出目录里运行打包和校验命令。工具在启动时查找当前工作区，清单与发行文件均以这份源码为准。

`cargo xtask test-package` 按清单校验本次发行物，默认运行便携版内的 Compute、Wasm 和 Studio 自检。逐件检查模型文件和来源，在空用户库运行中文 FP32 检索和 INT8 样例。清单含独立 Compute 包时从该包运行命令行测试。清单含安装程序时还会用 NSIS 测试模式在临时目录验证安装、损坏检出、重装修复和卸载保护。需要 JSON 报告时使用 `cargo run --locked --release -p textflow-dist -- verify dist/native <新报告路径>`。

构建完成后，复制日志末尾 `Staged application` 指向的目录，对实际资源再做一次交互验收。下面第一条默认回放包含 `cargo xtask test-workflows --application-root $app --release-tests`。若需单独诊断工作流，可直接运行这条测试命令，仍须完成回放。

```powershell
$app = 'D:\build\target\native-stage-xxxxxxxxxx\studio'
cargo xtask smoke --application-root $app --release-capture
cargo xtask smoke --application-root $app --release-capture --files-only
cargo xtask smoke --application-root $app --release-capture --pickers-only
cargo xtask smoke --application-root $app --release-capture --modals-only
cargo xtask smoke --application-root $app --release-capture --nodes-only
cargo xtask smoke --application-root $app --release-capture --ports-only
cargo xtask smoke --application-root $app --release-capture --figures-only
cargo xtask smoke --application-root $app --release-capture --feedback-only
cargo xtask smoke --application-root $app --release-capture --topics-only
cargo xtask smoke --application-root $app --release-capture --node-library-only
cargo xtask smoke --application-root $app --release-capture --introduction-only
cargo xtask smoke --application-root $app --release-capture --page-tours-only
cargo xtask smoke --application-root $app --release-capture --assistant-layers-only
cargo xtask smoke --application-root $app --release-capture --first-course-only
cargo xtask smoke --application-root $app --release-capture --coach-only
cargo xtask smoke --application-root $app --release-capture --coach-manual-only
cargo xtask smoke --application-root $app --release-capture --coach-manual-extra-only
cargo xtask smoke --application-root $app --release-capture --coach-tools-only
cargo xtask smoke --application-root $app --release-capture --orb-only
cargo xtask smoke --application-root $app --release-capture --coach-paths-only
cargo xtask smoke --application-root $app --release-capture --coach-labs-only
cargo xtask smoke --application-root $app --release-capture --coach-search-only
cargo xtask smoke --application-root $app --release-capture --coach-index-only
cargo xtask smoke --application-root $app --release-capture --tutorial-only
```

## 版本与发布

合入 `main` 会运行 [Windows CI](../.github/workflows/ci.yml)。[标签发行工作流](../.github/workflows/release.yml)只构建并附加 Studio 便携 ZIP 和 `SHA256SUMS`，推送 `main` 本身不会替换已发布的文件。

1. 为新版本选择未使用的版本号。历史标签 `v0.2.0` 对应 2026 年 5 月发布的旧版，保留该标签和文件供历史项目核对。
2. 修改 `textflow.config.json`，执行 `cargo xtask config-sync`。核对工作区及相关工具的 Cargo 锁文件，运行 `cargo xtask config-check`，更新[变更记录](../CHANGELOG.md)和用户文档。
3. 完成上面的测试和打包验证后，在准备发布的提交上使用与产品版本一致的 `v<版本号>` 标签。推送标签会触发构建并创建 GitHub Release 草稿。核对便携 ZIP、`SHA256SUMS` 和版本说明后再发布。

## 文档和 Wiki

维护[文档索引](README.md)及各主题的 Markdown 源文件。桌面 F1 帮助会在编译时嵌入用户手册，打包工具也会整理离线副本。`WORKFLOW-PARAMETERS.md` 随两种程序分发，Studio 另附 `START.md` 和 `TUTORIAL-SAMPLES.md`，分别来自 `docs/native-start.md` 和 `docs/tutorial-samples.md`。验收时会检查相互链接，并直接从 `COMPUTE.md` 读取词频示例，核对按文档数筛选不会删掉另一张表的词项。变更用户手册后需要重新构建并执行 `cargo xtask test-package`。

`cargo xtask wiki` 在本地生成 `out-wiki`。侧栏沿用文档索引的顺序，遇到子目录索引时会展开其下的指南。用 `cargo test --locked --manifest-path tools/xtask/Cargo.toml --lib wiki::` 检查链接、页面冲突和手工编辑保护。推送文档到 `main` 后，[同步工作流](../.github/workflows/wiki-sync.yml)会更新 [GitHub Wiki](https://github.com/tylevnovik/TextFlow/wiki)。它只清理能确认由工具生成且未经人工编辑的旧页。同步遇到同名手写页面时会停止，请先对照源文件和 Wiki 历史保留需要的修改。

## 新手操作与导入回放

工作流和回放都使用独立项目。请同时运行 `cargo xtask smoke --ports-only`，分别核对两端点选、双表连接、路由的五个输出、非法端口、撤销、重做、保存与重新打开。使用 `--files-only` 时会读取合成的 `fixtures/reader-stores.xlsx`，第二张表含三行资料，首列为带补零格式的整数。回放检查读取设置的切换与入库值。

### 从一句问题到第一张能解释的表

在 175% 显示器上用下面的附加检查覆盖 100%、125%、150% 三档。GPUI 只在回放窗口内切换测试比例，保持相同的逻辑视口，每次测量后恢复系统比例。只测试能放进当前渲染目标的较低比例。查看 `frames/scales` 中两种窗口的开场、预览行、正文、导出卡片，核对预览两列均可见、标题和正文相邻处没有重叠。

```powershell
$previousScale = $env:TEXTFLOW_CAPTURE_SCALE
try {
    $env:TEXTFLOW_CAPTURE_SCALE = '1'
    cargo xtask smoke --opening-only --release-capture
} finally {
    $env:TEXTFLOW_CAPTURE_SCALE = $previousScale
}
```

法条练习使用 `resources/coach/consumer.csv`，构建时核对文件清单、长度、摘要、表头和行数。材料与校验方法见[消费者权益保护法](consumer-source.md)、[三课法规摘录](workshop-sources.md)和 [NASA 题录](reference-data.md)。原生回放在隔离工作区操作真实控件。检查提示时，同时核对表单、画布、运行记录和导出内容。收起精灵后，应能在同一项目继续编辑，并在另一个项目用自选资料复做。

**开屏导览与首次操作**

1. 检查 `welcome-0450`、`welcome-1200`、`welcome-2650`、`welcome-4250`、`welcome-5700`。对照 `welcome-complete` 和减弱动效的 `welcome-still`，再看 `read-title`、`read-first-line`、`read-all`。第 2 页解释 Text 和 Flow。到第 8 页才露出导航。桌面和小窗分别检查 `start-01` 至 `start-12`、`tools-01` 至 `tools-09`。只读不应切换项目。检查显示全文、回看、滚动、焦点、Esc 跳过和重新进入。
2. 点“开始案例”，从 `compact-handoff-040` 到 `compact-handoff-3820` 看精灵指针移向“新建项目”。对照 `compact-pointer-paused`、`compact-pointer-replay` 和 `compact-pointer-still`。此时没有表单，用户点过新建才出现。取消后核对项目列表、当前项目和进度。查看 `opening-dismissed`、`opening-replay`、`opening-to-case` 和 `opening-cancelled`。
3. 再次进入。按 `frames/reading.json` 把 `reading-01-project-name` 到 `reading-34-new-source` 的讲解与 `case-00-create` 到 `case-17-finished` 的操作画面对照。每条记录的 `case` 对应操作，`step` 和 `total` 表示当前讲解的页码和总页数。核对按钮、标题、正文、焦点和位置。切换 TXT、JSON 的对照读法不能修改 CSV 预览。另用 `--files-only` 读取同一批条文实际生成的四种文件，核对整份、逐行、外层和记录路径的读数。
4. 在文件浏览器亲自选文件，预览后把正文映射改成 `text`，确认导入。试切后主动点“试切过程”，检查“为”被过滤的实际原因，再点“统计全部”。讲解不能提交表单、运行统计或替用户切换条文。对照 `case-09-next`、`case-11-question` 和 `case-12-compare`，读过两条全文再点“对照两条原文”。取消导出后重开，读回 CSV 检查 629 行和“退货”的 13 次、6 篇。
5. 对照 `independent-01-corpus` 至 `independent-17-receipt` 以及带 `compact-` 前缀的小窗版本。精灵收起后新建项目，拖入交通条文，仅取摘要。重点看 `independent-08-check`、`independent-08b-metadata` 和 `independent-09-imported`。补充映射保留编号、标题、年份和机构，不能改动正文。回读 221 行和“乘客”的 9 次、6 篇，确认上一份文件未改。
6. 需要逐帧检查时，为 `--opening-only` 单独设置 `TEXTFLOW_CAPTURE_WELCOME_MOVIE=1`（小窗，全程 30 帧每秒）、`desktop`（大窗，欢迎到命名项目）或 `check`（小窗，每秒 2 帧的预检）。`frames/welcome-motion/` 保存连续原生帧，`frames/chapters.tsv` 记录各段的起始帧、帧率和名称。录制时由回放脚本模拟阅读与点击，应用本身不会自动翻页。正常验证请清除此变量，另查 `frames/scales` 下两个窗口在 100%、125%、150% 的排版。

| [词频与文档频次](screens/consumer-counts.png) | [定位查看全文](screens/consumer-context.png) | [核对完整条文](screens/consumer-original.png) |
| --- | --- | --- |
| ![选中退货一行，书本图标获得高亮](screens/consumer-counts.png) | ![第二十四条，箭头指向查看全文](screens/consumer-context.png) | ![第二十五条，能看到末句和返回键](screens/consumer-original.png) |

三张图来自小窗的同一次开屏回放。对照 `compact-case-09-full-24` 和 `compact-case-11-full-25` 与同名的 `-end` 截图。回放将指针移到原文上，向下滚动检查最后一行。如果条文已经完整显示，滚动后画面应保持原位。关闭全文后，核对精灵先指出要读的内容，点击“继续”后再提示如何操作。

| 回放 | 核验点 |
| --- | --- |
| `--introduction-only` 导入与取消 | 在预览时收起再展开精灵，试“上一步”“继续”“直接操作”和“回看讲解”，再取消预览、重试。检查 `compact-short-preview`、`compact-short-discard-preview`。在快速统计中勾选试切，取消后重开并直接提交。对照 `compact-short-trial-option`、`compact-short-quick-cancelled`、`compact-short-quick-direct`。 |
| `--introduction-only` 词频与语境 | 看 `compact-short-unfiltered`、`compact-short-other-word`、`compact-short-no-match` 和 `compact-short-frequency`。全部 63 条中，“退货”排第 40，出现 13 次、涉及 6 条。对照 `short-evidence`、`short-same-article` 和 `short-other-article`，在同一条里切换位置或读 A56 都不能完成对照。 |
| `--introduction-only` 原文与导出 | 对照 `short-full-article-24`、`compact-short-article-25` 和 `compact-short-full-article-25`。A24、A25 各有 4 处。点“对照两条原文”再读解释。检查 `compact-short-compare`、`compact-short-finished`。提前退出案例也应能通过普通入口导出、换项目并独立查词。 |
| `--first-course-only` | 手动搭建完整课程。核对两次正式运行，取消新建后转入个人练习，检查原项目未变，个人项目为空。 |
| `--coach-search-only` | 原问题、对应术语及其他说法的 F1 首篇、F2 首选与候选数、精灵回答，口语触发快速统计、实际导出，以及转为草稿时预览和取消。见 `beginner-questions.json`。 |
| `--coach-tools-only` | 粘贴含末尾换行的正文列，暂停后只提交部分映射，再确认修复并建词表。 |
| `--coach-paths-only` | 提前保存两个输入节点，继续搭到 9 个节点、8 条线，筛选非首词后核对次数、篇数与原文，导出实际 CSV。 |

完整搭建另跑 `--coach-manual-only` 和 `--coach-manual-extra-only`。第二次运行后，轨道交通的词频表有 31 行，电池回收的词对表有 55 行，海绵城市的机构与关键词表有 51 行，核对文件时另算一行表头。练习允许 CSV 或 XLSX，回放选单表 CSV 便于逐行检查。运行请求中的 `require_dictionary_from_run` 仅由调用方显式传入，练习根据实际运行记录核对词表和参数差异。

### 小窗口里的操作精灵

使用 `cargo xtask smoke` 分别运行下列模式。验证程序在同一帧比对真实控件、卡片和小球的边界，随后通过 GPUI 派发输入事件。尺寸为逻辑像素。

| 模式 | 核对内容 |
| --- | --- |
| `--figures-only` | 在独立工作区的 NASA 论文项目上接入年度趋势、热图、散点、条柱、网络、分布和流向图。检查两档窗口和 `trend-proof` 来源回查、当前图 SVG 与原表索引。对照 `linked-scatter` 中的选中数、搜索框和复用按钮。空间不足时按钮组应整行换行，框选不改变图表高度。 |
| `--node-library-only` | 从 720 × 500 到 1280 × 800，搜索“统一写法”、重新展开卡片、点击“添加到画布”。检查草稿只增加一个规范化节点，撤销后恢复原图。 |
| `--models-only` | 用 `--application-root` 指向含内置模型的 Studio，覆盖 11 种尺寸。每次点 BGE 中文 INT8 的“校验”后检查验证状态，刷新后再测下一个尺寸。未提供内置模型时检查详情、导入和下载入口的边界，无须下载。 |
| `--introduction-only` | 在 724 × 501、800 × 600 和 1050 × 670 核对焦点输入框及“更新预览”，退出后检查预览与模板未改变。 |
| `--coach-paths-only` | 在紧凑图表中核对数值、选中项和图表切换，点击第二根图条后检查返回表格的记录及数字列，再按 Ctrl+F 检查搜索框焦点与位置。 |
| `--assistant-layers-only`、`--orb-only` | 检查主动拖动、收放、弹窗层级、点选说明和偏好设置。 |

### 导入语料前先核对记录数

运行 `cargo xtask test-workflows` 覆盖问卷三种策略、缺少正文、混合表、超出前三行的有效记录、编号冲突和事务回滚。运行 `cargo xtask smoke --files-only` 可在普通及紧凑窗口复现混合导入，验证无法直接提交零行文件，使用建议后能切换到按编号去重并保留每份答卷。

### 从快速统计转入工作流

在备好原生资源的工作区执行 `cargo xtask test-workflows`。其中的 `quick_draft_reopens_with_the_same_order_rules_and_actual_results` 在临时项目中从 7 篇选取 3 篇，保存、重启并运行转换出的流程，核对文档顺序、原流程及八张输出表。「充电」应为 2 次，覆盖 2 篇。两张机构表中的贡献应为对应篇数的一半。

`cargo xtask smoke` 的原生 GPUI 回放覆盖试切后统计全部、隐藏并恢复关键词设置、继续调整、取消转换、三种返回路径、排序、新草稿、Ctrl+K 和撤销。可检查 `compact-quick-trial.png`、`compact-quick-draft.png` 和 `quick-draft-check.png`。

### 立场、情感与零样本分类的输入、证据和人工核定

- 单元测试覆盖模型输入切换、中文和混合字符的分窗、超长窗口重试、分差阈值、归档定位、旧版分数、重复送审、跨节点及跨运行隔离、人工更正、重新打开与 CSV 防公式处理。
- 在独立测试目录中设置 TEXTFLOW_NATIVE_RESOURCES、TEXTFLOW_INFER_BIN 和 TEXTFLOW_TEST_CLASSIFIER_SOURCE，分别指向资源目录、已编译的推理程序和获准的 minilm-xnli FP32 离线模型目录。不要使用个人模型库。运行 `cargo test --locked -p textflow-core --test semantic_workflow classification_review_real_model_archive_and_reopen -- --ignored --nocapture` 即可复测 12 条停车意见、长文尾句、8 条重复送审、重新打开和复核 CSV。
- 带随包模型运行标准 GPUI 语义回放时，也会验证分类输入、紧凑窗口、分窗证据、两次送审、核定和实际导出内容。
