# 文件与图表

本库服务 Studio 和 Compute。保持依赖方向，项目事务、历史产物身份和任务调度归调用方。

- 导入从 `FileReader` 进入。预览和完整读取共用已解析的编码、分隔符、表头和工作表选项。保留分批读取、取消检查和错误行号。
- 导出由 `Sheet` 借用数据。归档重导优先使用声明列序，保留全空列，追加未声明的真实列。列投影不改 JSON 行或摘要。列式表直接按索引取值，选集按原始行号重建。
- 图片用 `SourcedChart` 绑定完整结果键。文件名、图名和表键可以不同。实例后缀只对已登记的表生效。组合报告的内嵌子图不能额外生成独立文件。
- 图表来源与导出联测在 `src/charts/sources.rs`。增改统计单位时同时检查 `src/charts.rs` 的图例和 `src/metrics.rs` 的 HTML 字段说明，再核对真实文件内容。
- 导出缓存仅持有会话内的私有副本。命中后按本次表键出回执。保留不覆盖已有文件的发布方式、HTML 标签范围、调用方线程池和实时内存预算。

独立验证用 `cargo test --locked -p textflow-files` 和 `cargo clippy --locked -p textflow-files --all-targets -- -D warnings`。涉及历史重导时加跑 `cargo test --locked -p textflow-core --lib native::pipeline::outputs`，按根目录规则完成集成验证。

## 开工前核对

核对 Compute 输出键、Core 历史绑定和 Studio 选区。用相同实例对照图表、表格、报告和重导出的顺序、单位及空列。
