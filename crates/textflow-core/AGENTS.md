# TextFlow 项目层

遵循[根规则](../../AGENTS.md)。维护桌面项目和已保存的工作流时，先分清正在改的是用户意图、运行绑定还是持久证据。计算算法留在 Compute 及其依赖。桌面组件只使用对外接口。

|任务|入口和约束|
|---|---|
|新增命令|`src/engine/action.rs` 统一线名对应的动作、路由、取消、刷新及队列策略。`src/engine.rs` 的 `Session::call` 交付 JSON，`execute` 和 `execute_watched` 可交付类型化窗口数据。查 `src/native.rs` 的处理和 Studio [完成事件](../../apps/native/src/shell/tasks.rs)。未确认的变更不可自动重提|
|变更模型与编辑规则|`src/workflow.rs` 和 `src/workflow/` 管持久化的图、连接和操作。`src/native_index.rs` 合成基础目录，`src/views/`、`src/semantic_nodes.rs` 负责各族定义。先看[节点契约](../../docs/node-catalog-schema.md)。内置目录可共享，插件和审批属于当前工作区|
|计划或局部运行|按 [pipeline](src/native/pipeline/AGENTS.md) 的入口查图检查、绑定、裁剪与重试。保留草稿哈希、目标端口和真实生产者。复算请求允许离线携带自己的输入，项目命令必须重新核对项目身份|
|访问项目和证据|`src/repository.rs` 只投影数据。`src/archive.rs` 定义归档身份与校验，`src/repository/history.rs` 处理预览、列式和通用读取。写操作、恢复和外部表授权遵循[存储约定](src/native/AGENTS.md)。`src/outcome.rs` 区分已提交的错误和已完成的实验组。不能用文案猜测是否写入|
|资源、进度与撤销|单个引擎线程持有 `Session`。不要把 SQLite、项目外路径、窗口或缓存句柄塞进序列化数据。状态失效时清理当前投影。可中断的长任务检查 `RunControl`。提交点后保护已发布数据|

## 验证

- `cargo test --locked -p textflow-core --lib` 用独立夹具验证命令与组件。涉及节点和结果表增加 `cargo test --locked -p textflow-core --test table_contract --test composition --test target_planning`。
- 检查旧项目用 `examples/archive_probe.rs`。将同一探针在基线与当前代码分别用 `cargo build --release --locked -p textflow-core --example archive_probe` 编译。指定 `TEXTFLOW_NATIVE_RESOURCES` 为本次校验过的资源目录，把旧探针的绝对路径作为唯一参数传给新探针。父进程只在临时目录创建项目。分别核对旧表、证据、重导出和新增运行后旧档内容。
- 成本变化用 `examples/workflow_profile.rs`。输入、线程、构建模式、缓存状态和测量顺序保持可比。用 `elapsed_ms` 比较整次运行，用 `io` 的输入、快照、导出、打包、落盘和复用计数追查原因。各阶段可能重叠，不能把分段耗时直接相加。最终还要执行根目录工作区与工作流检查。涉及教学、图或窗口时加相应实机回放。

## 开工前核对

先沿 Studio 命令查到会话、项目事务和返回值。改公开请求或回执时同步核对 Compute、历史读取和 UI 对已提交失败的处理。
