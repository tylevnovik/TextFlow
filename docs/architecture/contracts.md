# 改动前先确认的契约

从[架构地图](../architecture.md)选一个入口。此表给出需要一起审查的语义。字段和默认值以实现与[工作台实测清单](../node-audit/current/README.md)为准。

|改什么|数据的所有者和入口|需要共同确认的行为|
|---|---|---|
|工作流、分组和接线|Core [workflow.rs](../../crates/textflow-core/src/workflow.rs)、[参数状态](../../crates/textflow-core/src/workflow/tiers.rs)|`Workflow` 负责保存定义。节点实例 ID、稳定类型、端口 ID、边、顺序、未知扩展、配置和折叠信息均需可往返。改变默认值时明确旧记录缺字段的解释。未选择的模板不向空项目注入内容|
|节点与实际参数|[目录说明](../node-catalog-schema.md)、Core `native_index::register_nodes`、Compute [frame](../../crates/textflow-compute/src/frame.rs)|节点描述、列角色、执行函数、度量、来源应在同一节点族内维护。基础/高级/专家影响可见层级，停用条件影响值是否可用。多解必须由用户选择。零行预检不能替代真实数据校验|
|项目命令和取消|Core [Action](../../crates/textflow-core/src/engine/action.rs)、[Engine](../../crates/textflow-core/src/engine.rs)、[结果状态](../../crates/textflow-core/src/outcome.rs)|`Action` 名按 kebab-case，命令数据仍有 JSON。前台只接收一次终结。接收者消失只可跳过明确可放弃的读。`RunControl::publish` 关闭手动停止窗口，内存预留在提交前仍检查。`Committed` 只包在不可逆写入之后，不能据提示文字或断连判断可重提|
|计划和计算请求|Core [pipeline](../../crates/textflow-core/src/native/pipeline.rs)，Compute [Snapshot](../../crates/textflow-compute/src/snapshot.rs) 与 [passes](../../crates/textflow-compute/src/passes.rs)|预览与执行对相同出口组合应一致。数据库、模型和人工审批仍在运行时复核。`Query` 和 `Options` 的文档顺序、规则及真实分支进入复算请求。保留路由、pass、实例到输出的映射和从 1 开始的错误定位|
|后端和数值|[Neural](../../crates/textflow-neural/src/lib.rs)、[模型目录](../../crates/textflow-models/src/catalog.rs)、[推理程序](../../crates/textflow-infer/src/main.rs)|协议、模型指纹、引擎标签、精度、截断、词元及行顺序各有含义。协议 2 使用有界分帧。改变受支持的外形或解码需双端和独立探针验收。改变数值结果需同步引擎版本及缓存身份。同一后端先查逐行一致，跨精度按任务指标和既有容差判定|
|项目、历史和证据|Core [store](../../crates/textflow-core/src/native/store.rs)、[history](../../crates/textflow-core/src/native/pipeline/history.rs)、[finalize](../../crates/textflow-core/src/native/pipeline/finalize.rs)|`project.json` 是清单，`project.db` 记录语料和制品。`run_id`、`artifact_id`、`node_id`、`result_key`、行数和可用摘要共同限定表。旧记录只能按实际存在的字段核验。缺表、空表、缺失值和数值零分开。历史来源不可替换成当前结果。摘要能发现内容不一致，不能证明文件由谁制作|
|图表和文件|[实例后缀](../../crates/textflow-files/src/instance.rs)、[输出](../../crates/textflow-files/src/output.rs)、[报告](../../crates/textflow-files/src/report.rs)|按登记的结果基名识别 `__2` 等后缀，插件键保留原文。声明列优先，保留空列和额外列。数据顺序、缺年、分母、度量、单位、来源与用户选集随本次运行和实例走。导出回执按实际产生的文件生成|
|新手引导和交互|Studio [前台命令](../../apps/native/src/shell/tasks.rs)、[表单身份](../../apps/native/src/forms/role.rs)、[引导](../../apps/native/src/coach.rs)|控件标题可变。用角色、控件 ID、实际位置、项目和运行回执核对操作。`CompareRuns` 回执带已核实的项目号，两侧运行号和行查询必须与当前操作一致。引导进度只进偏好，业务按钮独立可用，确认和撤销仍由用户完成|

## 一次修改应让哪一层失效

|层次|复用条件和负责人|最小反例|
|---|---|---|
|工作流和完整交付|`Workflow::snapshot_hash` 记录保存的整图。[memo](../../crates/textflow-core/src/native/pipeline/memo.rs) 的布局无关摘要单独忽略位置和折叠元数据。会话还核对项目、标题、请求摘要、数据库版本及允许复用的计划|仅移位置能复用计算并产生新运行。改输出样式不能沿用旧文件。外部连接写入即使长度未变也要重验|
|输入与规则|[incremental](../../crates/textflow-compute/src/incremental.rs) 的处理器版本和规则内容决定逐篇复用，[cache](../../crates/textflow-core/src/native/pipeline/cache.rs) 保存可再生结果|改一篇只处理必要输入，语料级阈值、筛选和全局分母仍按本轮重算。改预处理语义要调整处理器标识|
|分析与分支|[branches](../../crates/textflow-compute/src/branches.rs) 和 [分析需求](../../crates/textflow-compute/src/projection/plan.rs) 定义实际输入与可共享的矩阵|同一文本下改变影响权重的掩码或排名应重算。完全命中不能再建共享矩阵。保留稳定排序和分支命中审计|
|表检查点|[checkpoints](../../crates/textflow-core/src/native/pipeline/views/checkpoints.rs) 维护格式标识、输入、配置、列意义和前置身份|同名异表、插入同类实例、重排或换口后不能错取。未提交尝试的合法中间量不能当成已发布成果|
|向量|Language [cache](../../crates/textflow-language/src/cache.rs) 与 [batch](../../crates/textflow-language/src/batch.rs) 保留模型、后端、输入与有效批次身份，GPU 包含设备和内核信息|动态 INT8 更换相邻文本需核对整批。完整复算只可复用本次已写向量。进程重启不得改变输入顺序|
|列式数据与图|[Packed](../../crates/textflow-core/src/table.rs) 处理适合列存的固定结构。Files 的图布局、导出票据和来源绑定各自复用|晚出现字段、稀疏或嵌套对象回退通用读取。重复图名、改颜色、改筛选后核对图像、来源和实际文件|

改动序列化时先比较原始请求和现有项目的读写。1.0 前可以作明确的破坏性变更，必须记录影响及旧数据的处理。历史结果不得无提示地按新算法重新解释。对外格式或算法口径变更、精度和引擎标识变化分别评估。纯调度重排若逐行、审计和精度相同可以沿用契约。未验证就绪的运行时或模型不可静默替代用户选择。
