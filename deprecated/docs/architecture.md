# TextFlow Studio 架构

## 原生扩展和项目升级

- 项目管理层在暂存目录中[迁移旧项目](migration.md)，核对清单、语料、数据库和文件引用后发布独立副本。
- [textflow-wasm](../crates/textflow-wasm/src/lib.rs) 隔离表格扩展，Studio 维护本机模块和启用状态，Compute 只加载显式提供的文件。图及复算请求只保存内容标识和参数。见 [Rust SDK 与接口限制](wasm.md)。
- [YAKE](yake.md) 和[正则兼容层](regex.md) 在 Compute 原生库中执行。普通正则优先走线性匹配路径。关键词算法按节点配置，支持多分支和自动选择。

## 三个可用入口

```text
apps/native · textflow-studio.exe
  GPUI + gpui-liquid-glass
          │ typed actions / progress
          ▼
crates/textflow-core  ──────────── projects/*.tfproj  ·  SQLite v2
  session / graph / persistence
          │                           ╲ optional UTF-8 NDJSON
          │                            services/python-engine · frozen
          │                                  │ optional PyO3
          ▼                                  ▼
crates/textflow-compute ─────── crates/textflow-kernels
          │                     shared bounded Rayon pool
          ▼
crates/textflow-files
  local import / CSV / XLSX / PNG / HTML

textflow-compute ── textflow-language ─── textflow-semantic
                           │                 vector analysis / research
                           │ textflow-neural / stdio
                           ▼
                  textflow-infer.exe ──── textflow-models
                  RTen CPU / optional ORT + DirectML

textflow-compute.exe ────────── textflow-compute (same library)
```

- Studio 默认包直接调用 Rust 库。编辑项目、运行内置图、保存批次和导出都不需要服务进程。开发和发布时固定 [gpui-liquid-glass](https://github.com/tylevnovik/gpui-liquid-glass/tree/1ba8f3f294777a40801f39781bfc352cf14324d2) 与 D3D11 渲染补丁的同一修订。UI 库的排行条、对话框和原生输入配合工作台的表格、节点画布和可选中图表。
- [本机语义分析](semantic.md)从原始文本、过滤词项和文献元数据生成模型输入。缺少缓存时才按模型启动独立的 Rust 推理程序。输入与结果走本机有界消息，协调线程在等待时可以响应取消。安装来源、文件摘要与目录由[模型中心](model-center.md)管理。设计理由见[架构决策](adr/2026-12-26-semantic-runtime.md)。
- 兼容版使用同一个界面，额外带有 `engine/textflow-engine.exe`。当项目需要旧执行器、插件、旧格式加载或选择兼容运行时，后台会话才会启动它。请求和进度走标准输入输出，日志写到工作区的 `cache/engine.log`。通信失败时只结束本次操作，写命令不会自动重放。
- 独立工具读取本地表格、文档、请求对象或请求快照，输出文件或 JSON。程序无需 GPUI、Python、Studio 工作区。见[使用方法](compute.md)。

## 交互和任务

GPUI 拥有视图、焦点、表单和工作流草稿。`engine::Engine` 运行单独的命令线程，保留 SQLite 读取上下文、可丢弃的缓存以及可选兼容进程。每个请求单独接收进度和最终响应。计算和文件读写在后台完成。未保存的工作流会阻止切换项目。运行会先保存工作流草稿，保存失败时不继续。

工作区快照由 `Arc` 共享。结果首屏只取预览，表格以可见索引驱动虚拟列表。后台筛选任务在新查询到来时失效。大型、结构固定的表直接从 JSON 解码成字典编码列，聚合图与筛选共用字段。用户打开某行时再还原对象。稀疏字段、嵌套对象和有序结构不一致的 JSON 使用通用读取。列选择器扫描已加载记录，列宽与可显示数量随窗口调整。

`workflow::Workflow` 对应持久化的图。`native/pipeline/plan` 校验端口、拓扑与节点参数，将连线翻译成计算请求。`textflow-compute` 只接收文档、规则、选项和可选的进度、缓存、取消接口。执行器不读取窗口或平台偏好。[原生引擎说明](native-engine.md)介绍优化条件和复算方法。

## 工作区与版本

Windows 默认工作区是 `%LOCALAPPDATA%\com.textflow.studio`。macOS 代码使用 `~/Library/Application Support/com.textflow.studio`，尚待实机验证。`TEXTFLOW_WORKSPACE_ROOT` 可显式指定测试工作区。安装目录仅保存程序和静态资源。

```text
models/                            默认的可选模型与推理库，可在模型中心更换位置
native-model-root.json             用户指定的模型目录
projects/
  workspace.json                   当前项目、最近项目与内置样例修订
  <name>.tfproj/
    project.json                   工作流定义、运行索引、复核与实验记录
    project.db                     语料、分表、词条、结果表、历史节点产物
    corpus/imported/               保留的导入源
    metadata/                      导入规格、语料视图等
    cache/                         可重建的逐篇预处理与向量缓存
    runs/<run_id>/                 参数、输入、日志、输出、图表与报告
    exports/                       用户导出的副本及从历史表重新生成的文件
```

工作区写入持有文件锁。项目变更在 SQLite 即时事务内完成，提交时记录待发布的元数据。通过临时文件替换项目清单后清除待发布标记。中断后再次打开时根据 `schema_meta.native_pending_v1` 恢复。文件锁和事务降低多写入者竞争，不提供多用户同步或数据库之外的完整崩溃回滚。外部应用修改 v2 文件前应关闭 Studio。

原生版使用安装目录下 `resources` 的目录清单、空项目词表和教学语料。首次恢复在暂存目录完成，空项目数据库与各项目内容展开为独立可编辑文件。兼容版读取 `engine/_internal/app` 的相应资源。导入项目包时校验成员路径和项目结构，分配新项目标识。操作敏感语料前应检查备份、日志、快照和导出是否包含不应共享的内容。

## 构建与扩展

- `textflow.config.json` 是版本来源。`scripts/sync-project-config.mjs` 同步根 Cargo 工作区、旧 Tauri 和 Bun manifest、Python 配置。`bun run config:check` 用于检测漂移。
- `services/python-engine/tools/build_native_catalog.py` 用内置定义生成固定的节点及导入目录。原生包不扫描本地 Python 扩展。新增节点必须有执行逻辑、编译校验、参数 UI、结果与测试。仅在 catalog 注册不能让 Rust 自动理解其行为。
- `apps/desktop`、`packages/shared-types` 和历史 Tauri 构建脚本用于对照。它们没有进入默认 Cargo 工作区及原生打包流程。旧设计在[迁移前文档](archive/tauri/README.md)。
- 安装验证、开发命令与运行环境见[开发说明](development.md)。
