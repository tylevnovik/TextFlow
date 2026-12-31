# TextFlow Studio

本目录遵循[仓库规则](../../AGENTS.md)、[架构决策](../../docs/adr/2026-12-31-boundaries.md)和[首次使用设计](../../docs/first-use-design.md)。下列源码路径相对 `apps/native/src`。

## 从用户操作查到结果

- `main.rs` 创建 GPUI 窗口和 `Studio`。`shell.rs` 负责页面切换、键盘命令、焦点和安装工作区快照。项目读写、计划编译与执行归 `textflow-core`，临时界面状态留在 Studio。
- F5 和运行按钮都走 `Studio::run`。`graph/commands/check.rs` 通过 `graph/inspection.rs` 异步检查当前草稿。修改过的流程先经 `save_graph` 保存，核对项目和流程编号后才可执行本次批准的运行。
- `shell/tasks.rs` 的 `send` 管理前台准入、补齐请求和提交。每次只接受一个前台任务。`finish_command` 先收回进度、控制句柄和待处理表单，再让 `shell/replies.rs` 的 `apply_reply` 处理成功回执并发起后续操作。页面通过 `busy`、`progress` 和安装后的快照读取状态。
- `forms.rs` 的 `commit_form` 在同步拒绝时保留编辑内容。后台确认提交前失败才恢复待处理表单。以 `Failure::was_committed` 判断提交状态。断连或提交后失败时，由用户在设置中点“刷新项目”。仅同一项目可在刷新时保留未保存的草稿。停止、断连和提交后失败都不得自动重提。
- `results.rs` 的结果预取与 `grid.rs` 的表格重建各自持有可取消任务。切页和换表时丢弃过期结果，不占用前台提交或接管其焦点。

## 控件与教学

先查固定版本的 `gpui-liquid-glass`，复用控件、焦点和滚动行为。表单、编辑、确认和撤销由普通工作台实现。精灵球读取真实控件标识、布局和回执。窗口身份见 `forms/role.rs`。只读说明和按位置编号的映射项在构造处用 `forms/field.rs` 标明含义，保留编辑器原有的提交键。改控件时同步核对 `coach/` 与 `replay/` 的定位，关闭引导也要能独立完成操作。

## 独立验证

从仓库根目录运行以下命令。第一条无需启动窗口或打开个人项目。

```powershell
cargo test --locked -p textflow-studio shell::
cargo test --locked -p textflow-studio
cargo clippy --locked -p textflow-studio --all-targets --all-features -- -D warnings
```

任务负责人按改动选择上面的测试和专项回放。改动连线或结果时分别验证 `--ports-only` 或 `--figures-only`。弹窗、选择器和引导场景见[原生验证](../../docs/development.md)。集成人按根规则统一完成工作区检查和适用的默认 `cargo xtask smoke`。回放使用隔离工作区，在宽窄窗口核对停止导入后映射仍可使用、停止运行后 F5 可重启、资源监控关闭后焦点正确。

## 开工前核对

从实际按钮或快捷键追到 Core 动作和最终回执。控件角色或位置变化要检查精灵球，关闭引导后再走一次普通路径。
