# 问题登记与设计决策

[总览](README.md) · [逐节点](nodes.md) · [实验记录](validation.md) · [分期](roadmap.md)

本页按用户损失和前后依赖排列。P0 为影响结论、复现或后续改造安全性的前置项，不意味着每项都是执行错误。P1 为高频组合瓶颈，P2 为在已有契约上扩展。小、中、大分别涉及单个模块、跨层协议、跨版本存储或调度。实验名对应 [cases.csv](cases.csv)，引用相对仓库根。以下决策均为提案，尚未修改 0.4.6。

<a id="f01"></a>

## F01　表连接存在画布上看不见的依赖　P0 · 中

**复现**　`one-join` 只接左表，检查通过，运行时才报未知 keyness_table。另建同图词篇表，将右侧配置指向它，完全不画右边，`hidden-join` 得到 2,367 行，与显式接线的整表逐行相同。图中右表改名、换分支或只执行祖先时，依赖可能消失。指标门禁也有类似读取分支。

**依据**　[表指令编译](../../crates/textflow-core/src/native/pipeline/plan/branches.rs#L97)只对部分操作强制输入。[执行器](../../crates/textflow-compute/src/control.rs#L113)优先查端口，再用配置键回退。[表单候选](../../apps/native/src/graph/commands/project_fields.rs#L161)还从当前结果对象行提取可选字段，草稿刚换分支或旧表为空时，建议列未必代表新输入。兼容回退需要保留给旧图。

**决定**　先做显式依赖清单。新建图要求声明每一端口，老图加载时解析隐式边并标来源，零个或多个候选都进入修复。保留字符串查找最省代码，但破坏子图裁剪。验收要求缺右表在运行前锁定具体端口，旧例结果及行序不变，任一真实父节点变化都使连接失效。

<a id="f02"></a>

## F02　同一根导出线的内容受邻近节点影响　P0 · 中

**复现**　`cluster-alone` 只接文档聚类到 CSV，得到聚类和主题摘要两个文件。增加未连到 CSV 的主题模型后，`cluster-with-tm` 只写聚类。两次聚类都是 240 行。未发生串写，但同一个连线含义变化，自动交付脚本可能丢一份表。

**依据**　[输出集合](../../crates/textflow-core/src/native/pipeline/outputs.rs#L204)在无主题建模时追加摘要。[主题表生成](../../crates/textflow-compute/src/features/topics.rs#L330)与[聚类摘要](../../crates/textflow-compute/src/features/groups.rs)存在不同生产者。

**决定**　依赖 F01，给文档组摘要、模型主题摘要、机构内部摘要独立端口。旧图保留伴随输出策略并列清单，新图由用户明确勾选。只改文件名无法解除表身份冲突。验收用以上两图加两个同类实例，新增无关节点不得改变既有端口的内容、列、文件数及目标。

<a id="f03"></a>

## F03　词簇、文档组和拟合主题混用　P0 · 大

**实测**　`inst-base → inst-after` 只改词聚类 k 从 4 到 12，838 行词簇表发生变化，153 行机构表与 4 行摘要的完整负载逐值相同。选择 7 主题与 LDA 则出现 189 行机构表。文档聚类输入直接沿用已有组，界面已经隐藏该分支不适用的训练项。不能将这种行为误判为 k 整体失效。

**依据**　[编译](../../crates/textflow-core/src/native/pipeline/plan.rs#L750)、[取词与拟合](../../crates/textflow-compute/src/features/topics.rs#L330)、[表单分支](../../apps/native/src/graph/commands.rs#L291)。词簇只提供词集合，训练采用本节点算法、k 和默认训练配置。主题建模的文档主题表不能直接替代两个既定来源。

**决定**　依赖 F02、F06。立即说明“取词后重新拟合”，新图明确选择已有成员、另拟主题或按词簇汇总词篇贡献。后者回答另一问题，必须单独命名。直接把原线解释成按簇号汇总会改变存量研究。验收要求三种方案显示不同分母，复用已有主题时拟合计数为 0，旧例保留 153 行。

<a id="f04"></a>

## F04　规则、分词和参数有多个控制者　P0 · 中

**事实**　[Plan 配置合成](../../crates/textflow-core/src/native/pipeline/plan.rs#L675)把词表源关闭项施加到组件，缺步骤时也会重设开关。[分表与覆盖](../../crates/textflow-core/src/native/pipeline/plan/dictionary.rs)兼容文本和结构化值。[编辑器](../../apps/native/src/graph/commands.rs#L32)对旧短语配置有专门补值。先小写再要求保留大小写，或把总开关关掉后局部打开，用户看到的设置不能单独解释输出。正则与最终套词也在不同阶段。

**决定**　建立编译后的参数解释表，列出配置、来源、有效值、激活条件、受谁覆盖、算法版本，保留老值可回读。优先复用有序配方，按需要展开。把每条清洗规则实体化为画布节点会抬高维护与连线成本。验收覆盖总关局开、旧缺值、改变词典、未知键保留、两路不同覆盖及重放摘要一致。[逐键结果](parameters.md)

<a id="f05"></a>

## F05　上游有样本，下游缺行原因难定位　P0 · 大

**实测**　专利 180 篇均有过滤记录，1 篇的 filtered_tokens 为空，文档聚类和文档主题均为 179 行。混合集合 260→258。未发现这些记录从项目被删除。用户只看结果可能把非空子集的占比当成全部。共现和关键词聚合后，一项还可能对应多条证据。

**依据**　[过滤](../../crates/textflow-compute/src/prepare/filter.rs)、[零行统计](../../crates/textflow-compute/src/features/spherical.rs#L242)、[运行详情](../../crates/textflow-core/src/native/pipeline/history.rs#L384)、[语境检索](../../crates/textflow-core/src/native/concordance.rs)。已有样本和部分专用追溯，缺通用的对象去向和排除契约。

**决定**　记录分母、按原因计数与稀疏异常索引，聚合贡献按需从相同快照求证。全量记录每次词出现的所有下游贡献最直接，但关系数随窗口和分支乘增。依赖 F01，验收要求从 NTRS-19780005931 正查到空行，亦能从聚类分母反查到该 ID。无法复原时明确标记，禁止借当前语料补历史。

<a id="f06"></a>

## F06　类型、编辑器和编译器的可连接性分开维护　P0 · 大

**事实**　[类型表](../../crates/textflow-core/src/workflow.rs#L209)按语料序和已知表判断，[编辑器](../../crates/textflow-core/src/workflow/connections.rs#L68)会补分词或限制聚焦来源，[规划器](../../crates/textflow-core/src/native/pipeline/plan.rs#L369)又按生产者验证。词频表对 AnyTable 形式兼容，却不能当聚焦词表。相似的图端口还要求同一建图实例，`cross-graph` 被正确拒绝。不能用候选差集直接统计缺陷。

**决定**　共享端口解析器，允许由语义角色、结构和来源约束共同决定。缺分词须显示桥接预览，图两表改为一个强类型句柄，跨图继续拒绝。全部开放为表实现快，但单位和 ID 空间无法保证。验收覆盖 [1,059 组测量](connections.csv)及状态组合，要求每个界面候选有编译器一致的直接、转换、待定或拒绝原因。

<a id="f07"></a>

## F07　外部表、历史产物和第二来源没有对等入口　P1 · 大

**复现**　`external` 用真实 377 行词频 CSV 回送 Compute，因没有正文列而拒绝。Studio 的导入针对语料，选正文会导致重新分词，不能保留原表含义。`two-source` 两个项目源被拒绝。历史结果可读可重新导出，未见可作为任意新图端口的标准输入。

**依据**　[导入](../../crates/textflow-core/src/native/corpus/ingest.rs)、[计划约束](../../crates/textflow-core/src/native/pipeline/plan.rs#L154)、[历史读取](../../crates/textflow-core/src/repository.rs)、[Compute 交换](../../crates/textflow-compute/src/exchange/input.rs)。

**决定**　依赖 F06。允许新建图以表为根，外部快照、历史引用、当前文档集合分开，换库时验证字段、单位和键映射。只加“外部词频图”会为每个分析重写入口。验收要求无语料图能生成词云，回放断开源文件后仍可用固定副本，不允许跨项目同号误连。

<a id="f08"></a>

## F08　分配表和表操作无法构成可重复的数据加工链　P1 · 大

**复现**　`filter-freq` 已能按 tf > 2 把 838 行分为 171 与 667 行。再加同类连接时 `repeat-join` 被拒。切分和时间桶产生分配行，不改变后续文本主线。[语料图](../../crates/textflow-core/src/native/pipeline/plan/branches.rs#L149)、[固定表名](../../crates/textflow-compute/src/control.rs#L122)、[去重限制](../../crates/textflow-core/src/native/pipeline/plan.rs#L154)。已有分流不等于通用数据准备。

**决定**　依赖 F01、F06。每个步骤实例持有独立输出，优先做选列、筛选、排序、聚合、键连接、纵向合并、透视和按 ID 回选语料。仅交给 Wasm 会让常规整理也需要编程并遇到容量限制。验收要求分桶后按桶聚合、两次连续连接、回选训练集无测试文档、空表保留列，复现步骤均不用电子表格。

<a id="f09"></a>

## F09　指标和结果范围没有贯穿计算、查看、导出　P1 · 中

**实测**　`top3` 仍有 838 个词，`tf3` 剩 171 个。关键词同时含项目与逐篇，快速汇总另筛项目级。按项目分数、按篇覆盖和原频次画图回答的问题不同。[词频参数](../../crates/textflow-compute/src/tuning.rs#L145)、[临时汇总](../../crates/textflow-core/src/quick.rs)、[图表字段](../../apps/native/src/results/charts.rs#L299)。

**决定**　依赖 F06。每列声明指标、单位、范围、分母、截断策略。提取算法保留为同任务选项，逐篇和全库拆口，C/NC-Value 保留独立全库计分。仅更名无法防止跨表双计。验收要求显示“838 行中展示 3 行”，同一结果导出全表和当前选择的行数分别可核对。

<a id="f10"></a>

## F10　矩阵、标签、二维坐标和质量评价耦合　P1 · 大

**事实**　[共享矩阵](../../crates/textflow-compute/src/features.rs#L482)、[评估](../../crates/textflow-compute/src/evaluation.rs)、[语义聚类](../../crates/textflow-semantic/src/cluster.rs)。`semantic-evaluate` 的强制边被编译拒绝。已有三种传统权重和重启评估，默认二维评估却可能让读者误解为原空间。不同模型即使同维也不能直接混合。

**决定**　依赖 F06、F07。矩阵作为受控只读引用，标签、投影和评价分离，原空间为新方案推荐值，历史保持原值。立即统一两套物理内核易改变数值累积顺序，应先统一逻辑接口。验收以六组词袋对照、两组稠密向量核对维数、样本、标签置换和评估空间，错序按键重排或阻止执行。

<a id="f11"></a>

## F11　方向、时间和技术指标有易误读的默认假设　P0 · 中

**依据**　[定向与回退](../../crates/textflow-compute/src/network/paths.rs#L7)对有向无环输入取加权最长路，有环时给排名。建图源为共现，词对顺序不提供引用证据。[空年份解析](../../crates/textflow-core/src/native/pipeline/plan/analysis.rs#L86)使用运行时本机年份，[技术指标](../../crates/textflow-compute/src/technology.rs#L110)把缺中心性置零。固定请求可重放，同一未固定年份的图跨年重新编译可能变化。

**决定**　依赖 F04、F06。记录时间基准和实际算法，技术量表附公式和缺值标志，方向不明只提供无向解释。把所有边对称化会损失真实引文。验收模拟跨年编译、固定请求、反向词对、环图与缺图三种值，确认警告同时到达图、日志、报告。

<a id="f12"></a>

## F12　模型原分、判定、人工改判和跨项目审批边界　P1 · 中

**实测**　9 条开放回答有 8 条因最低置信度待确认。将 49 项测试图转入新工作区，原复核 ID 找不到，142 行进入阻断。这是有效保护。分类页支持阈值试算和复核，尚难把已复核标签作为新的稳定统计输入。[分类](../../crates/textflow-language/src/classify.rs)、[复核](../../crates/textflow-core/src/native/reviews.rs)、[状态绑定](../../crates/textflow-core/src/native/pipeline/plan/branches.rs#L227)。

**决定**　按对象、任务、标签集和时间保存判定覆盖层，复核队列保留人工操作，工作流只读已确认快照。直接改写预测表更省空间却破坏原始证据。依赖 F05、F07。验收要求改阈值时推理次数不增加，人工结果与原预测可并排导出，缺旧任务不放行。

<a id="f13"></a>

## F13　计算身份与画布状态耦合，预览按最近节点命中　P0 · 大

**复现**　无保存重跑命中整项复用。仅移动保存、改云上限保存时，输入摘要一致，整项均未命中，文档仍复用 240 篇。重复保存本身也可打断命中，不能仅归因于坐标。[档案摘要](../../crates/textflow-core/src/workflow.rs#L27)、[整项身份](../../crates/textflow-core/src/native/pipeline/memo.rs#L30)。[预览定位](../../apps/native/src/graph/commands.rs#L716)倒查节点 ID，入口查找不要求当前草稿与历史配置一致。

**决定**　保存完整图摘要，另建逻辑计算、数据、视图、文件键。检查器始终展示运行来源与差异。直接忽略图摘要可能误复用错误的依赖。依赖 F01、F04。验收要求移动零分析、改云上限只重布局、换规则只使相关后继过期，历史预览不冒充草稿。

<a id="f14"></a>

## F14　结果图、当前图存档和报告图并非同一张图　P1 · 大

**复现**　`figures` 的两个 PNG 节点和一个 HTML 得到 5 个文件。页面关键词覆盖榜、批量综合得分、词云三个统计口径和视图不同。词年表可在结果页看趋势，却无直接 PNG 端口。导出依赖已知结果名。[页面](../../apps/native/src/results/charts.rs#L286)、[当前图](../../crates/textflow-core/src/native/current_chart.rs)、[批量](../../crates/textflow-files/src/charts.rs#L282)。

**决定**　依赖 F06、F09、F13。将图表规格与写文件拆开，结果页仍可一键查看并提升为节点。继续扩充结果键分派改动小，但无法覆盖外部表或插件。验收见[可视化](visualization.md)，同一视图与导出的标注、选集、数据摘要必须一致。

<a id="f15"></a>

## F15　研究字段与共享语义配置隐含前提　P0 · 中

**实测**　同一 48 篇题名，来源写为 NASA NTRS 会议论文等，精确别名未命中，研究输出只有 5 张非空表。另加规范类型字段，达到 9 张。[类别别名与内部分组](../../crates/textflow-semantic/src/research/mod.rs#L73)、[语义编译](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs)。门槛 0 的子节点可能继承上游候选数，不能按数字字面解释为零条。

**决定**　先做输入覆盖和有效参数预检，分组、索引和编码显式可复用。按子串猜类型会把讨论专利的论文分错。保留精确别名，用户确认映射。验收要求区分未识别类型、缺字段、无达标候选和运行失败，给每张空表原因，换映射不重编码。

<a id="f16"></a>

## F16　大型图编辑与执行缺少局部操作边界　P1 · 大

[Graph](../../apps/native/src/graph.rs#L155)用单选 ID 和整图撤销栈，已有对照分支、路径高亮、布局、撤销重做。[预检](../../crates/textflow-core/src/native/pipeline/check.rs#L70)克隆全图再编译。[实验](../../crates/textflow-core/src/native/experiments.rs)可以覆盖指定节点参数，但与任意子图执行不同。大图反复改一个参数时整图快照及连线重绘会放大负担，未实测发布版帧耗时。

依赖 F01、F13，先增加多选、原子替换、目标端口执行，再按实测热点做局部布局与撤销补丁。立即引入循环图会使失效和恢复难以验证。验收要求取消保留上次成功运行，失败可从有效检查点续做，批量修改一次撤销，600 节点检查不占 UI 线程。

<a id="f17"></a>

## F17　扩展契约与原生节点不对称　P1 · 中

[插件注册](../../crates/textflow-core/src/native/plugins.rs)、[Wasm 主机](../../crates/textflow-wasm/src/lib.rs)、[表步骤](../../crates/textflow-compute/src/plugins.rs)。单进单出扁平标量表可接工作流，无法声明列角色、复用自定义渲染或传矩阵。空结果难推断字段，大表有传输上限。

依赖 F06。v1 保持原限额与模块校验，为插件输出增加用户可保存的结构映射。以后 v2 可声明结构、确定性及分批能力。开放原生动态库会增加平台和隔离成本。验收要求 v1 样例结果不变，空表、超限、缺插件、版本错误有独立诊断，未知插件只读可查，项目内容不自动触发安装。
