# 开发、构建与验证

安装用户请先看[原生版入门](native-start.md)。下列操作在仓库根目录的 Windows PowerShell 或 PowerShell 7 执行。默认桌面开发和安装入口均为 Rust GPUI。

## 开发机

- 准备 Git、rustup、Visual Studio 的“使用 C++ 的桌面开发”工作负载、Windows SDK 和 64 位 MSVC 目标。`rust-toolchain.toml` 固定 Rust 版本、组件和编译示例插件用的 `wasm32-unknown-unknown` 目标。先运行 `rustup show active-toolchain`。D3D11 着色器构建需要 SDK 附带的 `fxc.exe`，找不到时请确认已安装完整的 Windows SDK。
- 使用 Bun 1.3.14 调度仓库脚本。开发原生版无需安装 JS 包。uv 根据 `services/python-engine/.python-version` 和 `uv.lock` 生成本地开发环境。工作流目录、样例、第三方清单和构建脚本会用到它，纯原生版的运行时完全独立。
- 安装程序需要 NSIS 3。构建脚本查找 `PATH`、用户目录中的 Tauri NSIS 和 Program Files (x86)。也可传 `-MakeNSIS`。保留 Cargo 默认的 `target` 路径。首次下载、编译 GPUI、打包双版本会使用较多时间和磁盘。
- 根 `Cargo.lock` 锁定原生依赖。`Cargo.toml` 中玻璃库和 D3D11 补丁要使用相同的修订。产品名称及版本来自 `textflow.config.json`。同步版本后检查 `Cargo.lock`、`bun.lock` 和 `uv.lock` 是否需要一并更新。

```powershell
bun run config:check
bun run dev
```

`scripts/prepare-native.ps1` 执行锁定的 uv 同步，构建兼容用 Rust 扩展，生成 `target/native-dev/native-catalog.json`，按样例修订与目录摘要复用教学工作区。修改样例内容或结构后同步维护修订。`bun run dev` 默认打开实际工作区。需要隔离开发数据时在新终端运行以下命令。

```powershell
$env:TEXTFLOW_WORKSPACE_ROOT = Join-Path $env:TEMP ("tf-dev-" + [guid]::NewGuid())
$env:TEXTFLOW_NATIVE_ONLY = "1"
bun run dev
```

关闭这个终端即可停止覆盖环境变量。若只使用命令行程序，`bun run build:compute` 单独编译原生二进制，不调用 uv 或 NSIS。见 [Compute](compute.md)。

## 回归测试

| 命令 | 目的 |
| --- | --- |
| `bun run lint` | Rust 格式与 Clippy，含特性、示例、全部目标，警告视为错误 |
| `bun run test:desktop` | 工作区所有特性，覆盖引擎、文件、项目、UI 逻辑、捕获与 PyO3 相关代码 |
| `cargo test --locked --workspace` | 默认特性组合 |
| `bun run test:workflows` | 准备独立资源，运行需要资源的集成用例。验证项目生命周期、旧版迁移、增量、三条教学流程、内置节点连接、Wasm 插件与实验、请求重放 |
| `bun run smoke:desktop:real` | 临时工作区中的原生窗口交互回放、工作流用例、开发版 v2 数据读取对比。需要图形环境 |
| `bun run build:kernel` | 生成 `target/python-kernels/release/textflow_kernels.dll`，供兼容引擎和打包读取 |
| `bun run test:engine:fast` | 日常兼容引擎测试。`test:engine` 等价 |
| `bun run test:engine:full` | 涉及样例、导入导出、模板、种子、发布时跑全量 |

CI 开启 `TEXTFLOW_REQUIRE_KERNEL=1`，先构建扩展，再执行兼容引擎用例。本地复现前在新终端运行 `.\scripts\bootstrap-python.ps1 -Locked`、`bun run build:kernel` 并设置该环境变量。Rust 基础测试不会替代需要随包资源的工作流测试。更多基准和输入约束见[性能记录](benchmark.md)。

Windows 开发模式将扩展按内容摘要复制到 `target/python-kernels/loaded` 再加载。现有进程继续使用已加载的版本，重新编译后启动的新进程使用新版。发行版直接加载随包的 `textflow_kernels.pyd`。

图形回放使用带 `capture` 特性的专用可执行程序。它在临时目录记录桌面与小窗口、导入、编辑、运行与取消、图表、加载长表、历史、离线指南的焦点恢复和偏好等状态。通过后查看命令末尾的 `frames` 目录和 `verified.txt`。图形、间距、遮挡、焦点等仍须检查截图。正式发行版不启用回放功能。

要单独验证迁移、安装随包示例、修改 YAKE 和 Wasm 参数、保存流程及结果表，运行 `powershell -ExecutionPolicy Bypass -File scripts/smoke-native.ps1 -ReleaseCapture -ExtensionsOnly`。脚本通过 `TEXTFLOW_TEST_WASM` 指向开发构建或指定安装目录的实际模块。插件 SDK 另有[测试和编译命令](wasm.md)。

仅排查分析分支、两表对照、逐窗语境、分词路径和词表审计时，可在运行 `scripts/prepare-native.ps1` 后用以下 PowerShell 命令。要求全新的临时工作区。完整回放已覆盖这些交互。

```powershell
cargo build --locked -p textflow-studio --features capture
$sessionDir = Join-Path $env:TEMP ("tf-branch-" + [guid]::NewGuid().ToString('N'))
$previous = $env:TEXTFLOW_WORKSPACE_ROOT
try {
    $env:TEXTFLOW_WORKSPACE_ROOT = Join-Path $sessionDir "workspace"
    & .\target\debug\textflow-studio.exe --verify (Join-Path $sessionDir 'frames') --branches
} finally {
    $env:TEXTFLOW_WORKSPACE_ROOT = $previous
}
```

[本机性能和一致性对照](benchmark.md)使用 `scripts/measure-native.ps1`，包含三个教学项目、大语料导出、单线程和多线程测量。脚本会创建隔离工作区，并逐轮对比结果摘要。

## 语义分析回归

常规测试不下载模型。`bun run test:workflows` 覆盖工作流模板和未安装模型时的提示。`scripts/smoke-native.ps1 -ModelsOnly` 仅检查模型中心，`-SemanticOnly` 只检查向导。提供已安装且完整的 BGE Small 中文 INT8 目录后，回放在新的测试工作区导入副本，额外完成真实推理、地图、追加检索与复用向量。原模型目录不会写入。

```powershell
$env:TEXTFLOW_TEST_MODEL_SOURCE = 'D:\TextFlowModels\bge-small-zh-v1.5-int8'
bun run test:workflows
bun run smoke:desktop:real
```

[端到端推理校验](../scripts/verify_semantic_release.py)使用已准备好的八个模型及[研究语料](../tools/inference-bench/scholarly.py)，不依赖用户项目。`--accelerated` 需要 Windows x64 上已验证的 ORT 和 DirectML 加速包。移除该选项可单独验证 RTen。指定的新报告路径必须尚不存在。

```powershell
$python = ".\services\python-engine\.venv\Scripts\python.exe"
& $python scripts/verify_semantic_release.py --exe D:\TF-Test\compute\textflow-compute.exe --model-dir D:\TextFlowModels --corpus D:\TF-Test\real\query.json --scratch D:\TF-Test\temp --report D:\TF-Test\metrics.json --accelerated
```

可以把 `CARGO_TARGET_DIR`、`TEXTFLOW_BUILD_TEMP` 和当前 PowerShell 的 `TEMP`、`TMP` 指到另一块盘的独立绝对路径，先创建这些目录。Rust 主构建及原生发布暂存会遵循 Cargo 目录。插件 SDK 和 Python 内核仍在仓库的 `target/plugin-sdk` 与 `target/python-kernels` 构建。Python 测试用例完成后清理自己创建的临时副本。手工准备的模型、历史日志和发布产物由使用者管理。

## Windows 分发

```powershell
bun run build:rust
bun run build
```

第一条只生成原生发行物，位于 `dist/rust-only`。第二条在 `dist/native` 同时生成原生版与兼容版。两条可独立执行。发行程序使用 `x86_64-pc-windows-msvc` 静态 CRT，未启用开发引擎特性。输出含安装程序、完整便携包、单独的 Compute 压缩包和 `SHA256SUMS`。

兼容版通过 `build-python-sidecar.ps1 -Native` 使用 uv 锁文件和 PyInstaller 冻结。只在确认 Python 代码、兼容扩展、目录和样例全部未变时，才可用 `.\scripts\build-desktop-release.ps1 -EnginePath <先前的独立 engine 目录>` 跳过重建。正式发布应从干净代码重建。构建器只打包生成的教学项目及内置资源。打包目录和测试工作区不要混用。

发布目录从源码文档生成 `COMPUTE.md`、`ENGINE.md`、`LIMITS.md`、`MIGRATION.md`、`YAKE.md`、`REGEX.md`、`WASM.md`、`MODELS.md`、`SEMANTIC.md`、`VECTORS.md` 和 `RESEARCH.md`。桌面和独立引擎均带有 `term-share.wasm` 示例、`textflow-infer.exe` 推理程序与 `example-semantic.json` 练习数据。模型权重及可选加速库需另行安装。桌面安装包与便携包另带注明版本类型的 `START.md`。打包时改写文档之间的相对链接，开发者资料保留源码路径。安装验证会检查随包文件、内部链接和章节锚点。

```powershell
$python = ".\services\python-engine\.venv\Scripts\python.exe"
& $python scripts/verify_native_package.py --dist dist/rust-only
& $python scripts/verify_native_package.py --dist dist/native --require-compat --report "$env:TEMP\tf-check.json"
```

验证程序在新临时目录执行安装程序的 `/S /TEST` 路径，不注册真实的用户安装项。会校验摘要、便携版、安装与覆盖升级、双版本目录保护、实际发行 EXE 启动与计算、CLI 输入输出、卸载保留文件。`--self-check` 限制了工作区路径。测试不会代替真实 Windows 桌面快捷方式、签名、权限、不同 GPU 的人工验收。

要用真实资源重放原生操作，取日志末尾 `Staged application` 的完整路径作为 `$app`。双版本输出还可测冻结进程。

```powershell
.\scripts\smoke-native.ps1 -ApplicationRoot $app -ReleaseCapture
.\scripts\test-native-workflows.ps1 -ApplicationRoot $app -ReleaseTests
$compat = Join-Path (Split-Path -Parent $app) "studio-compat"
& $python services/python-engine/tools/check_packaged_workflows.py "$compat\engine\textflow-engine.exe"
```

完整回放或 `-ExtensionsOnly` 成功后，可用下列命令从安装验证所用的发行目录解压 Compute，复算刚才的迁移项目。`$replay` 填写控制台 `Replay working directory` 后面的目录，里面应包含 `frames` 和 `workspace`。仅使用自己生成的测试目录及可信构建。只构建了一种版本时，保留对应的 `--dist` 即可。

```powershell
& $python scripts/verify_extension_replay.py $replay --dist dist/native --dist dist/rust-only --report "$env:TEMP\tf-replay.json"
```

脚本只读打开回放数据库，检查旧清单、原词典、插件 CSV、缺少插件时的错误和明确加载后的结果。接着比较 Studio 与 1、6 线程下的请求摘要及所有计算表，包括行序和键值。`report_files` 由桌面导出步骤生成，单独排除。插件校验值变化后需对新构建重新回放。

发布流水线对符合配置的版本标签构建草稿。发布前核查许可证、语料来源、第三方随附文件、签名和实机运行。`THIRD-PARTY-NOTICES.txt` 记录依赖元数据。兼容版 YAKE 的元数据与许可文件不一致，需单独核实。当前本地安装程序未签名。

## 旧工作台

仅复现迁移前行为时运行 `bun install --frozen-lockfile` 和 `bun run legacy:dev`。`legacy:lint`、`legacy:test`、`legacy:build`、`legacy:smoke`、`legacy:tauri` 沿用旧路径。React 页面改动仍须按 `AGENTS.md` 在应用内浏览器进行 Vite 验收。原生 GPUI 的发布、运行和图形验证不经过 WebView。迁移前文档见[归档](archive/tauri/README.md)。
