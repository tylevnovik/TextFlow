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
| `cargo run --locked -p textflow-dist -- resources` | 从公共模板与分项目增量恢复，校验教学内容 |
| `bun run test:workflows` | 项目、迁移、三条教学流程、节点连接、增量、Wasm、重放和语义任务 |
| `bun run smoke:desktop:real` | 需要图形桌面，执行窗口操作、工作流及项目读写对照 |

图形回放使用带 `capture` 特性的专用程序和临时目录。查看末尾输出的 `frames` 目录、`verified.txt` 以及桌面和紧凑窗口的截图。正式发行程序不启用回放。需要缩小范围时用 `./scripts/smoke-native.ps1` 加下列开关之一。

| 开关 | 场景 |
| --- | --- |
| `-PickersOnly` | 逐帧检查语料库长菜单、取消、重开、鼠标、减少动画和键盘操作。175% 缩放下对照 `positions.csv` 和 `opening-040.png`。小窗口选择末项时，用 `last-positions.csv` 检查文字跟随展开边缘的轨迹 |
| `-ModalsOnly` | 在项目概览和语料库检查弹窗开关、叠加指南、后台忙碌、延时提示和文件拖放。宽屏深色玻璃与紧凑浅色窗口的 `modal-layout.csv` 记录布局和相对弹窗打开前的最大边缘位移（物理像素）。`wide-home-hover.png` 应没有背景按钮提示，`wide-home-foreground-tip.png` 应显示查找框内的关闭提示 |
| `-RoutesOnly` | 按[图解案例](native-tour.md)构造对照路径，保存 `routes.json.gz` |
| `-ExtensionsOnly` | 迁移与复核、安装随包示例、配置 YAKE 和 Wasm、保存和执行 |
| `-ModelsOnly`、`-SemanticOnly` | 模型中心或语义向导 |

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

完整的八模型验收和多后端计时需要自备本地模型和测试语料，参阅[推理评测](benchmark-inference.md#复现)。性能对照见[计算引擎基准](benchmark.md)。

## Windows 分发

```powershell
bun run build
bun run test:package
```

自定义 NSIS 路径时先运行 `bun run config:check`，再运行 `./scripts/build-desktop-release.ps1 -MakeNSIS 'D:\tools\NSIS\makensis.exe'`。只编译 Compute 和推理程序可用 `bun run build:compute`。

构建脚本编译静态 MSVC 运行库版本、示例插件和第三方清单。Rust 工具 `textflow-dist` 检查程序导入表、教学资源、归属清单和压缩包内容。`dist/native` 的发布文件只有 Studio 安装程序、Studio 便携包、独立 Compute 包和 `SHA256SUMS`。不同版本的安装文件和压缩包请分目录保存。模型与选装加速库不会打包。

多个检出目录可以共用 `CARGO_TARGET_DIR`。请在要构建的检出目录里运行打包和校验命令。工具在启动时查找当前工作区，清单与发行文件均以这份源码为准。

`bun run test:package` 校验三件发行物，解压两个包，运行 Compute、Wasm 和 Studio 自检，并在临时子目录用 NSIS 测试模式验证安装、升级边界与卸载保护。需要 JSON 报告时使用 `cargo run --locked -p textflow-dist -- verify dist/native <新报告路径>`。

构建完成后，复制日志末尾 `Staged application` 指向的目录，对实际资源再做一次交互验收。

```powershell
$app = 'D:\build\target\native-stage-xxxxxxxxxx\studio'
./scripts/test-native-workflows.ps1 -ApplicationRoot $app -ReleaseTests
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -PickersOnly
./scripts/smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture -ModalsOnly
```

## 版本与发布

合入 `main` 会运行 [Windows CI](../.github/workflows/ci.yml)。安装程序和压缩包由[发行工作流](../.github/workflows/release.yml)生成，推送 `main` 本身不会替换已发布的安装包。

1. 为新版本选择未使用的版本号。历史标签 `v0.2.0` 对应 2026 年 5 月发布的旧版，保留该标签和文件供历史项目核对。
2. 修改 `textflow.config.json`，执行 `bun run config:sync`。核对工作区及相关工具的 Cargo 锁文件，运行 `bun run config:check`，更新[变更记录](../CHANGELOG.md)和用户文档。
3. 完成上面的测试和打包验证后，在准备发布的提交上使用与产品版本一致的 `v<版本号>` 标签。推送标签会触发构建并创建 GitHub Release 草稿。核对三件发行物、`SHA256SUMS` 和版本说明后再发布。

## 文档和 Wiki

维护[文档索引](README.md)及各主题的 Markdown 源文件。桌面 F1 帮助会在编译时嵌入用户手册，打包工具也会整理离线副本。变更用户手册后需要重新构建并执行 `bun run test:package`。

`bun run wiki` 在本地生成 `out-wiki`。用 `bun test ./scripts/tests/wiki.test.mjs` 检查链接、页面冲突和手工编辑保护。推送文档到 `main` 后，[同步工作流](../.github/workflows/wiki-sync.yml)会更新 [GitHub Wiki](https://github.com/tylevnovik/TextFlow/wiki)。它只清理能确认由工具生成且未经人工编辑的旧页。同步遇到同名手写页面时会停止，请先对照源文件和 Wiki 历史保留需要的修改。
