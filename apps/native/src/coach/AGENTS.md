# 精灵球与操作引导

先看[项目约定](../../../../AGENTS.md)和[首次使用设计](../../../../docs/first-use-design.md)。用户收起精灵球后，应能在同一项目继续操作、撤销和导出。

## 从哪里改

- `../coach.rs` 管会话与项目切换。`lesson.rs` 和 `tracks.rs` 管练习步骤与书签。进度保存在本机偏好，保留已有场景键和项目格式。
- `opening.rs` 介绍工作台。`orientation.rs` 说明刚出现的界面。`short/` 负责首次实操。`practice/`、`personal.rs` 和 `workshops.rs` 负责样例、独立练习和专题任务。
- `orb/case_focus.rs` 收集预览两列、表头和正文等本帧范围。比较左右两列时，先留出整行和确认按钮。卡片下方只差几个像素时让出底部留白，保留高亮、可点击范围和精灵球的保存位置。
- `inspect.rs` 识别用户指向的控件。`highlight.rs` 和 `placement.rs` 根据实际测量定位高亮与说明。`tasks.rs` 和 `assist.rs` 处理命令搜索与帮助。

## 怎样判断用户做了什么

普通编辑、删除和确认归所属界面。按钮与命令搜索复用同一处理函数，例如 `../graph/edit.rs` 的放弃更改。引导只解释下一步，用户自己操作。保留取消、出错、换一种方式完成和随时退出等路径。

需要识别新窗口时，在普通表单的创建处指定 `../forms/role.rs` 中的 `FormRole`。标题、按钮文案或同名字段都不能证明窗口身份。读取无提交键的说明、位置编号的映射项或共用键的词表输入时，按 `../forms/field.rs` 的 `FieldRole` 分辨。原文按唯一字段读取，比较示例词取自这对运行的回执。界面回放另行核对显示内容。核对当前项目、操作对象和实际结果。例如全文需匹配文档编号与正文，导出需按 `receipts.rs` 或 `short/transfer.rs` 核对回执、表及文件。只打开表单或只生成图像不能算保存了表格。

比较从 `../shell/tasks.rs::submit_foreground` 进入。仅相关练习的 `comparison_probe` 可补缺省行查询，保留用户给出的查询和显式空值。Core 的 `native/compare.rs::runs` 返回已核实的项目号，`../shell/replies.rs::apply_reply` 先拒绝过期回执。`receipts.rs`、`lesson.rs` 和 `readout.rs` 再按项目、两侧运行及 `RowMatch` 查询核对证据。已完成的练习书签不能证明当前对话框显示的就是那一对运行。

## 怎么验证

运行 `cargo test --locked -p textflow-studio --features capture`。在高分屏用 `TEXTFLOW_CAPTURE_SCALE=1` 运行 `cargo xtask smoke --opening-only`，检查 `frames/scales` 下比原生密度低的 100%、125%、150% 档。复核文字折行和导入预览行两列，结束后清除本次进程的变量。同名窗口、改名按钮、复制节点和无关回执都应有反例。界面回放使用隔离工作区，按[开发与验证](../../../../docs/development.md)核对宽窄两档窗口。

- `cargo xtask smoke --routes-only` 检查结果比较。`../replay/exercise.rs` 独立查找 `table-left`、`table-right`，验证左控件在右控件左侧，两个探针各自覆盖对应控件中心。
- 首次使用分别运行 `cargo xtask smoke` 的 `--opening-only` 和 `--introduction-only`，检查跳过、重播、取消、两篇原文、导出和关闭引导后换文件再做一次。
- 练习和命令搜索分别运行 `--coach-only`、`--coach-tools-only`、`--coach-paths-only`、`--coach-search-only`。依赖模型和样例插件的专题使用 `--application-root <app> --release-capture --coach-labs-only`。

## 开工前核对

沿可见控件、表单角色、项目号和运行回执核对推进条件。首用改动跑 `cargo xtask smoke --opening-only`，练习改动另查对应回放、取消及恢复。
