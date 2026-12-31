# Core 项目存储和历史证据

本目录沿用仓库根目录的构建与验证要求。修改存储或历史读取时，先核对下列契约。

- 修改已有项目的清单和 SQLite 数据由 `store::mutate` 统一管理。SQLite 提交前失败只撤销本次创建的外部文件，提交后的发布失败通过 `crate::outcome::Committed` 识别，保留待恢复的清单和本机授权。工作区授权路径不进入可迁移的项目。
- 读取选定项目的运行清单用 `store::manifest`。按运行号用 `crate::archive::lookup_run`，需要已完成或部分完成的结果用 `result_run`。先排除编号歧义再检查状态。项目、两侧运行和行查询共同确定一次对比。
- 历史表以运行、制品、生产节点、结果键和行数定位。按键查找用 `crate::archive::TableRef::find`，已选中的记录用 `from_record`。计划阶段的 `verify` 只核对数据库身份，消费阶段在本次读取的连接上用 `read` 或 `read_origins` 校验内容。保留各调用方的压缩和解压上限、流式解码、Packed 表及取消检查。
- `pipeline/history.rs` 仅为新增表绑定已压缩的表体、独立预览和来源索引。`pipeline/input.rs` 在输出原文时计算 `execution_plan.corpus_sha256`，完整复用也以本次写出的快照为准。旧档缺字段时检查现存信息和原有复算约束，禁止据当前内容回填历史摘要。摘要用于发现错绑或损坏，无法验证同时被重写的清单和数据。
- 原文由 `store::corpus::Snapshot` 读取，流式回调须读到数组末尾并在验证成功后发布。批量查词复用一次准备结果。跨请求复用要匹配完整绑定，重新核对压缩词序表及原文。Windows 可保留一个已验证原文的只读句柄，允许复制、改名和删除。无法保护文件时重新校验字节，缺少摘要的旧档重新读取。

## 局部验证

- `cargo test --locked -p textflow-core --lib`
- `cargo test --locked -p textflow-core --test composition versions::`
- `cargo clippy --locked -p textflow-core --all-targets --no-deps -- -D warnings`
- 比较存储读写成本用 `cargo test --release --locked -p textflow-core --lib measure_ -- --ignored --nocapture --test-threads=1`。探针交替测量相同字节，单独列出原文无句柄保护时的复核成本。
- 发布版工作流测试把 `TEXTFLOW_NATIVE_RESOURCES` 指向当前工作树的 `resources` 绝对路径。用 `cargo test --release --locked -p textflow-core --test composition versions::repeated_and_batch -- --nocapture` 检查增量、热查与文件替换，用 `cargo test --release --locked -p textflow-core --test composition bulk:: -- --ignored --nocapture` 比对批量与逐词证据。

## 开工前核对

对照项目清单、SQLite、外部快照和历史表的读写双方。改持久化语义时，本卡复测重开、损坏输入和重复导出，集成人在最终版本统一运行 `cargo xtask test-workflows`。
