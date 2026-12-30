# 逐节点审查与迁移索引

[总览](README.md) · [可筛选映射](mapping.csv) · [全部参数](parameters.csv) · [端口逐对测量](connections.csv) · [实际字段](schemas.csv)

按运行时目录顺序编号，名称用画布标题。每个节点列出内部行为、触发场景、改造决定与对应问题。入出为持久化端口，星号表示可多连，方括号是目录声明的结果键。未标结果键时可能仍有内部审计或汇总。上游和下游按两实例空图分别探测，两种条件来源取并集，含需要分词桥的候选。同类表示另一个实例，**不保证整图可执行**。逐对文件区分底层、直接、插分词和被拒。

除注释、分组外，当前按活动图或实验方案执行。下文的复用指图内分支或已保存结果的查阅与导出。均未发现把某一历史端口直接拖作新运行根、从选中节点按需执行的通用命令。参数缺口、非计算字段和隐藏常量分别见[参数审查](parameters.md)与 CSV。

|编号|现节点|决定|问题|
|---|---|---|---|
|N01|[套用词表](#n01)|保留→规则应用|[F04](findings.md#f04)|
|N02|[时间分桶](#n02)|改为派生列预设→时间分桶|[F08](findings.md#f08)|
|N03|[构建网络](#n03)|保留→建图|[F06](findings.md#f06)|
|N04|[基础清洗](#n04)|保留→清洗|[F04](findings.md#f04)|
|N05|[聚类评估](#n05)|扩展→聚类评估|[F10](findings.md#f10)|
|N06|[社区发现](#n06)|保留→社区发现|[F06](findings.md#f06)|
|N07|[条件路由](#n07)|拆为语料分流和表行分流，共用谓词|[F08](findings.md#f08)|
|N08|[共现分析](#n08)|保留→共现|[F05](findings.md#f05)|
|N09|[语料输入](#n09)|扩展→语料引用与范围|[F07](findings.md#f07)|
|N10|[文档去重](#n10)|保留→文档去重|[F05](findings.md#f05)|
|N11|[词表输入](#n11)|合为节点预设→词表引用|[F04](findings.md#f04)|
|N12|[文档聚类](#n12)|拆→文档表示、球面聚类、投影和组摘要|[F10](findings.md#f10)|
|N13|[特征词筛选](#n13)|保留→特征选择|[F10](findings.md#f10)|
|N14|[按元数据筛选](#n14)|合入→筛选的文档模式|[F08](findings.md#f08)|
|N15|[过滤词项](#n15)|保留→词项过滤|[F05](findings.md#f05)|
|N16|[聚焦词项](#n16)|扩展→词集合筛选|[F06](findings.md#f06)|
|N17|[词频统计](#n17)|保留→频次统计|[F09](findings.md#f09)|
|N18|[网络指标](#n18)|保留→网络指标|[F11](findings.md#f11)|
|N19|[分组](#n19)|重定位→画布分组|[F13](findings.md#f13)|
|N20|[分组比较](#n20)|保留→组间比较|[F09](findings.md#f09)|
|N21|[机构关键词分析](#n21)|合并→机构交叉汇总的词模式|[F03](findings.md#f03)|
|N22|[机构主题分析](#n22)|拆→主题拟合或已有成员，再机构交叉汇总|[F03](findings.md#f03)|
|N23|[连接结果表](#n23)|扩展→键连接|[F01](findings.md#f01)|
|N24|[关键性分析](#n24)|保留→关键性检验|[F09](findings.md#f09)|
|N25|[关键词聚类](#n25)|改名→词项聚类|[F03](findings.md#f03)|
|N26|[关键词提取](#n26)|拆→逐篇提取、项目汇总及全库术语|[F09](findings.md#f09)|
|N27|[链接预测](#n27)|保留→潜在连接|[F11](findings.md#f11)|
|N28|[主路径分析](#n28)|拆→骨干森林、定向路径|[F11](findings.md#f11)|
|N29|[人工复核门禁](#n29)|保留→复核门禁|[F12](findings.md#f12)|
|N30|[合并语料](#n30)|扩展→集合合并|[F07](findings.md#f07)|
|N31|[元数据标准化](#n31)|保留→元数据规范|[F04](findings.md#f04)|
|N32|[统一写法](#n32)|保留并可展开→规范化与正则替换|[F04](findings.md#f04)|
|N33|[注释](#n33)|重定位→画布注释|[F13](findings.md#f13)|
|N34|[叠加临时词表规则](#n34)|合入可展开配方→临时覆盖|[F04](findings.md#f04)|
|N35|[结果门禁](#n35)|保留→指标门禁|[F01](findings.md#f01)|
|N36|[语料抽样](#n36)|保留→抽样|[F08](findings.md#f08)|
|N37|[保存 CSV](#n37)|保留→表文件的 CSV 预设|[F02](findings.md#f02)|
|N38|[保存 HTML 报告](#n38)|拆→报告编排与 HTML 写出|[F14](findings.md#f14)|
|N39|[保存 PNG](#n39)|拆→独立图形规格与图片写出|[F14](findings.md#f14)|
|N40|[保存 XLSX](#n40)|保留→表文件的工作簿预设|[F02](findings.md#f02)|
|N41|[选择词表分表](#n41)|合入可展开配方→分表选择|[F04](findings.md#f04)|
|N42|[相似度计算](#n42)|拆→相似度与近邻截取|[F10](findings.md#f10)|
|N43|[语料切分](#n43)|扩展→划分及分区选择|[F08](findings.md#f08)|
|N44|[技术分类](#n44)|保留→指标规则分类|[F11](findings.md#f11)|
|N45|[技术指标](#n45)|保留→技术指标|[F11](findings.md#f11)|
|N46|[词项文档分析](#n46)|保留→词篇长表|[F10](findings.md#f10)|
|N47|[词项年份分析](#n47)|保留→词年长表|[F11](findings.md#f11)|
|N48|[切词](#n48)|拆→分词与短语、词形处理、n-gram 派生|[F04](findings.md#f04)|
|N49|[主题建模](#n49)|拆→主题拟合、质量与命名|[F10](findings.md#f10)|
|N50|[文本向量](#n50)|拆→文本单元、编码、向量索引|[F15](findings.md#f15)|
|N51|[语义近邻网络](#n51)|保留→近邻|[F15](findings.md#f15)|
|N52|[语义去重](#n52)|改名→疑似重复对|[F12](findings.md#f12)|
|N53|[语义检索](#n53)|保留→检索，可展开稀疏召回和融合|[F15](findings.md#f15)|
|N54|[相关性重排](#n54)|保留→重排|[F15](findings.md#f15)|
|N55|[语义聚类](#n55)|合到→球面聚类的稠密实现|[F10](findings.md#f10)|
|N56|[语义地图](#n56)|扩展→降维投影|[F15](findings.md#f15)|
|N57|[语义主题](#n57)|保留→密度主题与描述|[F10](findings.md#f10)|
|N58|[语义关键词](#n58)|保留→向量关键词，复用候选接口|[F09](findings.md#f09)|
|N59|[研究趋势与关联](#n59)|拆→历史近邻、跨域关联、群组统计、年度演化|[F15](findings.md#f15)|
|N60|[情感分析](#n60)|保留→情感打分，抽出裁决|[F12](findings.md#f12)|
|N61|[命名实体识别](#n61)|保留→实体提及|[F12](findings.md#f12)|
|N62|[零样本分类](#n62)|保留→按候选标签打分|[F12](findings.md#f12)|
|N63|[立场识别](#n63)|保留→相对陈述的立场|[F12](findings.md#f12)|

<a id="n01"></a>

### N01　套用词表　·　保留→规则应用

`apply_dictionary_rules`　先排除，再按标准词、同义、近义顺序选首个匹配的类别，最后按冲突模式决定是否对改写词再查停用表，产生保留词与审计行。还受项目词表源开关约束。

- 输入　‘Token 输入’ `token_corpus_in · TokenCorpus`、‘词表输入’ `dictionary_set_in · DictionarySet`
- 输出　‘规则处理后 Token’ `token_corpus · TokenCorpus`、‘审计表’ `audit_table · AuditTable` [audit_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、词表输入、按元数据筛选、合并语料、元数据标准化、统一写法、叠加临时词表规则、语料抽样、选择词表分表、切词
- 下游　套用词表、条件路由、共现分析、文档聚类、特征词筛选、过滤词项、聚焦词项、词频统计、分组比较、连接结果表、关键性分析、关键词提取、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、词项文档分析、词项年份分析、主题建模
- 参数及新建默认　应用标准词 `true`，应用同义词 `true`，应用近义词 `true`，应用停用词 `true`，应用排除词 `true`，冲突处理 `"priority"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为规则处理后 Token · 180 条，审计表 · 540 条，计时范围 `preparation`。

**规则 · [F04](findings.md#f04)**　项目关停用、本节点打开时本地值不能决定结果。给每类规则显示最终开关、冲突赢家和被遮蔽理由，支持对照原词与规范词。

实现见 [prepare.rs](../../crates/textflow-compute/src/prepare.rs#L626) · [prepare/program.rs](../../crates/textflow-compute/src/prepare/program.rs#L237) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n02"></a>

### N02　时间分桶　·　改为派生列预设→时间分桶

`bucket_by_time`　年、五年或十年分桶，非整数年份会跳过，产物是文档桶分配表。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘时间分桶表’ `time_bucket_table · AnyTable` [time_bucket_assignments]
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　时间字段 `"year"`，分桶粒度 `"year"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**组织 · [F08](findings.md#f08)**　不能直接把桶当新元数据送入下一项分组。新增带缺失原因的桶字段并保留旧表投影，按年代比较无需手连。

实现见 [corpus/partitions.rs](../../crates/textflow-compute/src/corpus/partitions.rs)。

<a id="n03"></a>

### N03　构建网络　·　保留→建图

`build_network`　从共现边按来源和阈值筛选，可二值化及截边，建紧凑邻接结构，发布点表与边表。

- 输入　‘共现表输入’ `cooccurrence_table_in · CooccurrenceTable`
- 输出　‘网络节点表’ `graph_node_table · GraphNodeTable` [graph_node_table]、‘网络边表’ `graph_edge_table · GraphEdgeTable` [graph_edge_table]
- 上游　共现分析
- 下游　社区发现、条件路由、网络指标、连接结果表、链接预测、主路径分析、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　最小边权重 `1`，最大边数 `5000`，边权来源 `"count"`，使用无权网络 `false`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为网络节点表 · 17 条，网络边表 · 17 条，计时范围 `node`。

**网络 · [F06](findings.md#f06)**　点边两线易混图，外部引文边无入口。输出 Graph，保存方向、删边计数、权重单位，保留两个表投影。

实现见 [network.rs](../../crates/textflow-compute/src/network.rs) · [native/pipeline/plan/analysis.rs](../../crates/textflow-core/src/native/pipeline/plan/analysis.rs)。

<a id="n04"></a>

### N04　基础清洗　·　保留→清洗

`clean_text`　HTML、网址、电话、邮箱、控制符、符号、全半角、大小写、空白等开关按程序顺序作用于文本。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘清洗后语料’ `clean_corpus · CleanCorpus`
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、共现分析、文档聚类、特征词筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、统一写法、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　去 HTML `true`，去 URL `true`，去邮箱 `false`，去手机号 `false`，去控制符与零宽空格 `false`，统一空白 `true`，统一标点 `true`，全半角归一 `true`，英文小写 `true`，去表情 `false`，去特殊字符 `false`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为清洗后语料 · 180 条，计时范围 `preparation`。

**文本 · [F04](findings.md#f04)**　先小写会影响后面的大小写保留，先去符号会改短语。展示有序步骤和字符差异，共享清洗配方，避免十个开关变十个节点。

实现见 [prepare.rs](../../crates/textflow-compute/src/prepare.rs) · [prepare/program.rs](../../crates/textflow-compute/src/prepare/program.rs)。

<a id="n05"></a>

### N05　聚类评估　·　扩展→聚类评估

`cluster_evaluation`　在原表示或二维投影上算轮廓、DB、分组，附候选 k、重启稳定性。默认投影和欧氏距离。

- 输入　‘文档聚类输入’ `document_cluster_table_in · DocumentClusterTable`
- 输出　‘聚类评估表’ `cluster_evaluation_table · AnyTable` [cluster_evaluation_table]
- 上游　文档聚类
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　评估空间 `"projection"`，评估距离 `"euclidean"`，轮廓系数抽样篇数 `0`，输出各组明细 `true`，对照其他 K 值 `""`，每个 K 额外复算次数 `0`，稳定性起始种子 `42`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**表示 · [F10](findings.md#f10)**　只接传统文档聚类。统一接同对象的标签及表示，分开拟合空间和评估空间，使用投影必须明示。

实现见 [evaluation.rs](../../crates/textflow-compute/src/evaluation.rs) · [stability.rs](../../crates/textflow-compute/src/stability.rs)。

<a id="n06"></a>

### N06　社区发现　·　保留→社区发现

`community_detection`　贪心模块度、标签传播或 Leiden，设最小规模，Leiden 有分辨率、种子与重启。

- 输入　‘节点表输入’ `graph_node_table_in · GraphNodeTable`、‘边表输入’ `graph_edge_table_in · GraphEdgeTable`
- 输出　‘社区表’ `community_table · CommunityTable` [community_table]
- 上游　构建网络
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　社区方法 `"greedy_modularity"`，最小社区规模 `1`，Leiden 分辨率 `1`，Leiden 随机种子 `42`，Leiden 重复次数 `3`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为社区表 · 17 条，计时范围 `node`。

**网络 · [F06](findings.md#f06)**　共享图时每次仍需两条线。改接 Graph，输出成员、质量和未分配原因，对照方法时按成员重合对齐。

实现见 [network/communities.rs](../../crates/textflow-compute/src/network/communities.rs) · [network/leiden.rs](../../crates/textflow-compute/src/network/leiden.rs)。

<a id="n07"></a>

### N07　条件路由　·　拆为语料分流和表行分流，共用谓词

`conditional_router`　按元数据或表字段分匹配、未匹配两组和摘要。配置改变有效端口，比较结果也是表。

- 输入　‘语料输入’ `corpus_in · CorpusTable`、‘表格输入’ `table_in · AnyTable`
- 输出　‘匹配语料’ `matched_corpus · CorpusTable`、‘未匹配语料’ `unmatched_corpus · CorpusTable`、‘匹配表格’ `matched_table · AnyTable`、‘未匹配表格’ `unmatched_table · AnyTable`、‘路由摘要’ `route_summary · AnyTable` [conditional_route_summary]
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、语料输入、文档去重、文档聚类、特征词筛选、按元数据筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、合并语料、元数据标准化、统一写法、结果门禁、语料抽样、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、连接结果表、关键性分析、关键词提取、人工复核门禁、合并语料、元数据标准化、统一写法、结果门禁、语料抽样、保存 CSV、保存 HTML 报告、保存 XLSX、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　条件来源 `"corpus_metadata"`，字段 `"institution"`，运算符 `"in"`，条件值 `""`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**编排 · [F08](findings.md#f08)**　过滤频次大于 2 确实能做，切模式会留下无效边。只展示当前端口，切换列出失效边，单分支用筛选预设。

实现见 [native/pipeline/plan/branches.rs](../../crates/textflow-core/src/native/pipeline/plan/branches.rs) · [control/predicate.rs](../../crates/textflow-compute/src/control/predicate.rs)。

<a id="n08"></a>

### N08　共现分析　·　保留→共现

`cooccurrence_analysis`　窗口、句、篇三种计数，支持跨句控制、独立篇数门槛、关联分数和截断。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘共现表’ `cooccurrence_table · CooccurrenceTable` [cooccurrence_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　构建网络、条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　共现单位 `"window"`，共现窗口 `5`，允许窗口跨句 `true`，最小共现次数 `2`，词对最少覆盖篇数 `1`，关系分值 `"log_count"`，最多保留词对 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为共现表 · 17 条，计时范围 `node`。

**统计 · [F05](findings.md#f05)**　窗口和图排序窗口口径不同。输出边带计数单位、边际量及可查询证据，计数与打分可复用，改分数不重切词。

实现见 [associations.rs](../../crates/textflow-compute/src/associations.rs) · [pairs.rs](../../crates/textflow-kernels/src/pairs.rs)。

<a id="n09"></a>

### N09　语料输入　·　扩展→语料引用与范围

`corpus_input`　当前项目下全体、条件或选中文档。项目选择还可带编号、来源、机构和类别，先筛后跑。

- 输入　无
- 输出　‘语料’ `corpus · CorpusTable`
- 上游　无
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　资源来源 `"project_corpus"`，处理范围 `"all_documents"`，起始年份 `null`，结束年份 `null`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为语料 · 240 条，计时范围 `input`。

**输入 · [F07](findings.md#f07)**　同图只容一个源。允许绑定多个带版本的集合，运行冻结 ID 和内容摘要，换库时提示未匹配范围。

实现见 [native/pipeline/input/selection.rs](../../crates/textflow-core/src/native/pipeline/input/selection.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n10"></a>

### N10　文档去重　·　保留→文档去重

`deduplicate_documents`　按字段组合精确去重，保留首条、末条或最长正文，顺序会影响幸存者。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘去重后语料’ `deduped_corpus · CorpusTable`
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　去重字段 `"title,year"`，保留策略 `"keep_first"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为去重后语料 · 240 条，计时范围 `node`。

**组织 · [F05](findings.md#f05)**　同题不同来源需解释被删对象。输出保留集、冲突组和旧→新 ID 对照，可另接语义候选和人工裁决。

实现见 [corpus.rs](../../crates/textflow-compute/src/corpus.rs)。

<a id="n11"></a>

### N11　词表输入　·　合为节点预设→词表引用

`dictionary_input`　固定项目词表 ID，控制词典、短语、正则和替换类总开关，规则从数据库装配。

- 输入　无
- 输出　‘词表’ `dictionary_set · DictionarySet`
- 上游　无
- 下游　套用词表、叠加临时词表规则、选择词表分表
- 参数及新建默认　资源来源 `"project_dictionary"`，资源 ID `"project:dictionary_set"`，使用自定义词典 `true`，使用短语词典 `true`，启用 Regex 规则 `true`，启用标准词 `true`，启用同义词 `true`，启用近义词 `true`，启用停用词 `true`，启用排除词 `true`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为词表 · 68763 条，计时范围 `input`。

**规则 · [F04](findings.md#f04)**　全局共享妨碍两套词典对照。将选择、覆盖合为引用面板的可展开步骤，保存有序规则版本，派生配方可单独输出。

实现见 [native/pipeline/plan/dictionary.rs](../../crates/textflow-core/src/native/pipeline/plan/dictionary.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n12"></a>

### N12　文档聚类　·　拆→文档表示、球面聚类、投影和组摘要

`document_clustering`　词项构矩阵，支持 TF-IDF、二值、平方根权重，迭代求中心、代表词，组号和二维坐标同表。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘文档聚类表’ `document_cluster_table · DocumentClusterTable` [clustering_result]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　聚类评估、条件路由、机构主题分析、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　文档聚类数 `4`，文档向量权重 `"tfidf"`，最大迭代轮数 `30`，每组标签词数 `3`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为文档聚类表 · 180 条，计时范围 `vectors`。

**表示 · [F10](findings.md#f10)**　换投影不能独立完成，空行无标签。用快捷组合保留一步体验，输出成员、中心、排除和坐标四种对象。

实现见 [features.rs](../../crates/textflow-compute/src/features.rs) · [features/spherical.rs](../../crates/textflow-compute/src/features/spherical.rs)。

<a id="n13"></a>

### N13　特征词筛选　·　保留→特征选择

`feature_term_selection`　按 TF-IDF、覆盖或均值排序，保留排名和入选标记，供词聚类或聚焦。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘特征词表’ `feature_term_table · FeatureTermTable` [selected_feature_terms]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、聚焦词项、连接结果表、关键词聚类、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　特征词规模 `"1000"`，特征词排序 `"tfidf"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为特征词表 · 398 条，计时范围 `vectors`。

**表示 · [F10](findings.md#f10)**　选择标记与已物理截断不同。显式输出词集合及全评分表，支持复用同一词表构矩阵。

实现见 [features.rs](../../crates/textflow-compute/src/features.rs) · [features/groups.rs](../../crates/textflow-compute/src/features/groups.rs)。

<a id="n14"></a>

### N14　按元数据筛选　·　合入→筛选的文档模式

`filter_by_metadata`　字段、操作符、候选值或结构化条件，读取项目元数据后筛文档。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘筛选后语料’ `filtered_corpus · CorpusTable`
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　筛选字段 `"institution"`，运算符 `"in"`，筛选值 `""`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。

**组织 · [F08](findings.md#f08)**　与输入范围和分流重复。共用谓词编辑器和缺失规则，保留独立图位置供两段抽样间过滤。

实现见 [corpus.rs](../../crates/textflow-compute/src/corpus.rs) · [graph/commands/fields.rs](../../apps/native/src/graph/commands/fields.rs)。

<a id="n15"></a>

### N15　过滤词项　·　保留→词项过滤

`filter_terms`　长度、数字、重要单字、词性、总频和篇频，汇总统计后按原因剔除，全局门槛依赖本分支集合。

- 输入　‘Token 输入’ `token_corpus_in · TokenCorpus`
- 输出　‘分析词项’ `filtered_token_corpus · FilteredTokenCorpus`
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、词项文档分析、词项年份分析、主题建模
- 参数及新建默认　最小词频 `1`，最少出现文档数 `1`，最小词长 `2`，最大词长 `0`，过滤纯数字 `false`，按词性过滤 `false`，保留关键单字词 `true`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为分析词项 · 180 条，计时范围 `preparation`。

**文本 · [F05](findings.md#f05)**　无法从少量删除样例推断全量。给拒绝原因直方图与按篇复算，允许在高级参数中指定保留和排除词性，记录词典版本。

实现见 [prepare/filter.rs](../../crates/textflow-compute/src/prepare/filter.rs) · [incremental.rs](../../crates/textflow-compute/src/incremental.rs)。

<a id="n16"></a>

### N16　聚焦词项　·　扩展→词集合筛选

`focus_terms`　词项流加特征词或关键词，限定字段、项目级、已入选、个数，空集默认放行。仅供计数和组间分析。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`、‘候选词表’ `term_table_in · AnyTable`
- 输出　‘聚焦后词项’ `focused_token_corpus · FilteredTokenCorpus`、‘聚焦摘要’ `focus_term_summary · AnyTable` [focus_term_summary]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、特征词筛选、按元数据筛选、过滤词项、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、共现分析、词频统计、分组比较、连接结果表、关键性分析、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、词项文档分析、词项年份分析
- 参数及新建默认　词项来源 `"auto"`，词项字段 `"auto"`，最大词项数 `80`，仅保留已选特征词 `true`，仅项目级关键词 `true`，无候选词时 `"pass_through"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为聚焦后词项 · 180 条，聚焦摘要 · 1 条，计时范围 `node`。

**文本 · [F06](findings.md#f06)**　AnyTable 外观宽于真实约束。改用 TermSet，允许频次、外部清单和自定义选择，空集新建默认确认。

实现见 [focus.rs](../../crates/textflow-compute/src/focus.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs) · [workflow/connections.rs](../../crates/textflow-core/src/workflow/connections.rs)。

<a id="n17"></a>

### N17　词频统计　·　保留→频次统计

`frequency_statistics`　汇总 tf、df、占比、覆盖、篇均和年份。输出门槛改行，top_n 是默认显示数。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘词频表’ `frequency_table · FrequencyTable` [frequency_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　Top N `200`，最低总词频 `1`，最少覆盖文档数 `1`，排序依据 `"total"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为词频表 · 398 条，计时范围 `statistics`。

**统计 · [F09](findings.md#f09)**　易把预览数量当输出数量。并列展示输入词次、达标词数、可见词数，将 Top N 物理截取交给排序步骤。

实现见 [projection.rs](../../crates/textflow-compute/src/projection.rs) · [tuning.rs](../../crates/textflow-compute/src/tuning.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n18"></a>

### N18　网络指标　·　保留→网络指标

`graph_metrics`　PageRank、介数和接近中心性，路径可无权、原权或倒数权。

- 输入　‘节点表输入’ `graph_node_table_in · GraphNodeTable`、‘边表输入’ `graph_edge_table_in · GraphEdgeTable`
- 输出　‘网络指标表’ `graph_metric_table · GraphMetricTable` [graph_metric_table]
- 上游　构建网络
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、技术指标
- 参数及新建默认　PageRank 阻尼系数 `0.85`，PageRank 最大迭代轮数 `200`，路径距离 `"raw"`，介数只计算边数 `false`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为网络指标表 · 17 条，计时范围 `node`。

**网络 · [F11](findings.md#f11)**　共现强度当距离可能反转含义。加逐项指标选择和权重提示，未请求的最短路不计算。

实现见 [network/metrics.rs](../../crates/textflow-compute/src/network/metrics.rs)。

<a id="n19"></a>

### N19　分组　·　重定位→画布分组

`group`　图形标记，记录标题和布局，不在执行计划内。

- 输入　无
- 输出　无
- 上游　无
- 下游　无
- 参数及新建默认　分组标题 `"分组"`
- 执行与检查　仅编辑，不生成运行记录或数据端口。

**编排 · [F13](findings.md#f13)**　视觉框不保证封闭边界。提供折叠与升格子流程前的跨边检查，移动不影响计算。

实现见 [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs) · [graph.rs](../../apps/native/src/graph.rs)。

<a id="n20"></a>

### N20　分组比较　·　保留→组间比较

`group_compare`　按基线及多个比较组计算频率、每万差和比率，按词次或篇计，支持平滑。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘分组比较表’ `group_metric_table · AnyTable` [group_compare_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　分组字段 `"institution"`，基准分组 `""`，对比分组 `""`，最小词频 `1`，计数单位 `"token"`，最少覆盖篇数 `1`，平滑比值 `"none"`，每万差值下限 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**统计 · [F09](findings.md#f09)**　没有直接接收任意统计表的入口。与关键性共享建组、分母和计数产物，显式缺失组及样本量。

实现见 [contrast.rs](../../crates/textflow-compute/src/contrast.rs)。

<a id="n21"></a>

### N21　机构关键词分析　·　合并→机构交叉汇总的词模式

`institution_keyword_analysis`　按关键词文档归属、别名、分隔和全额或分数计数，支持逐年与门槛。

- 输入　‘关键词输入’ `keyword_table_in · KeywordTable`
- 输出　‘机构关键词表’ `institution_keyword_table · InstitutionKeywordTable` [institution_keyword_cooccurrence]
- 上游　关键词提取
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　按年份分别统计 `true`，最少关联篇数 `1`，一篇含多家机构时 `"whole"`，机构分隔符 `";，|、"`，机构别名 `""`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为机构关键词表 · 901 条，计时范围 `vectors`。

**统计 · [F03](findings.md#f03)**　与机构主题重复机构解析。引用同一机构成员表，保留多机构分母与去重规则，项目关键词缺文档键应拒接。

实现见 [institutions.rs](../../crates/textflow-compute/src/institutions.rs) · [tuning.rs](../../crates/textflow-compute/src/tuning.rs)。

<a id="n22"></a>

### N22　机构主题分析　·　拆→主题拟合或已有成员，再机构交叉汇总

`institution_topic_analysis`　接文档聚类时直接汇总。接词聚类只取词集合，内部重新拟合 NMF 或 LDA，默认训练设置独立，早期词项端口另处理。

- 输入　‘关键词聚类 · 主题建模’ `keyword_cluster_table_in · KeywordClusterTable`、‘文档聚类 · 直接汇总’ `document_cluster_table_in · DocumentClusterTable`
- 输出　‘机构主题表’ `institution_topic_table · InstitutionTopicTable` [institution_topic_cooccurrence]
- 上游　文档聚类、关键词聚类
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　主题数量 `4`，建模方法 `"nmf"`，按年份分别统计 `true`，最少关联篇数 `1`，一篇含多家机构时 `"whole"`，机构分隔符 `";，|、"`，机构别名 `""`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为机构主题表 · 121 条，计时范围 `node`。

**统计 · [F03](findings.md#f03)**　词组数不等于主题数。显示内部训练并允许复用主题成员表，旧路径按原训练参数展开，禁止直接把词簇号改叫主题。

实现见 [features/topics.rs](../../crates/textflow-compute/src/features/topics.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs) · [graph/commands.rs](../../apps/native/src/graph/commands.rs)。

<a id="n23"></a>

### N23　连接结果表　·　扩展→键连接

`join_results`　按一组同名键内、左、右、全外连接。端口缺失可按配置读表名，重键可能扩行。

- 输入　‘左表’ `left_table_in · AnyTable`、‘右表’ `right_table_in · AnyTable`
- 输出　‘连接结果表’ `joined_table · AnyTable` [joined_table]
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　左侧结果键 `"frequency_table"`，右侧结果键 `"keyness_table"`，连接键 `"term"`，连接方式 `"inner"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**表格 · [F01](findings.md#f01)**　右表无线也可能有输出。新图必须接齐，预报基数、空值、重名和膨胀，支持异名映射和串接。

实现见 [control.rs](../../crates/textflow-compute/src/control.rs) · [control/join.rs](../../crates/textflow-compute/src/control/join.rs) · [native/pipeline/plan/branches.rs](../../crates/textflow-core/src/native/pipeline/plan/branches.rs)。

<a id="n24"></a>

### N24　关键性分析　·　保留→关键性检验

`keyness_analysis`　基线和单组做显著性与方向比较，含平滑、最小差异和多重比较设置。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘关键性结果表’ `keyness_table · AnyTable` [keyness_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　分组字段 `"institution"`，基准分组 `""`，目标分组 `""`，最小词频 `2`，计数单位 `"token"`，最少覆盖篇数 `1`，平滑比值 `"none"`，每万差值下限 `0`，多重检验校正 `"bh"`，显著性水平 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**统计 · [F09](findings.md#f09)**　筛词与检验总体易混。显示检验族、校正前后 p 和效应方向，与组间比较共享计数但各自产生推断结果。

实现见 [contrast/keyness.rs](../../crates/textflow-compute/src/contrast/keyness.rs) · [contrast.rs](../../crates/textflow-compute/src/contrast.rs)。

<a id="n25"></a>

### N25　关键词聚类　·　改名→词项聚类

`keyword_clustering`　现代端口收特征词，构造跨文档向量做球面聚类，输出词、簇和组名。早期版本可收关键词。

- 输入　‘特征词输入’ `feature_term_table_in · FeatureTermTable`
- 输出　‘关键词聚类表’ `keyword_cluster_table · KeywordClusterTable` [keyword_cluster_result]
- 上游　特征词筛选
- 下游　条件路由、机构主题分析、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　关键词聚类数 `4`，词项向量权重 `"tfidf"`，最大迭代轮数 `30`，每组标签词数 `3`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为关键词聚类表 · 100 条，计时范围 `vectors`。

**表示 · [F03](findings.md#f03)**　名称容易引导用户接关键词提取。提取结果先映射词集合或词篇矩阵，缺词提示丢失率，保留旧端口专用适配。

实现见 [features/groups.rs](../../crates/textflow-compute/src/features/groups.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs) · [workflow/connections.rs](../../crates/textflow-core/src/workflow/connections.rs)。

<a id="n26"></a>

### N26　关键词提取　·　拆→逐篇提取、项目汇总及全库术语

`keyword_extraction`　TF-IDF、YAKE、RAKE、四种图排序、C/NC-Value 等共用表。项目与逐篇用 scope 区分，全库术语独立评分。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘关键词表’ `keyword_table · KeywordTable` [keyword_result]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、聚焦词项、机构关键词分析、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　提取算法 `"engine"`，每文档关键词数 `10`，项目关键词数 `100`，候选词最短字符数 `1`，跨文档汇总 `"coverage"`，项目词最少覆盖篇数 `1`，使用文档标题 `true`，使用导入的关键词字段 `true`，YAKE 短语最多词数 `3`，词图窗口大小 `0`，图排序阻尼系数 `0.85`，图排序最多迭代轮数 `100`，短语内部最少重复次数 `2`，NC-Value 上下文权重 `0.2`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为关键词表 · 1035 条，计时范围 `vectors`。

**统计 · [F09](findings.md#f09)**　直接按行汇总会双计。分出文档、项目两口，保留全库评分来源，不将所有算法拆成单节点，元数据关键词参与需醒目标记。

实现见 [features/keywords.rs](../../crates/textflow-compute/src/features/keywords.rs) · [features/yake.rs](../../crates/textflow-compute/src/features/yake.rs) · [features/rankers.rs](../../crates/textflow-compute/src/features/rankers.rs) · [features/rankers/terms/cvalue.rs](../../crates/textflow-compute/src/features/rankers/terms/cvalue.rs)。

<a id="n27"></a>

### N27　链接预测　·　保留→潜在连接

`link_prediction`　对未连边按共同邻居与 Jaccard、Dice、重叠率排序，控制最少共同邻居与前 N。

- 输入　‘节点表输入’ `graph_node_table_in · GraphNodeTable`、‘边表输入’ `graph_edge_table_in · GraphEdgeTable`
- 输出　‘链接预测表’ `link_prediction_table · LinkPredictionTable` [link_prediction_table]
- 上游　构建网络
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　Top N 预测 `200`，预测分值 `"jaccard"`，最少共同邻居数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为链接预测表 · 80 条，计时范围 `node`。

**网络 · [F11](findings.md#f11)**　易被当成已观察边。输出候选关系和共同邻居证据，合图必须显式选择。

实现见 [network/links.rs](../../crates/textflow-compute/src/network/links.rs)。

<a id="n28"></a>

### N28　主路径分析　·　拆→骨干森林、定向路径

`main_path_analysis`　当前来源是共现，按词对方向求加权路径，遇环用 PageRank 处理，另一选项为最大生成森林。

- 输入　‘节点表输入’ `graph_node_table_in · GraphNodeTable`、‘边表输入’ `graph_edge_table_in · GraphEdgeTable`
- 输出　‘主路径表’ `main_path_table · MainPathTable` [main_path_table]
- 上游　构建网络
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　主路径模式 `"directed_citation_or_weighted_backbone"`，最多输出记录数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为主路径表 · 5 条，计时范围 `node`。

**网络 · [F11](findings.md#f11)**　词对顺序无引用含义。新共现图只推荐无向骨干，真正有向路径须显式方向及环策略，旧版展示实际方法。

实现见 [network/paths.rs](../../crates/textflow-compute/src/network/paths.rs) · [network.rs](../../crates/textflow-compute/src/network.rs)。

<a id="n29"></a>

### N29　人工复核门禁　·　保留→复核门禁

`manual_review_gate`　用项目任务 ID、状态和缺失策略分批准与阻断表，运行前绑定状态。

- 输入　‘待复核表格’ `payload_in · AnyTable`
- 输出　‘已放行表格’ `approved_payload · AnyTable`、‘待复核表格’ `blocked_payload · AnyTable`、‘复核门禁摘要’ `review_gate_summary · AnyTable` [review_gate_summary]
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　复核任务 `""`，放行状态 `"resolved"`，找不到任务时 `"block"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**编排 · [F12](findings.md#f12)**　复制项目或换数据时 ID 易失效。绑定任务版本和对象范围，区分缺失与拒绝，冻结复核时点。

实现见 [native/pipeline/plan/branches.rs](../../crates/textflow-core/src/native/pipeline/plan/branches.rs) · [control.rs](../../crates/textflow-compute/src/control.rs) · [native/reviews.rs](../../crates/textflow-core/src/native/reviews.rs)。

<a id="n30"></a>

### N30　合并语料　·　扩展→集合合并

`merge_corpora`　汇合语料分支，策略决定重复处理，仍在同一项目输入范围。

- 输入　‘输入语料’ `corpus_in · CorpusTable`＊
- 输出　‘合并后语料’ `corpus · CorpusTable`
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　合并策略 `"append"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。

**组织 · [F07](findings.md#f07)**　不能当作跨外部库导入。要求来源命名空间、列映射与重号报告，合并和内容去重分开。

实现见 [corpus/branches.rs](../../crates/textflow-compute/src/corpus/branches.rs) · [native/pipeline/plan/branches.rs](../../crates/textflow-core/src/native/pipeline/plan/branches.rs)。

<a id="n31"></a>

### N31　元数据标准化　·　保留→元数据规范

`normalize_metadata`　机构、国家、类别别名和分隔、首机构与年份提取，另产元数据审计。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘标准化后语料’ `normalized_corpus · CorpusTable`、‘元数据审计表’ `metadata_audit_table · MetadataAuditTable` [metadata_audit_table]
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、连接结果表、关键性分析、关键词提取、人工复核门禁、合并语料、元数据标准化、统一写法、结果门禁、语料抽样、保存 CSV、保存 HTML 报告、保存 XLSX、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　机构别名映射 `""`，国家别名映射 `""`，类别别名映射 `""`，分隔符 `";，|"`，仅保留首个机构 `true`，年份来源字段 `"year"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为标准化后语料 · 240 条，元数据审计表 · 0 条，计时范围 `node`。

**组织 · [F04](findings.md#f04)**　机构统计又有一套别名。抽出可复用的映射版本，保留多值和原值，首项投影标明有损。

实现见 [corpus.rs](../../crates/textflow-compute/src/corpus.rs) · [institutions.rs](../../crates/textflow-compute/src/institutions.rs)。

<a id="n32"></a>

### N32　统一写法　·　保留并可展开→规范化与正则替换

`normalize_text`　繁简转换、数字和时间顺序、项目正则与首命中策略，另有审计。

- 输入　‘清洗后语料’ `corpus_in · CleanCorpus`
- 输出　‘标准化语料’ `normalized_corpus · NormalizedCorpus`、‘标准化审计’ `audit_table · AuditTable` [audit_table]
- 上游　基础清洗、条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、条件路由、共现分析、文档聚类、特征词筛选、过滤词项、聚焦词项、词频统计、分组比较、连接结果表、关键性分析、关键词提取、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　繁转简 `false`，数字归一 `false`，时间表达归一 `false`，数字与时间处理顺序 `"numbers_first"`，应用 Regex 规则 `true`，Regex 优先策略 `"rule_order"`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为标准化语料 · 180 条，标准化审计 · 540 条，计时范围 `preparation`。

**文本 · [F04](findings.md#f04)**　顺序影响日期且规则来自项目。允许单独复用正则配方、显示执行顺序和前后区间。

实现见 [prepare.rs](../../crates/textflow-compute/src/prepare.rs) · [prepare/program.rs](../../crates/textflow-compute/src/prepare/program.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n33"></a>

### N33　注释　·　重定位→画布注释

`note`　保存注释文本，编译跳过。

- 输入　无
- 输出　无
- 上游　无
- 下游　无
- 参数及新建默认　注释内容 `"备注"`
- 执行与检查　仅编辑，不生成运行记录或数据端口。

**编排 · [F13](findings.md#f13)**　可记录研究动机却不能解释实际计算。支持绑定节点和版本，注释进入档案但移出计算键。

实现见 [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs) · [graph.rs](../../apps/native/src/graph.rs)。

<a id="n34"></a>

### N34　叠加临时词表规则　·　合入可展开配方→临时覆盖

`overlay_dictionary_rules`　结构化行或竖线文本按类型、原词、替换和启用装配，项目原词表不变。

- 输入　‘词表输入’ `dictionary_set_in · DictionarySet`
- 输出　‘叠加后词表’ `dictionary_set · DictionarySet`
- 上游　词表输入、叠加临时词表规则、选择词表分表
- 下游　套用词表、叠加临时词表规则、选择词表分表
- 参数及新建默认　临时规则 `""`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。

**规则 · [F04](findings.md#f04)**　独立改一词要多接线。常用覆盖内联，保留命名覆盖层用于实验，冲突和顺序可见。

实现见 [native/pipeline/plan/dictionary.rs](../../crates/textflow-core/src/native/pipeline/plan/dictionary.rs)。

<a id="n35"></a>

### N35　结果门禁　·　保留→指标门禁

`result_gate`　按指标表的指标名或字段和阈值分流载荷，兼容总体宽表与长表。

- 输入　‘指标表’ `metric_table_in · AnyTable`、‘待放行表格’ `payload_in · AnyTable`
- 输出　‘放行表格’ `passed_table · AnyTable`、‘拦截表格’ `blocked_table · AnyTable`、‘门禁摘要’ `gate_summary · AnyTable` [result_gate_summary]
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　指标产物 `"cluster_evaluation_table"`，指标名 `"silhouette_score"`，指标名字段 `"metric"`，指标值字段 `"value"`，判断条件 `"gte"`，阈值 `0.5`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**编排 · [F01](findings.md#f01)**　表名回退可能隐式依赖，组级指标不能替代全局。输入必连，指定唯一指标行与空值策略，记录实际比较值。

实现见 [control.rs](../../crates/textflow-compute/src/control.rs) · [native/pipeline/plan/branches.rs](../../crates/textflow-core/src/native/pipeline/plan/branches.rs)。

<a id="n36"></a>

### N36　语料抽样　·　保留→抽样

`sample_corpus`　定量或按比例随机、头尾或系统抽样，记录种子，使用选中顺序。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘抽样后语料’ `sampled_corpus · CorpusTable`
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　套用词表、时间分桶、基础清洗、条件路由、共现分析、文档去重、文档聚类、特征词筛选、按元数据筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、合并语料、元数据标准化、统一写法、语料抽样、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、语料切分、词项文档分析、词项年份分析、切词、主题建模
- 参数及新建默认　抽样方式 `"random"`，样本数量 `200`，抽样比例 `null`，随机种子 `42`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为抽样后语料 · 180 条，计时范围 `node`。

**组织 · [F08](findings.md#f08)**　小机构容易消失。加分层与分组键、抽样索引输出，对照时共享同一索引。

实现见 [corpus/sampling.rs](../../crates/textflow-compute/src/corpus/sampling.rs)。

<a id="n37"></a>

### N37　保存 CSV　·　保留→表文件的 CSV 预设

`save_csv`　每表写文件，前缀、分隔、BOM 与启用开关，支持多表。

- 输入　‘表格输入’ `table_in · AnyTable`＊
- 输出　‘导出产物’ `artifact · ExportArtifact`
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　无
- 参数及新建默认　文件名前缀 `"tables"`，启用 CSV 导出 `true`，字段分隔符 `"comma"`，写入 UTF-8 BOM `true`
- 执行与检查　整图写出文件，检查清单和已有文件，历史可严格复制。 论文基线实录为导出产物 · 21 条，计时范围 `node`。

**输出 · [F02](findings.md#f02)**　用户可能将自动伴随表打包。写前列精确表清单、行数和来源，分隔只影响写出。

实现见 [native/pipeline/outputs.rs](../../crates/textflow-core/src/native/pipeline/outputs.rs) · [native/pipeline/outputs/options.rs](../../crates/textflow-core/src/native/pipeline/outputs/options.rs) · [report.rs](../../crates/textflow-files/src/report.rs)。

<a id="n38"></a>

### N38　保存 HTML 报告　·　拆→报告编排与 HTML 写出

`save_html_report`　组合摘要、预览行、审计选项和自动 SVG，图依据整表，默认预览 12 行。

- 输入　‘报告输入’ `report_in · AnyAnalysisResult`＊
- 输出　‘导出产物’ `artifact · ExportArtifact`
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　无
- 参数及新建默认　文件名前缀 `"report"`，启用 HTML 报告 `true`，附带审计摘要 `true`，报告标题 `""`，每表展示行数 `12`，嵌入图表 `true`
- 执行与检查　整图写出文件，检查清单和已有文件，历史可严格复制。 论文基线实录为导出产物 · 1 条，计时范围 `node`。

**输出 · [F14](findings.md#f14)**　预览不决定统计范围，同名图可能与 PNG 不同。消费指定的视图集合，预检逐表披露范围。

实现见 [report.rs](../../crates/textflow-files/src/report.rs) · [charts.rs](../../crates/textflow-files/src/charts.rs) · [native/pipeline/outputs.rs](../../crates/textflow-core/src/native/pipeline/outputs.rs)。

<a id="n39"></a>

### N39　保存 PNG　·　拆→独立图形规格与图片写出

`save_png`　按结果键分派，DPI、排行、词云上限与命名在同一节点。可接多表也可重复。

- 输入　‘图像输入’ `render_in · AnyRenderable`＊
- 输出　‘导出产物’ `artifact · ExportArtifact`
- 上游　共现分析、文档聚类、词频统计、机构主题分析、关键词聚类、关键词提取、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、技术分类、主题建模
- 下游　无
- 参数及新建默认　文件名前缀 `"charts"`，启用 PNG 导出 `true`，PNG 分辨率（DPI） `320`，排行榜条目上限 `10`，词云候选词上限 `52`
- 执行与检查　整图写出文件，检查清单和已有文件，历史可严格复制。 论文基线实录为导出产物 · 5 条，计时范围 `node`。

**输出 · [F14](findings.md#f14)**　不能将任意词和数值列画成云。旧预设保持原样，新写出只管格式、尺寸和文件。

实现见 [charts.rs](../../crates/textflow-files/src/charts.rs) · [charts/keywords.rs](../../crates/textflow-files/src/charts/keywords.rs) · [native/pipeline/outputs.rs](../../crates/textflow-core/src/native/pipeline/outputs.rs)。

<a id="n40"></a>

### N40　保存 XLSX　·　保留→表文件的工作簿预设

`save_xlsx`　表写入工作簿，冻结行列和筛选仅设置阅读方式。

- 输入　‘表格输入’ `table_in · AnyTable`＊
- 输出　‘导出产物’ `artifact · ExportArtifact`
- 上游　套用词表、时间分桶、构建网络、聚类评估、社区发现、条件路由、共现分析、文档聚类、特征词筛选、聚焦词项、词频统计、网络指标、分组比较、机构关键词分析、机构主题分析、连接结果表、关键性分析、关键词聚类、关键词提取、链接预测、主路径分析、人工复核门禁、元数据标准化、统一写法、结果门禁、语义聚类、语义去重、文本向量、语义关键词、语义近邻网络、命名实体识别、语义地图、相关性重排、研究趋势与关联、语义检索、情感分析、立场识别、语义主题、零样本分类、相似度计算、语料切分、技术分类、技术指标、词项文档分析、词项年份分析、主题建模
- 下游　无
- 参数及新建默认　文件名前缀 `"tables"`，启用 Excel 导出 `true`，冻结窗格 `"header_and_first"`，启用表头筛选 `true`
- 执行与检查　整图写出文件，检查清单和已有文件，历史可严格复制。 论文基线实录为导出产物 · 1 条，计时范围 `node`。

**输出 · [F02](findings.md#f02)**　筛选按钮不删行。导出前展示实际行数、工作表名冲突与超限，通用清单和 CSV 共享。

实现见 [report.rs](../../crates/textflow-files/src/report.rs) · [native/pipeline/outputs/options.rs](../../crates/textflow-core/src/native/pipeline/outputs/options.rs)。

<a id="n41"></a>

### N41　选择词表分表　·　合入可展开配方→分表选择

`select_dictionary_tables`　按已选 ID 集读取规则，兼容文本与数组，影响词典总量。

- 输入　‘词表输入’ `dictionary_set_in · DictionarySet`
- 输出　‘已筛选词表’ `dictionary_set · DictionarySet`
- 上游　词表输入、叠加临时词表规则、选择词表分表
- 下游　套用词表、叠加临时词表规则、选择词表分表
- 参数及新建默认　启用分表 ID / 类型 `""`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。

**规则 · [F04](findings.md#f04)**　多个分支不能各自选表。允许冻结分表版本和顺序，换库缺表禁止悄悄回到全选。

实现见 [native/pipeline/plan/dictionary.rs](../../crates/textflow-core/src/native/pipeline/plan/dictionary.rs) · [quick.rs](../../crates/textflow-core/src/quick.rs)。

<a id="n42"></a>

### N42　相似度计算　·　拆→相似度与近邻截取

`similarity_analysis`　词项相似支持余弦、Jaccard、Dice，另有自身特征数、最低分与 Top K。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘相似度表’ `similarity_table · AnyTable` [similarity_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　相似度算法 `"cosine"`，最小相似度 `0.2`，最多文档对 `200`，特征词数量 `"1000"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为相似度表 · 200 条，计时范围 `vectors`。

**表示 · [F10](findings.md#f10)**　特征选择分支不会自动控制此节点。允许接矩阵或集合，注明截断是全局还是逐行，提供保留率与去重对称性。

实现见 [features.rs](../../crates/textflow-compute/src/features.rs) · [similarity.rs](../../crates/textflow-kernels/src/similarity.rs) · [native/pipeline/plan.rs](../../crates/textflow-core/src/native/pipeline/plan.rs)。

<a id="n43"></a>

### N43　语料切分　·　扩展→划分及分区选择

`split_corpus`　按比例、顺序、时间生成文档分区表，种子仅用于随机划分。

- 输入　‘语料输入’ `corpus_in · CorpusTable`
- 输出　‘切分分配表’ `split_assignment_table · AnyTable` [split_assignments]
- 上游　条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、语料抽样
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　切分方式 `"ratio"`，切分定义 `"train:0.7\ntest:0.3"`，随机种子 `42`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**组织 · [F08](findings.md#f08)**　只给分配行，不能直接按区复用语料。保留分配表，增加按分区提取集合，支持按论文家族防交叉泄漏。

实现见 [corpus/partitions.rs](../../crates/textflow-compute/src/corpus/partitions.rs)。

<a id="n44"></a>

### N44　技术分类　·　保留→指标规则分类

`technology_classification`　消费技术指标，按新颖、增长、颠覆、核心、衰退和成熟阈值判类。

- 输入　‘技术指标表输入’ `technology_indicator_table_in · TechnologyIndicatorTable`
- 输出　‘技术分类表’ `technology_classification_table · TechnologyClassificationTable` [technology_classification_table]
- 上游　技术指标
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　新兴-新颖度阈值 `0.65`，新兴-总量增长倍数阈值 `1.5`，颠覆-颠覆度阈值 `0.65`，核心-成熟度阈值 `0.65`，衰退-总量增长倍数阈值 `0.75`，衰退-成熟度阈值 `0.4`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为技术分类表 · 398 条，计时范围 `node`。

**研究 · [F11](findings.md#f11)**　自定义标准难以比较。记录阈值版本、命中规则和临界距离，规则保持可单独改，禁用时指标仍可用。

实现见 [technology.rs](../../crates/textflow-compute/src/technology.rs)。

<a id="n45"></a>

### N45　技术指标　·　保留→技术指标

`technology_indicators`　按词年表和可选中心性汇总基期、近期与综合得分，空当前年按本机年份，缺图值会用零。

- 输入　‘词项年份表输入’ `term_year_table_in · TermYearTable`、‘网络指标输入’ `graph_metric_table_in · GraphMetricTable`
- 输出　‘技术指标表’ `technology_indicator_table · TechnologyIndicatorTable` [technology_indicator_table]
- 上游　网络指标、词项年份分析
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、技术分类
- 参数及新建默认　当前年份 `null`，近期窗口年数 `3`，对照窗口年数 `5`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为技术指标表 · 398 条，计时范围 `node`。

**研究 · [F11](findings.md#f11)**　跨年复算与缺失解释有风险。冻结有效年份，区分未连接、找不到词、真零，输出公式和分母。

实现见 [native/pipeline/plan/analysis.rs](../../crates/textflow-core/src/native/pipeline/plan/analysis.rs) · [technology.rs](../../crates/textflow-compute/src/technology.rs)。

<a id="n46"></a>

### N46　词项文档分析　·　保留→词篇长表

`term_document_analysis`　每篇计数按最小次数与单篇上限裁切，0 不限制。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘词项文档表’ `term_document_table · TermDocumentTable` [term_document_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX
- 参数及新建默认　篇内最少出现次数 `1`，每篇最多保留词数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为词项文档表 · 1444 条，计时范围 `statistics`。

**统计 · [F10](findings.md#f10)**　单篇 Top N 丢失项不能作原矩阵的零值。标记完整性与分母，允许透视为稀疏矩阵。

实现见 [projection.rs](../../crates/textflow-compute/src/projection.rs) · [tuning.rs](../../crates/textflow-compute/src/tuning.rs)。

<a id="n47"></a>

### N47　词项年份分析　·　保留→词年长表

`term_year_analysis`　按年度统计词次和篇数，每年独立筛选和限量，缺年份影响范围。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘词项年份表’ `term_year_table · TermYearTable` [term_year_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、聚焦词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 XLSX、技术指标
- 参数及新建默认　年内最低词频 `1`，年内最少覆盖篇数 `1`，每年最多保留词数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为词项年份表 · 1091 条，计时范围 `statistics`。

**统计 · [F11](findings.md#f11)**　下游技术指标读已截表。传递时间覆盖和删项计数，趋势图缺年与真零分开。

实现见 [projection.rs](../../crates/textflow-compute/src/projection.rs) · [tuning.rs](../../crates/textflow-compute/src/tuning.rs) · [technology.rs](../../crates/textflow-compute/src/technology.rs)。

<a id="n48"></a>

### N48　切词　·　拆→分词与短语、词形处理、n-gram 派生

`tokenize`　语言、词典或逐字、短语保护、否定、英文拆分及词形、词序、切前长度和 n-gram 共用配置。

- 输入　‘标准化语料’ `corpus_in · NormalizedCorpus`
- 输出　‘Token 语料’ `token_corpus · TokenCorpus`
- 上游　基础清洗、条件路由、语料输入、文档去重、按元数据筛选、合并语料、元数据标准化、统一写法、语料抽样
- 下游　套用词表、共现分析、文档聚类、特征词筛选、过滤词项、聚焦词项、词频统计、分组比较、关键性分析、关键词提取、文本向量、命名实体识别、情感分析、立场识别、零样本分类、相似度计算、词项文档分析、词项年份分析、主题建模
- 参数及新建默认　语言模式 `"mixed"`，中文切分方式 `"default"`，使用自定义词典 `true`，使用短语词典 `true`，保留领域短语 `true`，短语匹配与兼容 `"word"`，保留短评否定搭配 `false`，英文词形还原（规则） `false`，保留原词形和专名 `""`，拆分连字符 `true`，拆分斜杠词 `false`，拆分 CamelCase `true`，保留英文大小写 `false`，保留原始顺序 `true`，切词前最短长度 `1`，生成 n-gram `false`，最小 n-gram `2`，最大 n-gram `2`
- 执行与检查　分支数据或规则，检查样本、计数或摘要，不保证全量中间流落盘。审计表可接表导出，保留词还可从 filtered_documents 检查。 论文基线实录为Token 语料 · 180 条，计时范围 `preparation`。

**文本 · [F04](findings.md#f04)**　图排序依赖原序，多粒度会混合分母。保留一键预设，派生词组另出位置映射和原始序列，老短语匹配兼容。

实现见 [prepare/words.rs](../../crates/textflow-compute/src/prepare/words.rs) · [prepare.rs](../../crates/textflow-compute/src/prepare.rs) · [phrases.rs](../../crates/textflow-kernels/src/phrases.rs) · [graph/commands.rs](../../apps/native/src/graph/commands.rs)。

<a id="n49"></a>

### N49　主题建模　·　拆→主题拟合、质量与命名

`topic_modeling`　稀疏 NMF 或变分 LDA，输出主题词、文档主题和摘要。种子、迭代、质量词数、稳定性及命名规则混在一起。

- 输入　‘分析词项’ `token_corpus_in · FilteredTokenCorpus`
- 输出　‘主题词项表’ `topic_term_table · AnyTable` [topic_term_table]、‘文档主题表’ `document_topic_table · AnyTable` [document_topic_table]、‘主题摘要表’ `topic_summary_table · AnyTable` [topic_summary_table]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　主题算法 `"nmf"`，主题数量 `4`，每主题词项数 `5`，随机种子 `42`，NMF 最大迭代轮数 `240`，LDA 迭代轮数 `20`，评估时每主题最多取词数 `10`，更换种子复算次数 `0`，重命名与锁定主题 `""`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。 论文基线实录为主题词项表 · 24 条，文档主题表 · 180 条，主题摘要表 · 4 条，计时范围 `node`。

**表示 · [F10](findings.md#f10)**　只改标签不应重拟合。保留训练产物，质量、标签和时间对齐独立消费，注明矩阵和全量或截断。

实现见 [features/topics.rs](../../crates/textflow-compute/src/features/topics.rs) · [features/topics/lda.rs](../../crates/textflow-compute/src/features/topics/lda.rs) · [features/topics/quality.rs](../../crates/textflow-compute/src/features/topics/quality.rs)。

<a id="n50"></a>

### N50　文本向量　·　拆→文本单元、编码、向量索引

`semantic_embedding`　原文、题文、词项模式与文档或分窗，编码模型、引擎、批量、导出向量及索引、候选数在一起。

- 输入　‘原文与词项’ `token_corpus_in · SemanticInput`
- 输出　‘文本向量’ `semantic_embedding · SemanticVectors` [semantic_embedding]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX、语义聚类、语义去重、语义关键词、语义近邻网络、语义地图、研究趋势与关联、语义检索、语义主题
- 参数及新建默认　向量模型 `"bge-small-zh-v1.5"`，文本来源 `"original"`，计算单位 `"document"`，长文分段字数 `320`，在结果中保留向量 `true`，近邻索引 `"auto"`，近邻与检索数量 `10`，推理批次大小 `16`，推理引擎 `"rten"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F15](findings.md#f15)**　只改索引不应重新编码。向量携带模型、分窗、归一化和单位，索引可复用，未持久化数值时不得承诺可离线重用。

实现见 [native/pipeline/plan/semantics.rs](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs) · [embeddings.rs](../../crates/textflow-language/src/embeddings.rs) · [index.rs](../../crates/textflow-semantic/src/index.rs)。

<a id="n51"></a>

### N51　语义近邻网络　·　保留→近邻

`semantic_neighbors`　基于向量取相似邻居，阈值和本节点数量，0 继承候选数。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义近邻网络’ `semantic_neighbors · SemanticTable` [semantic_neighbors]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　最低相似度 `0.5`，每个单元的近邻上限 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F15](findings.md#f15)**　改母节点候选数影响下游。显示有效 k、近似策略、方向和互近邻规则，输出可接建图的边。

实现见 [index.rs](../../crates/textflow-semantic/src/index.rs) · [native/pipeline/plan/semantics.rs](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs)。

<a id="n52"></a>

### N52　语义去重　·　改名→疑似重复对

`semantic_duplicates`　基于向量近邻按阈值和上限给出重复候选，不执行语料删除。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义去重’ `semantic_duplicates · SemanticTable` [semantic_duplicates]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　重复阈值 `0.94`，每个单元的查重候选上限 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F12](findings.md#f12)**　不能直接当去重后语料。接复核和去重决策，保留反例和来源，多段相似不可自动丢整篇。

实现见 [index.rs](../../crates/textflow-semantic/src/index.rs) · [lib.rs](../../crates/textflow-semantic/src/lib.rs)。

<a id="n53"></a>

### N53　语义检索　·　保留→检索，可展开稀疏召回和融合

`semantic_search`　查询、余弦、可选 BM25 及加权 RRF，最低相似度和返回数，词项无命中可回退。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义检索’ `semantic_search · SemanticSearch` [semantic_search]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX、相关性重排
- 参数及新建默认　检索内容 `""`，融合 BM25 词项排序 `true`，检索最低余弦相似度 `-1.0`，检索结果上限 `0`，BM25 词频系数 k1 `1.2`，BM25 长度系数 b `0.75`，排名融合常数 RRF `60`，语义排名权重 `1.0`，BM25 排名权重 `1.0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F15](findings.md#f15)**　分值刻度不同。输出每路排名、融合式和回退原因，可复用同一查询集给多模型。

实现见 [rank.rs](../../crates/textflow-semantic/src/rank.rs) · [native/pipeline/plan/semantics.rs](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs)。

<a id="n54"></a>

### N54　相关性重排　·　保留→重排

`semantic_rerank`　对语义检索命中做交叉编码，限制重排数量，保留模型原分。

- 输入　‘检索候选’ `search_in · SemanticSearch`
- 输出　‘相关性重排’ `semantic_rerank · SemanticTable` [semantic_rerank]
- 上游　语义检索
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　重排后保留数量 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F15](findings.md#f15)**　只能接语义检索来源。改接有查询、文档或片段及候选排名的表，外部候选同样可用，缺原文需报错。

实现见 [runtime.rs](../../crates/textflow-language/src/runtime.rs) · [native/pipeline/plan/semantics.rs](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs)。

<a id="n55"></a>

### N55　语义聚类　·　合到→球面聚类的稠密实现

`semantic_clusters`　归一化稠密方向、最远点初始化、迭代和代表对象，默认上限 48。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义聚类’ `semantic_clusters · SemanticTable` [semantic_clusters]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　聚类数量 `5`，聚类最大迭代次数 `48`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**表示 · [F10](findings.md#f10)**　词袋和语义结果难共用评估。保持两种内核可追溯，共用标签、中心、对象 ID 和稳定性契约。

实现见 [cluster.rs](../../crates/textflow-semantic/src/cluster.rs)。

<a id="n56"></a>

### N56　语义地图　·　扩展→降维投影

`semantic_projection`　PCA 或 UMAP，维度展示为二维，0 次数走实现策略，UMAP 邻居、负采样、种子内置。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义地图’ `semantic_projection · SemanticTable` [semantic_projection]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　降维方法 `"umap"`，降维迭代次数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**表示 · [F15](findings.md#f15)**　只接特定向量来源。允许同维矩阵和外部向量，输出坐标与投影摘要，颜色另接分组。

实现见 [project.rs](../../crates/textflow-semantic/src/project.rs)。

<a id="n57"></a>

### N57　语义主题　·　保留→密度主题与描述

`semantic_topics`　内部近邻、树与稳定组选择，输出主题成员和代表词，允许未归组，代表词数可继承。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义主题’ `semantic_topics · SemanticTable` [semantic_topics]、‘主题代表词’ `semantic_topic_terms · SemanticTable` [semantic_topic_terms]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　最小主题规模 `3`，每个主题的代表词数 `0`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F10](findings.md#f10)**　未归组不等于数据缺失。显式列出噪声比例和参数来源，成员与传统主题走相同汇总接口，保留密度语义。

实现见 [topics.rs](../../crates/textflow-semantic/src/topics.rs) · [lib.rs](../../crates/textflow-semantic/src/lib.rs)。

<a id="n58"></a>

### N58　语义关键词　·　保留→向量关键词，复用候选接口

`semantic_keywords`　KeyBERT 或 EmbedRank，候选数、每单元数量、可选 MMR 及权衡参数。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘语义关键词’ `semantic_keywords · SemanticTable` [semantic_keywords]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　关键词算法 `"keybert"`，每个单元的关键词数 `5`，每个单元的候选上限 `16`，MMR 去冗余 `false`，MMR 相关性权重 `0.7`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**语义 · [F09](findings.md#f09)**　与逐篇提取的单位不同。显式输出单元、文档、相似度与重排分，按文档汇总后才可跨算法比较。

实现见 [keywords.rs](../../crates/textflow-semantic/src/keywords.rs) · [runtime.rs](../../crates/textflow-language/src/runtime.rs)。

<a id="n59"></a>

### N59　研究趋势与关联　·　拆→历史近邻、跨域关联、群组统计、年度演化

`semantic_research`　一组种类及学科字段、近邻和分组设置生成九表。新颖、论文专利关联、融合、学科及机构、路径、新兴、缺口、漂移共享输入。

- 输入　‘文本向量’ `embedding_in · SemanticVectors`
- 输出　‘历年新颖度’ `research_novelty · SemanticTable` [research_novelty]、‘论文与专利关联’ `research_transfer · SemanticTable` [research_transfer]、‘技术融合线索’ `research_convergence · SemanticTable` [research_convergence]、‘学科语义距离’ `research_disciplines · SemanticTable` [research_disciplines]、‘机构方向相似度’ `research_institutions · SemanticTable` [research_institutions]、‘技术演化路径’ `research_routes · SemanticTable` [research_routes]、‘新兴主题’ `research_emerging · SemanticTable` [research_emerging]、‘覆盖缺口线索’ `research_gaps · SemanticTable` [research_gaps]、‘年度语义漂移’ `research_drift · SemanticTable` [research_drift]
- 上游　文本向量
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　文献类型字段 `"source"`，学科字段 `"discipline"`，保留关联数 `5`，关联最低相似度 `0.6`，前序文档候选上限 `4096`，研究方向分组数 `8`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**研究 · [F15](findings.md#f15)**　仅做机构比较也被绑定到整组假设。四组按需规划，允许复用显式成员与时间轴，逐项给可算条件。

实现见 [research/mod.rs](../../crates/textflow-semantic/src/research/mod.rs) · [research/history.rs](../../crates/textflow-semantic/src/research/history.rs) · [research/trends.rs](../../crates/textflow-semantic/src/research/trends.rs) · [research/portfolios.rs](../../crates/textflow-semantic/src/research/portfolios.rs)。

<a id="n60"></a>

### N60　情感分析　·　保留→情感打分，抽出裁决

`semantic_sentiment`　本机分类，原文等来源、窗口证据、最高分及分差阈值，可能待确认。

- 输入　‘原文与词项’ `token_corpus_in · SemanticInput`
- 输出　‘情感分析’ `semantic_sentiment · SemanticTable` [semantic_sentiment]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　情感最低置信度 `0.0`，模型输入 `"original"`，分窗方式 `"document"`，前两名最低分差 `0.0`，推理引擎 `"inherit"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**判别 · [F12](findings.md#f12)**　改阈值无需改原分。和零样本、立场共用裁决与复核接口，保留模型分布与人工值。

实现见 [classify.rs](../../crates/textflow-language/src/classify.rs) · [config.rs](../../crates/textflow-language/src/config.rs)。

<a id="n61"></a>

### N61　命名实体识别　·　保留→实体提及

`semantic_ner`　按类别和最低置信度筛中文实体，输出实体、位置与分数，计量单位是提及。

- 输入　‘原文与词项’ `token_corpus_in · SemanticInput`
- 输出　‘命名实体识别’ `semantic_ner · SemanticTable` [semantic_ner]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　保留的实体类型 `[]`，实体最低置信度 `0.0`，推理引擎 `"inherit"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**判别 · [F12](findings.md#f12)**　跨文本版本对齐容易出错。绑定文本摘要、偏移坐标系，另做实体合并与篇数统计。

实现见 [runtime.rs](../../crates/textflow-language/src/runtime.rs) · [native/pipeline/plan/semantics.rs](../../crates/textflow-core/src/native/pipeline/plan/semantics.rs)。

<a id="n62"></a>

### N62　零样本分类　·　保留→按候选标签打分

`semantic_zero_shot`　输入标签集，模型得到候选分、首位和分差，阈值决定待确认。

- 输入　‘原文与词项’ `token_corpus_in · SemanticInput`
- 输出　‘零样本分类’ `semantic_zero_shot · SemanticTable` [semantic_zero_shot]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　候选类别 `"科技，教育，经济，环境"`，分类最低置信度 `0.0`，模型输入 `"original"`，分窗方式 `"document"`，前两名最低分差 `0.0`，推理引擎 `"inherit"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**判别 · [F12](findings.md#f12)**　单选首位不能替代开放编码。标签集版本化，显式区分单选、独立多标签和人工编码，不能把归一化首选分误作独立概率。

实现见 [classify.rs](../../crates/textflow-language/src/classify.rs) · [config.rs](../../crates/textflow-language/src/config.rs)。

<a id="n63"></a>

### N63　立场识别　·　保留→相对陈述的立场

`semantic_stance`　绑定一条陈述，按窗口证据判断支持、反对等，应用最低置信度和分差。

- 输入　‘原文与词项’ `token_corpus_in · SemanticInput`
- 输出　‘立场识别’ `semantic_stance · SemanticTable` [semantic_stance]
- 上游　套用词表、基础清洗、条件路由、语料输入、文档去重、按元数据筛选、过滤词项、合并语料、元数据标准化、统一写法、语料抽样、切词
- 下游　条件路由、连接结果表、人工复核门禁、结果门禁、保存 CSV、保存 HTML 报告、保存 PNG、保存 XLSX
- 参数及新建默认　目标观点 `""`，立场最低置信度 `0.0`，模型输入 `"original"`，分窗方式 `"document"`，前两名最低分差 `0.0`，推理引擎 `"inherit"`
- 执行与检查　结果按实际非空表及清单检查，CSV 或 Excel 见下游，图片另受绘图分派限制。

**判别 · [F12](findings.md#f12)**　脱离陈述无法复用标签。输出携带命题 ID 与版本，多命题走有界参数表，按命题复核。

实现见 [classify.rs](../../crates/textflow-language/src/classify.rs) · [config.rs](../../crates/textflow-language/src/config.rs)。
