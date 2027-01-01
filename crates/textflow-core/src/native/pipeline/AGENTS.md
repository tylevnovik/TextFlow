# 工作流编译与执行

先读仓库根目录的 `AGENTS.md` 和 [架构决策](../../../../../docs/adr/2026-12-31-boundaries.md)。这里的图是计算输入。Studio 负责编辑与呈现，项目事务负责确认本次可用的外部输入和审批。

## 修改入口

- 拓扑、连线、旁路改 `plan/checked.rs`。用 `CheckedGraph::new` 建立不可变的图和索引。停用节点仍参加端口和环路检查，执行批次只含启用节点。`inputs` 返回物理连线，`producer_of` 只沿允许旁路的输入找生产者。改变拓扑后重新编译，保留 `Plan` 对图的只读访问。
- 同类节点、分路和逐次分析改 `plan.rs` 的 `CompileState`、`plan/paths.rs`、`plan/schedule.rs`。实例编号、结果键、模型和词典选择必须与实际生产者对应。检查和执行都调用 `Plan::compile`。
- 局部运行改 `target.rs`。Studio 传选中节点给 `Workspace::preview_targets`，再用 `TargetPreview::request` 提交具体端口。单个节点的多出口供用户选一项。接续的 `Workspace::inspect_targets` 和执行请求按全部指定出口检查。`Source::selected` 统一裁剪依赖、检查输出和确定停止阶段。
- 检查报告改 `check.rs`。局部预览借用原画布，只复制所需的上游与目标。运行从 `../pipeline.rs` 的事务内重新读取画布，核验哈希、接续凭据与历史表。运行快照保留完整画布，单独存放局部范围和接续信息。不要接受客户端提交的替代图或表格。
- 运行输入改 `plan/project.rs`。`describe_sources` 仅提供列描述。`bind_project_inputs` 按当前项目重新绑定所需表和核定版本，并覆盖计算步骤和后处理步骤中的审批状态。读取走 `plan.project()`，失效版本的错误留给对应分支。
- 部分失败改 `recovery.rs`。检查和执行共用 `remainder`，只重编译幸存目标。不得把失败目标的任意上游作为新结果。检查生产者身份，重走事务中的输入绑定，保留失败与跳过记录。

## 会话内增量编译

- `plan/incremental.rs` 在同一项目连接上只保留上一张尚未绑定的计划。每次用事务内的画布替换位置。节点顺序、端口、连线、标签、旁路或扩展字段变化时重新检查整个拓扑。参数变动沿拓扑传播，节点摘要包括输入顺序、两端端口及上游摘要。只有编译器明确忽略的休眠调优参数才可省略，原始选择仍由本次画布和参数快照保留。
- `execution_plan.compilation` 记录编译阶段的变动节点、是否沿用计划和预处理配置编译次数。首次运行和完整复算没有可比较的基线。局部目标、接续和失败裁剪走独立编译。表格、规则、模型、审批和输入内容必须每次重新绑定或核验。编译命中不能代替实际执行的结果、分支和文件命中证据。
- 修改配置归属时同步核对 `Plan::preparation`、`Plan::configure`、`Prefixes::prepare` 及 Compute 的 `BranchInputs`。保留同一个流的实例键和旧请求掩码。核对 `workflow_profile` 的 hot、layout、style，分别比较相同设备与目录下的中位数。用 verify 对照 papers、patents 和 mixed 项目的完整表内容。

## 验收

从仓库根目录使用锁定依赖。测试写入隔离的临时工作区。

```powershell
cargo test --locked -p textflow-core --lib --test target_planning
cargo test --locked -p textflow-core --test composition -- resume:: dictionaries:: local_ outlet_scope partial_ partition_ attempts_preserve
cargo clippy --locked -p textflow-core -p textflow-studio --all-targets -- -D warnings
```

对照 NTRS 混合目标的错误、单节点多出口的归档键和行数、修改画布后的拒绝、旁路与环路、部分失败后的范围及审批。集成人在最终版本按根目录要求统一运行工作区检查与桌面回放。

## 开工前核对

追踪画布目标、编译计划、Compute 请求和结果实例键。用 `target_planning` 与 `composition` 对照预览、部分失败、恢复和缓存失效。

## 表格分支与检查点

- `views/evaluation.rs` 按已检查的拓扑批处理纯表变换，每批最多四个，使用原任务线程池。批准、项目、插件、检查点与结果发布由调用线程按原顺序处理。按真实端口的最后一个读者释放活动输入配额。历史归档与导出仍持有各自需要的结果，运行时内存保护持续生效。
- `views/checkpoints.rs` 复用写入时计算的 Frame 摘要。单项上限 8 MiB、总量 96 MiB、最多 1024 项，超限后按写入顺序批量收缩到上限的 7/8。另一连接写入后重新统计。失败恢复继续复核来源、权限与工作流，纯分析沿用 Compute 分支缓存，不把未经验证的中间表发布为历史。
- 使用 `TEXTFLOW_THREADS=6` 和 `cargo test --locked --release -p textflow-core --lib independent_views_probe -- --ignored --nocapture --test-threads=1` 对照同图的顺序与并行执行。计时不含摘要验证，回归另测检查点复用和局部失败。
