# 原生发行版第三方清单

在项目根目录运行以下命令。此工具有独立的 Cargo.lock，不进入桌面端或计算引擎。

```powershell
cargo run --locked --manifest-path tools/native-notices/Cargo.toml -- --edition studio --output target/studio-notices.txt
cargo run --locked --manifest-path tools/native-notices/Cargo.toml -- --edition compute --output target/compute-notices.txt
cargo test --locked --manifest-path tools/native-notices/Cargo.toml
```

默认目标是 `x86_64-pc-windows-msvc`。可用 `--root` 指定仓库路径，用 `--target` 指定 Cargo 目标。Cargo 依赖缓存预热后可设置 `CARGO_NET_OFFLINE=true` 验证离线生成。工具无需模型目录或已下载的推理库。清单使用 UTF-8 和 LF，按内容合并相同正文并保留全部组件名。

- 通过 `cargo tree --locked --edges normal` 分别枚举 Compute 和 Studio 的发布依赖。两个版本都含推理进程。通过 `cargo metadata --locked` 定位文件并按工作区 ID 排除自有包。同名同版本存在多个来源、缺少正文、模板变更或缺少必需的渲染器和图标声明时会失败。
- Studio 的控件库和 Direct3D 渲染器直接来自 `tylevnovik/gpui-liquid-glass`。清单检查 Cargo 的 Git 来源与完整提交号，拒绝本地替换、浮动分支或两者修订不一致的构建。
- Studio 从 `resources/dictionaries/manifest.json` 读取词典来源。上游地址指向 master，清单中的 Git blob ID 标识核对过的 LICENSE 文件，不能用作原始词典的版本。新增仓库须核对授权并更新 `src/resources.rs`。
- `crates/textflow-models/src/{catalog,acceleration}.json` 决定按需下载项。报告列出固定版本、文件大小、SHA-256、模型转换来源、加速库随附的许可及声明。原作者模型卡的许可字段仅描述原始模型。
- 绿豆 TTS 的 GitHub 修订、非商业模型条款和三个文件单独核对。更新时同步检查上游 MODEL_LICENSE.md、拼音资源和分发目录内的 LVDOU.txt。
- 语义模型逐个核对 7 个原始模型仓库的固定版本与模型卡。另有 3 个转换仓库，`Xenova/bge-m3` 在该版本标注 MIT，`Xenova/bge-small-zh-v1.5` 和 `onnx-community/multilingual-MiniLMv2-L6-mnli-xnli-ONNX` 的模型卡未单列 license 字段。更新来源时，请用 Hugging Face 的 `/api/models/{repository}/revision/{revision}` 元数据检查 `sha`、`cardData.license` 和 `cardData.base_model`，并复核相关仓库条款。

Kokoro 1.1 和 1.0 分别随包提供 6 和 36 种音色。检查两个原始版本、sherpa-onnx 归档哈希、1.1 另配的两份男声音色来源、全部文件及 MODEL-NOTICES.txt 中的量化与音色选择说明。
