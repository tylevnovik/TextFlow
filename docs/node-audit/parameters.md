# 配置链路与算法可控性

[返回](README.md) · [306 项逐键记录](parameters.csv) · [按职责查看](nodes.md)

## 怎样读这次测量

从运行时取 49 项静态定义和 14 项语义定义。参数身份用 (node_type, param_id)，不能按裸键去重。用原生测试生成的 49 项连通图，以及语料→分词→过滤后分出的完整语义图作基线。在隔离副本中给 [Inspection](../../crates/textflow-core/src/native/pipeline/check.rs#L9) 增加一份只读序列化的 plan.options。每次只替换一个字段，重新调用 inspect_workflow，比较嵌套结果路径。这项测量不经过真实表单，也没有为每个字段单跑全量语料。以下是编译差分，不是参数有效率。

|观测|数量|解释与处置|
|---|---:|---|
|计算请求有变化|266|查看 CSV 中对应路径。含在当前算法下可能不读的调优字段，不能据此推断数值结果必变。|
|请求不变|31|19 个导出字段、2 个注释或分组字段、3 个语料范围字段、选表、top_n、engine→tfidf、4 个 inherit→rten。逐类见下。|
|组合或值被拒绝|9|3 个资源固定值、路由输入模式冲突、向量单位和研究文档粒度冲突、n-gram 上界关系、最大词长、覆盖行格式、抽样比例。最后一项故意以文本探测空值字段的类型约束，不能据此认定 GUI 有缺陷。|

样本值和新建默认分列。修改数值用布局步长或边界替代、枚举取不同项、布尔反转、文本和空值用明确试值，CSV 记录每次原值及试值。遇到隐含默认时查看实际编译路径。未变字段的去向如下。

- 语料范围在 [input/selection](../../crates/textflow-core/src/native/pipeline/input/selection.rs) 解析，词表在 [plan/dictionary](../../crates/textflow-core/src/native/pipeline/plan/dictionary.rs) 选表并构造规则。它们改变输入或规则时要比较真正的输入摘要。
- top_n 存为默认展示数量。词频阈值才改变物理行。导出走 [outputs/options](../../crates/textflow-core/src/native/pipeline/outputs/options.rs)，图形样式还影响文件缓存。注释与组不执行。
- 关键词的 engine 被解析为 tfidf。分类或实体的 inherit 与本次基图的 RTen 相同。换成别的父引擎后须重新判定，不可全局删除该键。
- 正常项目绑定为只读信息，旧异常值仍可修复。[表单构建](../../apps/native/src/graph/commands/fields.rs#L185)遍历 params，可能用表格、多选、项目字段或现有结构替代字符串。**找不到 layout 不表示没开放**。输入范围还有显式文档 ID 和来源、机构、类别。enum 取值留在 CSV，布局上下限为空表示此处没有声明，不代表计算无限制。
- [可见性](../../apps/native/src/forms/node.rs#L123)已按提取方法、LDA/NMF、混合检索、窗口、Leiden、机构计数、词组和导出开关做条件化。[文档聚类接机构主题](../../apps/native/src/graph/commands.rs#L291)还在外层删除两个控件。保留这些行为，把散在两处的条件变为同一份可测规则。

### 案例　同一个冲突参数影响两步

在[建立各类词表索引](../../crates/textflow-compute/src/prepare/program.rs#L237)时，同类同键的 priority 按编译遍历顺序覆盖，first_match 保留先到项。这里的顺序是送入计算的规则顺序，不能假定等于导入文件行号。[逐词处理](../../crates/textflow-compute/src/prepare.rs#L626)另有跨类别顺序。短语别名解析后，排除优先，随后只用标准词、同义、近义中第一个命中的类别。发生匹配且模式是 first_match 时跳过该词的后续停用检查。

这意味着即使**各分表内部没有重复键**，切换冲突模式也可能改变统计结果。建议将“同类重复键取舍”和“改写后再过滤”作为可单独解释的策略，旧值按原行为绑定两项。[四次 Compute 复测](validation.md#boundary)固定一个已切分的词 Alpha、标准映射 Alpha→Beta、停用集合仅含 Beta，无额外规则。priority 的审计依次出现替换和删除，first_match 保留 Beta。再加一条排除 Alpha，两种模式均只留下删除证据。原有[自动测试](../../crates/textflow-compute/tests/word_rules.rs#L41)另覆盖同键多条规则。迁移后两种情形都要保留。

## 已实现但不等同于一个可调用节点

|来源及能力|当前入口、边界|处理建议|
|---|---|---|
|[Options 与 VectorBranches](../../crates/textflow-compute/src/model.rs#L211) 的分支、阶段、是否留审计和词项、预览|请求能表达多路甚至分阶段数据，Studio 由图编译并固定 audit、preview_stages 和按是否分词保存词项。语料与词表是另两个输入维度。|保持编译器生成分支，UI 暴露留存策略与估算，不能直接放开内部序号和绑定。|
|[独立请求与复算](../../crates/textflow-compute/src/exchange.rs)、[原始及中间材料](../../crates/textflow-compute/src/model.rs)|受支持的阶段可携带已处理词项，已有保存请求可复算。不是通用外部矩阵或历史端口协议。|加“已处理词项”适配器，声明缺词序、原文或位置时禁用句内证据，不能伪造定位。|
|[组间比较](../../crates/textflow-compute/src/contrast.rs#L57)、[语料条件](../../crates/textflow-compute/src/corpus.rs#L40)|结构化组列表、筛选条件、聚焦标志有文本、结构化或连线派生形式。|结构化编辑保留旧序列化，比较时按规范值而非原字符串，明确列出派生的 focused。|
|[矩阵共享](../../crates/textflow-compute/src/features.rs#L482)、[文档与词轴](../../crates/textflow-compute/src/features/groups.rs)|多个分析共用矩阵、标签、中心和投影。并无通用 Matrix 端口。|只暴露只读引用和维度、轴、稀疏度、权重、词表摘要，按需落盘。|
|[稳定性](../../crates/textflow-compute/src/stability.rs)、[主题对齐](../../crates/textflow-core/src/native/compare/topics.rs#L49)、[搜索对照](../../crates/textflow-core/src/native/compare/search.rs)|已能扫描部分 k、重复拟合、对照运行，主题锁名及重合度用于对齐。|稳定性、对齐和趋势产物可独立复用，保留小规模扫描入口。对齐不保证同号即同主题。|
|[研究分组](../../crates/textflow-semantic/src/research/mod.rs#L175)|底层支持 supplied 组或内部拟合。当前工作流入口是向量，不能任意接用户分组。|可选 GroupAssignment 输入。来源、有效组、空组及拟合种子进快照，接入后隐藏拟合参数。|
|[查询与分类](../../crates/textflow-core/src/workflow/semantic.rs)、[语义设置](../../crates/textflow-language/src/config.rs)|向导可展开多查询，分类共用底层批处理等设置。分类单节点没有与 embedding 完全对等的 batch_size 控件。|调度批量属执行配置，继承时显示上限和实际批次。量化批次边界必须保留，不默认承诺跨后端数值等价。|
|[查看当前图](../../crates/textflow-core/src/native/current_chart.rs)、[表输出](../../crates/textflow-files/src/report.rs)|存在 SVG、PNG、图形元数据、历史按表重建等能力，节点只有四种输出定义。|共享静态场景与编码器，标签脱敏和结果范围显式，新增图像格式入口不复算。|

## 固定选择与算法风险

以下列的是实现常量、算法策略或内部控制项，不能把它们一概计入“已有但 UI 隐藏的参数”。建议依据对研究结论的影响分层。

|算法族|代码中的选择及影响|建议开放层次和试验|
|---|---|---|
|切词、正则、顺序|[词性过滤](../../crates/textflow-compute/src/prepare/filter.rs#L34)按内置词典词性首字母 p/c/u/y/e/r/o 排除，不能代替任意 POS 标注。顺序、短语、英文例外、否定会改变图和句窗证据。|基础选保留短语。高级选顺序、词形、数字。专家列出排除集和未知词处理，保留按规则对照。比较专名与否定句。|
|词频和共现|[关联统计](../../crates/textflow-compute/src/associations.rs#L149)窗口、句和篇有不同边际计数，最小共同篇数独立。特征词排名与过滤门槛不等价。|显示计量单位、分母来源和门槛顺序，分数允许负值。不能把负关联直接交给要求正权的最短路。|
|关键词和术语|[图排序](../../crates/textflow-compute/src/features/rankers/graph.rs#L20)有 65,536 对、8,192 短语、128 主题候选、16 个位置等上限，重合参数 0.25、提升 1.1。自动模式涉及 2,000 篇或 15 万词切换，YAKE 可含标题与导入关键词。|显示实际方法、截断和命中来源，评测预设关掉参考关键词。先放开重合度和长度，资源上限先作为诊断。auto 切换边界前后要签入快照。|
|词袋聚类与评价|[聚类](../../crates/textflow-compute/src/features/spherical.rs)、[评估](../../crates/textflow-compute/src/evaluation.rs)共用表示。evaluation_space=tfidf 对应原表示路径，二值和平方根实验仍会回报实际 document_weight。|新界面用“原始表示（实际权重）”。记录零向量、抽样、单点簇规则、随机种子、原空间维度。扩展初始化选项前先确保同一矩阵可重用。|
|主题模型|[LDA](../../crates/textflow-compute/src/features/topics/lda.rs#L55)先验取 1/k，内部最多 100 步，变化门槛 0.001×k。外层迭代、种子已开放。机构内部训练用默认配置，[代码](../../crates/textflow-compute/src/features/topics.rs#L348)。|专家分开文档与词先验、收敛容限、内部迭代，默认保留兼容配置。输入矩阵的权重必须可见，别把带权拟合等同原始计数 LDA。|
|图与技术指标|[技术公式](../../crates/textflow-compute/src/technology.rs#L110)近期及基线加 1，桥接量为 min(5×介数+2×PR,1)，颠覆指标用 0.7 与 0.3，成熟度含年限/10。新颖判断的年份边界与近期计数区间需分别说明。|优先发布公式版本、量纲、近期和基期实际区间及边界样例。专家可复制成受限计算列，变更后不得沿用原指标版本。|
|稠密近邻|[索引](../../crates/textflow-semantic/src/index.rs#L75)自动在 n > max(4096,32k) 选择近似路径，M=12，构建宽度 72，种子 20261226。|基础保留自动，高级显示最终分支，专家调搜索预算及抽样精确召回检查。块宽、线程块等仅留内部。|
|稠密投影与主题|[投影](../../crates/textflow-semantic/src/project.rs#L13) K=15、负采样 5、种子 20261226，[主题](../../crates/textflow-semantic/src/topics.rs#L21)邻域宽度 15。[聚类](../../crates/textflow-semantic/src/cluster.rs)用最远点初始化。|专家开邻域、种子及负采样，分别声明各算法使用的邻域。切换算法后无关值继续保存但不进当前计算键。提供近邻保持率。|
|语义搜索与重排|[编译](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs#L142)仅混合开启时注入 BM25 和 RRF，搜索阈值、重排数可独立。分类门槛、MMR 和重排 logit 含义不同。|标明分值方向、阶段和范围。重排只显示原分，融合前后保留排名，避免统一成“置信度”。|
|输出|[图形默认](../../crates/textflow-files/src/report/options.rs)与[关键词布局](../../crates/textflow-files/src/charts/keywords.rs)固定水平螺旋、调色板、长词截取和多轮缩小。|开放字重、规模映射、标签溢出和字号。碰撞安全界限保留内部，报告实际放入数。|

## 配置协议提案

1. 每个字段定义稳定键、版本、类型、语义单位、默认表达式、上下限、步长、精度、枚举、空值意义、激活条件、互斥组、作用阶段、帮助和示例。0 可能是自动、继承、不限、关闭或合法数值，用枚举显式表示，读取旧值时逐字段映射。
2. 基础展示研究决定和分母，高级展示方法专用设置，专家展示收敛、抽样、重现和数值预算。保留参数搜索、恢复默认、与预设比较、局部重置。数值输入允许键盘精确值，步进不可跨进无效区，例如 rank_window 从 0 直接到 2。隐藏值可查看并说明失活原因。
3. 解析顺序为版本默认→命名预设快照→实例字面值→显式绑定或实验覆盖。绑定与实验同时写同一键报冲突。最后执行项目约束和依赖校验。旧代总开关仍按旧顺序覆盖。每个值记录 raw、resolved、source、active、reason、影响的阶段。跨字段检查和 CLI 在同一 Rust 解析器完成。
4. 少量有研究价值的量允许绑定命名标量，例如年份、k、阈值、种子和查询。表字段选择用列引用，词表、标签集和向量用数据端口。禁止任意表达式访问本机、隐式取多行第一项、运行中改模型。分组循环用明确的有界任务清单和实例路径。每次运行存绑定后的字面值。
5. 每个参数做四类契约测试。合法活跃变更必须到达目标操作或获得等价解释，非活跃变更不能引发无关重算，越界值在提交前定位，历史缺值、未知值和预设升级不能改写原快照。再用固定资料检测有效变化，不要求所有语料的所有参数产生不同输出。
