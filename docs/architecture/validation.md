# 架构验证与复测

[维护入口](../architecture.md) · [改动和限制](changes.md) · [分工办法](parallel.md)

## 测试基线

本轮从本机完整提交 `dd60616` 开始，已包含 `7e2e17a` 的算法工作。用独立检出编译修改前的发布版探针、Compute 和 Infer。初始 `cargo xtask lint` 通过。桌面集合通过 1,375 项、默认忽略 48 项，工作流 37 项、工具 121 项通过。默认忽略和显式运行有交叉，不把各次测试数相加。

主机为 Windows x64、Ryzen 7 7800X3D、96 GB 内存、Radeon RX 7900 XTX。使用仓库固定工具链。冷启动指进程或应用缓存为空，系统文件缓存未强制清空。主机峰值取 Windows 进程工作集，不能据此推断显存峰值或整个进程树的内存。

## 可复现输入

|范围|命令或过程|核对的内容|
|---|---|---|
|已有项目|[archive_probe](../../crates/textflow-core/examples/archive_probe.rs) 按 [Core 说明](../../crates/textflow-core/AGENTS.md) 跨版本运行|真实论文、专利、混合三个项目，旧表完整顺序与值、证据、CSV、XLSX、重开和重新运行|
|历史错绑|`cargo test --locked -p textflow-core --test composition archives:: versions:: resume::`|等长同时间清单替换、预览、原文和表体污染、列式或逐行读取、部分失败、历史出口和已保存证据|
|分析中间量|`cargo build --locked --release -p textflow-compute --example pass_probe` 后以 `5 1024` 运行，固定 `TEXTFLOW_THREADS`。同一探针也在基线编译|整轮命中、部分命中、实际共享读者与排序、审计、结果是否一致|
|模型进程|[工作进程基准](../../tools/inference-bench/worker/README.md) 以基线工具测试两个发布版 worker。每进程预热一次并测 5 轮，交替先后顺序|使用 `resources/coach/consumer.csv` 全部 63 条的 `text` 字段，换行替换为空格，去首尾空白后保留前 256 个 Unicode 字符。整段输入第 56 条越过工具的单条预算，因此两版都用相同截取。BGE Small 中文 FP32、6 线程、每批 16，分组后端每帧 4 批，其余 1 批。逐对核对输入、引擎、精度、词元、截断和指纹|
|模型加载|[Infer 说明](../../crates/textflow-infer/AGENTS.md) 的 BGE-M3 握手测试|普通 ready 后、发送推理请求前测峰值。区分自动协作矩阵与强制 FP32 分块|
|工作区与交互|按[开发命令](../development.md)运行，使用隔离工作区，图形和硬件测试串行|检查提交、实际导出、宽窄视口、引导的退出和恢复、历史与独立操作|
