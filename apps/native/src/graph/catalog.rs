//! Purpose-based labels for the node picker. The live workspace still determines
//! which nodes exist, which ports may connect, and how each node executes.
use crate::Icon;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Group {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: Icon,
    pub summary: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub kind: &'static str,
    pub group: &'static str,
    pub icon: Icon,
    pub title: &'static str,
    pub summary: &'static str,
    pub input: &'static str,
    pub output: &'static str,
    pub aliases: &'static str,
    example: &'static str,
}

impl Entry {
    pub(crate) fn example(&self) -> &'static str {
        self.example
    }

    /// Match all search terms, including mixed queries such as “Excel 冻结”.
    pub(crate) fn matches(&self, query: &str) -> bool {
        let fields = [
            self.title,
            self.summary,
            self.input,
            self.output,
            self.aliases,
            self.example(),
            self.kind,
        ];
        query.split_whitespace().all(|word| {
            fields.iter().any(|s| {
                s.as_bytes()
                    .windows(word.len())
                    .any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
            })
        })
    }
}

/// Unlisted types (including workspace plugins) use their live definitions.
pub(crate) fn entry(kind: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.kind == kind)
}

// A table transform supplies its own identity. The picker adds only the
// icon, purpose, example, short input/output descriptions and search terms.
macro_rules! catalog {
    (@entry $id:literal, ($step:ident, $icon:ident, $summary:literal, $example:literal,
        $input:literal, $output:literal, $aliases:literal)) => {{
        let spec = textflow_core::views::TableTransform::$step.spec();
        catalog!(@entry $id, (spec.kind, $icon, spec.title, $summary, $example, $input, $output, $aliases))
    }};
    (@entry $id:literal, ($kind:expr, $icon:ident, $title:expr, $summary:literal,
        $example:literal, $input:literal, $output:literal, $aliases:literal)) => {
        Entry {
            kind: $kind, group: $id, icon: Icon::$icon, title: $title,
            summary: $summary, example: $example, input: $input, output: $output, aliases: $aliases,
        }
    };
    ($(
        ($id:literal, $label:literal, $symbol:ident, $about:literal) {
            $($row:tt,)+
        }
    )+) => {
        pub(crate) const GROUPS: &[Group] = &[
            $(Group { id: $id, label: $label, icon: Icon::$symbol, summary: $about },)+
        ];
        pub(crate) const ENTRIES: &[Entry] = &[
            $($(catalog!(@entry $id, $row),)+)+
        ];
    };
}

catalog! {
    ("corpus", "整理语料", Folders, "筛选文档、去重、抽样或分组") {
        ("corpus_input", FolderInput, "选择项目语料",
         "默认读取项目中的全部文档，也可以限定范围",
         "未限定范围 → 读取全部文档",
         "项目文档", "语料", "语料输入 读取文本 选择文档 范围 来源 数据源 年份 起点"),
        ("filter_by_metadata", ListFilter, "按字段筛选文档",
         "按年份、机构或来源等条件挑出文档",
         "选来源为期刊 → 只留期刊文章",
         "语料", "筛选后语料", "按元数据筛选 标签 类别 年份范围 扩展字段 条件 过滤文档"),
        ("normalize_metadata", TableProperties, "统一文档信息",
         "归并机构或地区的不同写法，整理年份和类别",
         "北大、北京大学 → 统一写成北京大学",
         "语料", "语料和修改记录", "元数据标准化 别名 映射 单位 机构归一 国家 地区 标签 审计"),
        ("deduplicate_documents", CopyMinus, "按字段去重",
         "比较指定字段的内容，每组重复文档只保留一篇",
         "按标题去重 → 同名三篇保留一篇",
         "语料", "去重后语料", "文档去重 重复文章 去掉重复 保留首条 末条 最长正文"),
        ("sample_corpus", Dices, "抽取部分文档",
         "按数量或比例抽样，可随机抽取或按原顺序选取",
         "100 篇抽取 10% → 10 篇样本",
         "语料", "样本文档", "语料抽样 随机抽样 等距 抽样比例 抽样种子 首部 末尾"),
        ("merge_corpora", GitMerge, "合并多路语料",
         "按接线顺序追加，可按文档编号去重并记录两路来源",
         "八篇论文加两篇专利 → 合并成十篇",
         "多路语料", "合并后语料", "合并语料 合并文档 汇合 追加 拼接 去重追加"),
        ("split_corpus", TableRowsSplit, "分配文档到各组",
         "按比例分组，列出每篇文档所属的组",
         "十篇按七三分 → 甲组七篇，乙组三篇",
         "语料", "文档分组表", "语料切分 拆分文档 比例 训练集 测试集 按原序 分配表 种子"),
        ("select_documents",ListFilterPlus,"按编号回选语料",
        "从给定表格读取文档编号，按语料原序保留或排除",
        "已复核的文档编号 → 只分析这些文档",
        "语料和编号表","回选后语料","按编号回选语料 文档编号 已存表 历史表 编码 ID 筛选 排除"),
        ("document_metadata",TableCellsMerge,"提取文档字段",
        "保留文档编号，选择年份、机构或自填字段，每篇提取一行",
        "筛选后提取字段 → 机构与年份表",
        "语料","文档字段表","提取文档字段 元数据 信息表 字段 文档编号 文献列表 语料表"),
        ("select_partition",ListChecks,"按分组回选语料",
        "按文档编号取回一个或多个组，也能把分组写入新字段",
        "切分后选 test → 只给测试集分词",
        "文档分配表或时段表","回选后语料","分区 回选 训练集 测试集 字段 时段 语料切分 标签 子集"),
        ("bucket_by_time", CalendarRange, "按时间段分组",
         "按一年、五年或十年给文档分组",
         "五年一组，2023 → 2021-2025",
         "语料", "文档时段表", "时间分桶 年份区间 时间字段 年代 五年期 十年期"),
    }

    ("terms", "清洗与分词", Scissors, "清理正文、切分词语并套用词表") {
        ("clean_text", BrushCleaning, "清洗正文",
         "去掉网页标签、网址等杂项，整理空格和标点",
         "<b>地铁</b> → 地铁",
         "语料", "清洗后语料", "基础清洗 文本清洗 HTML URL 邮箱 手机号 表情 特殊字符 全半角 小写 去噪"),
        ("normalize_text", Replace, "统一正文写法",
         "可将繁体转为简体，统一数字和时间的写法",
         "電車到站 → 电车到站",
         "清洗后语料", "语料和替换记录", "统一写法 正则表达式 regex 繁简转换 繁转简 标准化 归一化 审计"),
        ("tokenize", Scissors, "把正文切成词",
         "把句子拆成词，可保留指定的完整短语",
         "轨道交通方便 → 轨道交通 / 方便",
         "统一写法的语料", "分词结果", "切词 分词器 Jieba 结巴 n-gram ngram 中英混合 token 连字符 逐字"),
        ("dictionary_input", BookOpen, "引入项目词表",
         "引入项目的短语、同义词和停用词表",
         "项目词库 → 取出停用词表和同义词表",
         "项目词表", "所选词表", "词表输入 词典输入 词库 自定义词典 停用词 同义词 短语词典"),
        ("select_dictionary_tables", BookCheck, "挑选具体词表",
         "同一类型有多张词表时，指定这条流程用哪几张",
         "通用表和交通表 → 只用交通表",
         "词表", "筛选后词表", "选择词表分表 分表 ID 启用词表 选择词典"),
        ("overlay_dictionary_rules", BookPlus, "追加临时规则",
         "为这条流程补充词条，项目原有词表保持不变",
         "原停用词表 → 临时加上「本文」",
         "词表", "叠加后词表", "叠加临时词表规则 临时词典 临时停用词 追加规则"),
        ("apply_dictionary_rules", ListChecks, "套用词表规则",
         "合并同义词、换成标准词或去掉停用词，记录命中的规则",
         "按同义词表 → 公共汽车改为公交车",
         "分词结果和词表", "处理后的词和记录", "套用词表 应用词典 近义词 规范词 排除词 冲突 词条 审计"),
        ("filter_terms", Funnel, "过滤词项",
         "按词长、词频或出现的篇数去掉不需要的词",
         "最短两字 → 去掉「车」，保留「公交」",
         "分词结果", "分析词项", "筛词 词性过滤 最小词频 文档频次 最小词长 纯数字 单字词 阈值"),
        ("focus_terms", Focus, "只分析指定词",
         "只保留特征词表或关键词表里列出的词",
         "公交、地铁、换乘 → 只保留表里的「地铁」",
         "分析词项和候选表", "所选词和筛选摘要", "聚焦词项 限制词表 候选词 词库 按名单筛词"),
    }

    ("counts", "词频与关键词", ChartColumn, "统计用词、提取关键词、比较各组") {
        ("frequency_statistics", ChartBarDecreasing, "统计词频",
         "统计每个词出现的总次数、覆盖篇数和占比",
         "地铁 → 出现 7 次，来自 4 篇文章",
         "分析词项", "词频表", "词频统计 高频词 计数 出现次数 文档频次 词频排行 TF DF Top N"),
        ("term_document_analysis", FileSearch, "逐篇统计词频",
         "查一个词出现在哪些文档里，每篇各出现多少次",
         "地铁 → 甲文 3 次，乙文 4 次",
         "分析词项", "词项文档表", "词项文档分析 词与文档 篇内词频 单篇 文档关系 文档篇次"),
        ("term_year_analysis", ChartLine, "逐年统计词频",
         "按年份统计每个词的出现次数和覆盖篇数",
         "地铁 → 2023 年三次，次年四次",
         "分析词项", "词项年份表", "词项年份分析 年度词频 词频趋势 历年变化 时间序列 年份关系"),
        ("group_compare", Columns3, "比较各组用词",
         "按机构或类别对比词频、篇数和占比",
         "地铁 → 期刊提到 8 次，专利 2 次",
         "分析词项", "分组比较表", "分组比较 群组差异 分组对比 标准化频率 基准组 对照组"),
        ("keyness_analysis", Scale, "识别组间差异词",
         "找出在某一组里格外常见的词",
         "两组专利 → 「充电」在甲组更常见",
         "分析词项", "关键性结果表", "关键性分析 显著性 LLR 对数似然比 相对比率 特有词 区分性"),
        ("keyword_extraction", Highlighter, "提取关键词",
         "按词的权重、位置等提取每篇文档和全项目的关键词",
         "地铁换乘指南 → 候选词「地铁」「换乘」",
         "分析词项", "关键词表", "关键词提取 关键短语 领域术语 TF-IDF TFIDF YAKE RAKE TextRank PositionRank TopicRank MultipartiteRank C-Value NC-Value"),
        ("institution_keyword_analysis", Building2, "按机构统计关键词",
         "查看每家机构关联哪些关键词，可按年份分开统计",
         "甲大学 → 3 篇文章的关键词含「储能」",
         "关键词表", "机构关键词表", "机构关键词分析 机构共现 单位 组织 关联篇数"),
        ("feature_term_selection", ListFilterPlus, "筛选特征词",
         "按词的权重或覆盖篇数挑出一批词，供后续聚类",
         "按篇数选前十 → 第七名「地铁」入选",
         "分析词项", "特征词表", "特征词筛选 特征选择 词项权重 TF-IDF TFIDF 词汇表"),
    }

    ("topics", "聚类与主题", ChartScatter, "按用词相似度分组，发现主题") {
        ("document_clustering", Files, "按用词聚类文档",
         "把用词相近的文档归为一组，列出分组和代表词",
         "多篇常用「储能」的文章 → 可能分到同组",
         "分析词项", "文档聚类表", "文档聚类 文章分组 文档簇 kmeans k-means TF-IDF 散点图"),
        ("cluster_evaluation", ClipboardCheck, "评估文档聚类",
         "在原向量或投影上比较不同分组数，找出最难归类的文档",
         "试分 3 至 5 组 → 比轮廓系数和稳定性",
         "文档聚类表", "聚类评估表", "聚类评估 轮廓系数 Davies-Bouldin DBI 簇规模 欧氏距离 曼哈顿距离 余弦 选K 种子 ARI 稳定性 原向量"),
        ("similarity_analysis", FileDiff, "按用词比较文档",
         "两两对比文档的用词重合度或词权重，列出相似文档对",
         "共五个不同词，三个重合 → 交并比 0.6",
         "分析词项", "文档相似度表", "相似度计算 文档相似性 词项集合 Cosine 余弦 Jaccard Dice 交并比"),
        ("keyword_clustering", Tags, "给特征词分组",
         "把常在相似文档中出现的词分到一组",
         "地铁、公交常在同篇出现 → 可能归为一组",
         "特征词表", "关键词聚类表", "关键词聚类 词簇 主题簇 词语分组 主题标签 代表词"),
        ("institution_topic_analysis", University, "按机构统计主题",
         "查看每家机构的文档涉及哪些主题和各主题的篇数",
         "甲研究所 → 交通主题下有 5 篇文章",
         "关键词或文档聚类表", "机构主题表", "机构主题分析 文档聚类 组织 单位 主题共现 NMF LDA 机构分布"),
        ("topic_modeling", Layers, "从用词发现主题",
         "找出代表词和边界文档，检查主题是否稳定并给主题命名",
         "一批出行报道 → 主题代表词如地铁、公交",
         "分析词项", "主题词、归属和摘要", "主题建模 主题模型 主题分析 文档主题 NMF LDA 主题分布 一致性 NPMI 多样性 稳定性 重命名 锁定主题"),
    }

    ("network", "共现与网络", Network, "找出常一起出现的词和关键关联") {
        ("cooccurrence_analysis", Link2, "统计词语共现",
         "按窗口、句子或文档统计词对，查看覆盖篇数和关联强度",
         "地铁和换乘同在 3 个窗口 → 共现 3 次",
         "分析词项", "共现表", "共现分析 共现窗口 词对 搭配词 关联词 共词 同现 同篇 同句 PMI NPMI LLR"),
        ("build_network", Network, "构建共现网络",
         "把词变成网络中的点，用连线表示两词的共现关系",
         "地铁和换乘共现 → 两个点之间连一条线",
         "共现表", "节点表和边表", "构建网络 词网络 共词网络 关系图 节点 边权重"),
        ("graph_metrics", ChartNetwork, "衡量词的网络位置",
         "找出连接较多的词，以及经常连接不同词群的词",
         "地铁连着 4 个词 → 连接数为 4",
         "节点表和边表", "网络指标表", "网络指标 中心性 介数 PageRank 度数 排名 强度 倒数 路径 距离"),
        ("community_detection", Group, "发现网络社群",
         "把联系紧密的词划到同一组，查看每个词所属的社群",
         "地铁、公交、换乘 → 可能属于同一社群",
         "节点表和边表", "社群归属表", "社区发现 社群发现 网络社区 贪心模块度 标签传播 Leiden 莱顿 分辨率 稳定性"),
        ("main_path_analysis", Route, "提取网络主路径",
         "用最大生成森林保留连接各组词项的强边，不推断引用方向",
         "17 条共现边 → 14 条无向骨干边",
         "节点表和边表", "主路径表", "主路径分析 主干路径 网络骨干 加权骨干 最大生成森林"),
        ("link_prediction", Link, "预测潜在连接",
         "根据共同邻居找出可能相关的两个词",
         "地铁和公交都连着换乘 → 建议连接地铁和公交",
         "节点表和边表", "候选连线表", "链接预测 边预测 缺失链接 共同邻居 Jaccard Dice 重叠系数"),
        ("edge_graph",GitMerge,"从边表构建网络","指定两个端点和方向，合并重复边或提示冲突","17 条词对 → 无向共现网络","边表","网络","边表构建网络 有向图 无向关系 端点 边权重 引用"),
        ("graph_position",TableProperties,"计算节点位置指标","检查每个顶点的度数与加权排名","有向网络 → 入度、出度和排名","网络","节点指标表","节点位置指标 中心性 PageRank 入度 出度"),
        ("graph_backbone",ListChecks,"提取图骨干","区分无向骨干、有向最长路径和有环时的排名","无向共现网络 → 14 条骨干边","网络","路径或骨干表","提取图骨干 最长路 最大生成森林 引文 有向路径"),
        ("graph_partition",TableRowsSplit,"按网络分组","把同一份无向网络的顶点划入社群","无向边表 → 顶点所属的组","网络","顶点成员表","网络分组 社群划分 Leiden 标签传播"),
        ("technology_indicators", Gauge, "计算技术指标",
         "结合历年词频和网络位置，估算新颖度、颠覆度和成熟度",
         "储能历年词频和网络位置 → 估算新颖度",
         "年份表和网络指标表", "技术指标表", "技术指标 趋势 增长率 新兴技术 近期窗口 对照窗口 增长倍数 年均次数比"),
        ("technology_classification", Tags, "划分技术类型",
         "按指标阈值识别新兴、颠覆性、核心或衰退技术",
         "新颖度和总量增长倍数均达标 → 新兴技术",
         "技术指标表", "技术分类表", "技术分类 技术识别 技术成熟度 新兴技术 核心技术"),
    }

    ("semantic", "本地语义分析", Cpu, "用本机模型检索文本、识别态度") {
        ("semantic_embedding", Binary, "计算文本向量",
         "把文档、段落或句子转成表示含义的数字，供后续比较",
         "「地铁到站了」 → 一组表示句意的数字",
         "分词或过滤结果", "文本向量", "文本向量 向量化 embedding 本地模型 BGE 向量索引 语义编码"),
        ("semantic_search", Search, "按意思检索文本",
         "输入一句话，找出意思相关的文本，可结合字词匹配",
         "怎么换乘 → 候选文章「转车指南」",
         "文本向量", "检索候选表", "语义检索 语义搜索 自然语言 查询 问题 BM25 混合检索 召回 RRF 排名融合 检索得分 余弦相似度 词项名次"),
        ("semantic_rerank", ListOrdered, "重新排列检索结果",
         "逐条对照问题，把更相关的结果排在前面",
         "查询地铁票价 → 票价说明可能排到前面",
         "检索候选表", "重排结果表", "相关性重排 重排序 精排 rerank reranker 跨编码器"),
        ("semantic_neighbors", Waypoints, "连接相似文本",
         "为每段文本找出意思最接近的内容，列出它们的相似度",
         "「公交晚点」 → 相近句子「巴士迟到」",
         "文本向量", "相似文本对", "语义近邻网络 语义相似度 近邻图 最近邻 kNN 相似文章"),
        ("semantic_duplicates", CopyCheck, "查找疑似重复文本",
         "找出表述不同但意思相近的文本供复核，保留原文档",
         "列车延误、火车晚点 → 疑似重复，待核对",
         "文本向量", "疑似重复表", "语义去重 近重复 查重 重复检测 重复文档"),
        ("semantic_clusters", Layers2, "按语义聚类文本",
         "把意思相近的文本分组，列出每组的代表文本",
         "问路和导航的文章 → 可能分到同组",
         "文本向量", "语义聚类表", "语义聚类 文本聚类 语义分组 文档聚类 代表文档"),
        ("semantic_projection", Map, "绘制语义地图",
         "把文本放到二维平面上，直观看哪些内容聚在一起",
         "三篇文档各算一个向量 → 地图上三个点",
         "文本向量", "二维坐标表", "语义地图 向量降维 二维投影 散点图 语义可视化"),
        ("semantic_topics", MessagesSquare, "按语义发现主题",
         "从语义相近的文本中找出主题，列出归属和代表词",
         "一组相近报道 → 代表词如骑行、单车",
         "文本向量", "主题归属和代表词", "语义主题 主题发现 主题分组 密度 主题词"),
        ("semantic_keywords", Sparkles, "提取语义关键词",
         "比较短语和原文的含义，挑出最能代表原文的短语",
         "「车主反映充电难」 → 候选短语「充电难」",
         "文本向量", "语义关键词表", "语义关键词 关键短语 KeyBERT EmbedRank MMR 候选词"),
        ("semantic_research", ChartNoAxesCombined, "追踪研究趋势",
         "按年对比论文、专利中的研究方向",
         "历年储能论文 → 近三年电池回收研究增多",
         "文档向量", "研究趋势和关联表", "研究趋势与关联 新颖度 学科距离 技术融合 演化路径 新兴主题 覆盖缺口 语义漂移"),
        ("semantic_sentiment", MessageCircleHeart, "判断中文情感",
         "估计中文原文传达的情绪偏正面还是负面，给出分数",
         "「换乘真方便」 → 可能判为正向",
         "分词或过滤结果", "情感评分表", "情感分析 情感倾向 正向 负向 情绪分析 好评 差评 sentiment"),
        ("semantic_stance", MessageSquareQuote, "判断对观点的立场",
         "给出一个观点，估计原文支持、反对还是未表明立场",
         "建议增站，原文「赞成」 → 可能支持增站",
         "分词或过滤结果", "立场判断表", "立场识别 立场分析 态度 赞同 反驳 观点判断 stance"),
        ("semantic_ner", ScanText, "识别人名和机构",
         "标出中文原文中的人名、地名、机构名等及所在位置",
         "「列车抵达上海」 → 地名「上海」",
         "分词或过滤结果", "实体和位置表", "命名实体识别 实体抽取 专名识别 中文 NER 组织名"),
        ("class_scores",TableProperties,"读取分类原分","为每个对象保留所有类别的概率","分类表 → 各类分数与领先分差","原分类结果或概率表","分类原分","原始分数 概率 立场 情感 零样本标签"),
        ("class_decision",GitBranch,"按阈值判定","调整最低分数和分差，保留原始结果","类别概率 → 判定或待确认","分类原分","阈值判定","置信度 最低分差 暂缓 标签 分类 阈值"),
        ("apply_review",ClipboardCheck,"应用人工核定","核对分数和原文版本，统计已核定的分类","机器判定和核定版本 → 对照标签","阈值判定","核定对照表","复核 改判 人工核定 覆盖"),
        ("class_evaluation",TableCellsMerge,"分类混淆矩阵","在独立真值表上比较标签，待确认单独计数","真实标签和判定 → 交叉计数","分类判定和真值","混淆矩阵","分类评估 准确率 召回率 精确率 F1 混淆矩阵"),
        ("class_curve",Route,"分类阈值扫描","按正类概率逐步计数，汇总排序表现","原分和独立真值 → 各阈值的计数","分类原分和真值","阈值统计","ROC PR 正类 AUC 曲线 平均精确率 分类评估"),
        ("semantic_zero_shot", Tag, "按自定类别分类",
         "给出一组候选标签，让模型判断每篇原文更符合哪一类",
         "「地铁调价」 → 候选类别「交通」",
         "分词或过滤结果", "类别评分表", "零样本分类 自定义标签 文本分类 候选类别 zero shot NLI 多语言"),
    }

    ("flow", "组织工作流", Workflow, "设置分支、关联表格和整理画布") {
        ("conditional_router", GitBranch, "按条件分两路",
         "按字段条件把文档或表格行分成匹配和未匹配两路",
         "按年份分流 → 2020 年前和其余文档",
         "语料或表格", "两路数据和摘要", "条件路由 分支 分流 分叉 匹配 未匹配 if else"),
        ("join_results", TableCellsMerge, "按列关联两张表",
         "指定两张表中用来匹配的列，把对应记录合成一行",
         "按文档编号匹配 → 标题和词频放在同一行",
         "左右两张表", "关联结果表", "连接结果表 合并表格 拼表 联表 join 内连接 外连接 左连接 右连接 连接键"),
        ("result_gate", ShieldCheck, "按指标放行表格",
         "指标达标时才把表格交给下一步",
         "得分须达 0.5 → 只有 0.3 时拦截",
         "指标表和待检表", "分流表和判断摘要", "结果门禁 判断 阈值 条件控制 拦截 放行"),
        ("manual_review_gate", ClipboardList, "按复核状态放行",
         "复核任务达到指定状态后再传出表格",
         "三条记录待复核 → 暂停传出整张表",
         "待复核表格", "分流表和复核摘要", "人工复核门禁 人工审核 审批 待处理 复核任务"),
        ("note", StickyNote, "添加画布注释",
         "写下处理理由或注意事项，帮助读者理解流程",
         "写下筛选依据 → 注释「仅分析期刊」",
         "无需连线", "画布注释", "注释 备注 便签 说明 注解"),
        ("group", SquareDashed, "标记画布分组",
         "为相关节点设置分组标题，标明这部分流程的用途",
         "清洗、分词、过滤 → 标为「预处理」",
         "无需连线", "画布分组", "分组 画布区域 分组框 可视分组 节点整理"),
    }

    ("export", "图表与导出", FileDown, "映射表格、制作图形或保存报告") {
        ("save_csv", FileText, "导出 CSV 表格",
         "把表格存成纯文本，可选择逗号或制表符等分隔方式",
         "词频表 → 用逗号分隔各列的文本文件",
         "上游表格", "CSV 文件", "保存 CSV 导出CSV 下载表格 TSV 分隔符 BOM 逗号"),
        ("save_wav", Activity, "语音合成",
         "选择一列中文或英文，按行合成为可试听的 WAV 音频",
         "文章标题 → 逐条朗读的语音文件",
         "上游表格", "WAV 音频", "Kokoro 1.0 1.1 中文 英语 美式 英式 Maple Sol Michael Fenrir 女声 男声 绿豆 TTS lvdou 配音 朗读 语速 文本转语音 导出音频"),
        ("save_xlsx", FileSpreadsheet, "导出 Excel",
         "生成可编辑的工作簿，可冻结表头、首列或开启筛选",
         "词频表 → 带筛选按钮的 Excel 表格",
         "上游表格", "XLSX 文件", "保存 XLSX 导出Excel 导出XLSX Excel 表格 电子表格 工作表 电子表"),
        ("save_png", FileImage, "导出 PNG 图片",
         "把支持绘图的分析结果存成图片，可调整分辨率",
         "高频词排行 → 可插入文档的 PNG 图",
         "可绘图的结果", "PNG 图片", "保存 PNG 图表导出 图片导出 排行榜 词云 DPI"),
        ("save_svg", PencilLine, "导出 SVG 图",
         "保存能放大和编辑文字的图形，每幅图单独导出",
         "词云和趋势 → 两个 SVG 文件",
         "可绘图的结果", "SVG 矢量图", "保存 SVG 图表导出 矢量图片 论文 插图 词云"),
        ("save_html_report", FileChartColumn, "导出网页报告",
         "生成可在浏览器里打开的报告，可附图表和审计摘要",
         "分析表和图 → 浏览器可打开的报告",
         "分析结果", "HTML 报告", "保存 HTML 报告 网页导出 图文报告 离线报告 审计摘要"),
        ("table_input", FolderInput, "读取数据表",
         "接入文件快照、带校验的引用、历史表或粘贴的数据",
         "历史词频表 → 可复用的数据行",
         "CSV 或历史表","数据行","数据表输入 CSV TSV Excel JSON 文件路径 校验 快照 剪贴板 历史 结果 载入"),
        ("map_terms", ListFilter, "映射词项与权重",
         "选择两列，合并重复词并筛选数值",
         "词项和次数 → 按权重排序的词",
         "任意数据表","词项与权重","字段 映射 聚合 tf df 加总 词频表"),
        ("word_cloud", ChartScatter, "绘制词云图",
         "用字号表现词项权重，设置数量和配色",
         "词项与权重 → 词云图",
         "词项与权重","词云图","可视化 词云 word cloud 图表"),
        ("ranking_chart", ChartColumn, "绘制排行图",
         "按权重从高到低绘制横向条形图",
         "词项与权重 → 词项排行图",
         "词项与权重","排行图","可视化 排行图 柱状图 条形图 图表"),
        ("compose_report", LayoutDashboard, "组合报告",
         "编排多张图，核对共用刻度，保存整图或网页报告",
         "词频词云和覆盖排行 → 同页双图与来源",
         "1 至 8 张图","面板与整图","可视化 组合报告 多图 面板 布局 离线 HTML PNG SVG 说明 图注 整图 共用坐标 图例"),
        ("curve_chart",ChartLine,"分类评价曲线","观察在不同阈值下的识别和误报","分类阈值扫描 → ROC 或 PR","阈值统计","评价曲线","ROC PR 阈值曲线 分类评估 AUC"),
        ("trend_chart",Route,"年度趋势图","查看不同年份的变化和缺失年份","词年数据 → 逐年点线图","时间与数值表","趋势图","年度趋势图 趋势 图表 可视化 折线图 堆积面积 变化 演化 时间序列"),
        ("scatter_chart",Focus,"散点与投影图","使用已有坐标按组着色或按点大小比较","向量坐标 → 按组着色的散点","坐标表","散点图","散点与投影图 气泡图 散点 投影 可视化"),
        ("heatmap_chart",TableProperties,"矩阵热图","对照两类对象之间的数值与缺失位置","机构和主题 → 行列色阶","行列数值表","热图","矩阵热图 热力图 交叉表 热图 可视化 相关"),
        ("value_chart",Layers,"分组条柱图","按类别并排比较正负数或堆积非负值","各组差值 → 正负条柱和误差","类别数值表","分组条柱图","分组条柱图 分组柱状图 堆积 比例 误差 可视化"),
        ("distribution_chart",Scale,"数值分布图","用等宽分箱和四分位数比较分布","每篇词数 → 箱线图或直方图","连续数值表","分布图","数值分布图 直方图 箱线图 箱须图 分位数 分布 可视化"),
        ("network_chart",Network,"关系网络图","查看带组别、大小和坐标的网络或邻域","共现网络和分组 → 局部网络图","网络和可选顶点表","网络图","关系网络图 共现图 关系图 中心 邻居 力导向 固定坐标 社区分组 顶点属性 可视化"),
        ("flow_chart",Waypoints,"两阶段流向图","查看从起点到终点的可加数量分配","两期归类计数 → 转移流向图","起点终点和量","流向图","两阶段流向图 桑基图 流量 迁移 转移 演化 可视化"),
    }
    ("matrices","矩阵与评价",Binary,"构建向量、比较分组和检验质量") {
        ("correlate_columns",ChartLine,"变量相关分析","比较数值列的线性或秩相关并核对样本范围","词频和覆盖篇数 → 相关系数与配对数","数值观测表","相关系数表","相关系数 相关矩阵 相关性 Pearson Spearman 秩次 缺失 相关图"),
        ("term_matrix",TableProperties,"构建词袋矩阵","让文档或词项各占一行，选择权重后比较向量","词项文档次数 → 稀疏向量","词项文档长表","特征矩阵","构建词袋矩阵 矩阵向量 TF-IDF 二元 出现 频次 权重"),
        ("vector_matrix",Binary,"映射数值向量","核对向量单位、模型、列顺序和维度","文本向量 → 按单元编号建矩阵","数值表或向量表","特征矩阵","映射数值向量 稠密矩阵 外部模型 嵌入"),
        ("matrix_neighbors",Network,"查找矩阵近邻","按余弦相似度找出各对象最接近的其他对象","同一向量空间 → 近邻对与名次","特征矩阵","近邻对表","查找矩阵近邻 相似度 相似文档 余弦 邻居 互选 KNN"),
        ("matrix_clusters",Group,"向量分组","在原空间聚类，保留每个对象编号与归属","文档向量 → 分组成员与距离","特征矩阵","成员表","向量分组 球面 K 均值 K 中心点 代表 聚类 kmeans medoids 归属"),
        ("matrix_projection",ChartScatter,"独立二维投影","从同一份矩阵计算两个坐标，分组不随之改变","原始向量 → 主成分坐标","特征矩阵","坐标表","独立二维投影 降维 PCA 坐标 散点"),
        ("map_members",Tags,"映射固定成员","复用已有的对象归属或人工标签","文档编号与原组号 → 固定归属","对象归属表","成员表","映射固定成员 现有分组 给定标签 归属"),
        ("group_institutions",Building2,"按机构统计文档分组","取已有文档组，分别比较各机构的组内覆盖率和机构内占比","两家共同署名一篇 → 可各计半篇","成员与文档字段表","机构分组统计表","已有分组 固定成员 文档主题 机构比较 份额 机构统计 分摊"),
        ("group_summary",ListOrdered,"汇总分组规模","统计有效对象的组内数量、份额和代表对象","成员与距离 → 组内代表对象","成员表","分组汇总表","汇总分组规模 分组占比 份额 代表文档"),
        ("compare_members",Scale,"比较两份分组","对齐相同的对象，比较分组是否一致","两份成员表 → 调整兰德指数","两份成员表","一致性表","比较两份分组 调整兰德指数 ARI 标签置换"),
        ("matrix_study",TableCellsMerge,"按矩阵研究","按编号连接文档元数据，独立计算一项研究指标","文档矩阵与元数据 → 年度语义漂移","文档矩阵和元数据表","研究指标","研究矩阵 年度语义漂移 新颖度 专利转移 技术融合 机构 学科 覆盖差额 研究指标"),
        ("matrix_stability",Dices,"检验分组稳定性","只改变首个中心，比较每次分组与原分组的一致性","向量和原组号 → 各次一致性","矩阵和成员表","重启对照表","检验分组稳定性 向量分组 多次重启 种子 调整兰德指数 ARI"),
        ("matrix_evaluation",ClipboardCheck,"原空间评价","用向量和指定成员算轮廓系数及组间差异","矩阵和成员 → 轮廓系数","矩阵和成员表","质量指标表","原空间评价 聚类评估 silhouette Davies-Bouldin"),
    }

    ("tables","整理表格",TableCellsMerge,"选列、筛选、追加、回选或汇总数据") {
        (SelectColumns,Columns3,"保留要用的字段，按顺序重命名","term、tf → 词项、次数","数据表","新列名表","选列 提取 字段 重排 列名"),
        (ConvertColumn,Binary,"在原列转换或新增一列，区分缺值与无效值","发表日期 → 年份","数据表","转换后的表","数字 整数 布尔 文本 日期 类型转换"),
        (FillMissing,Replace,"标记缺失、按规则填补或移除缺值行","空缺年份 → 缺失标记","数据表","处理后的表","空值 NA 均值 中位数 插补"),
        (FilterRows,Funnel,"按文本、数值或缺值条件选取记录","出现次数 ≥ 5 → 高频行","数据表","入选行","过滤 保留 条件 行筛选"),
        (SortRows,ListOrdered,"按指定列排序，选择是否保留末位并列","按文献数排前 20 名 → 排名表","数据表","有序表","Top N 取前 排序截取 rank 升序 降序"),
        (UniqueRows,CopyMinus,"按一个或多个字段去掉重复项","按 DOI 合并 → 唯一文献行","数据表","去重表","去重 合并唯一 distinct"),
        (DeriveColumn,ChartNoAxesCombined,"四则运算、占比、对数与文本处理","词频 ÷ 总词数 → 占比","数据表","附加新列","计算列 公式 相对频率 比率 变换 拼接"),
        (StandardizeValues,Scale,"在全表或组内计算标准分、归一值或占比","词项年度次数 → 组内标准分","数值表","原值与换算值","组内标准化 归一化 Z 分数 z-score 样本 总体 占比 热图"),
        (AggregateRows,Group,"各组计算行数、总和、均值或样本标准差","按年份计数 → 年度汇总","数据表","每组一行","聚合 频数 分组 求和 统计 中位数 平均"),
        (AppendRows,Layers,"按列名对齐后把两张表合在一起","两批记录 → 附来源的总表","左表与右表","追加表","堆叠 行拼接 union 合并"),
        (PivotRows,TableProperties,"将不同取值展开成列，指定重复值处理方法","年份、词项、计数 → 词项年度矩阵","长表","宽表","透视表 交叉表 pivot 列转置"),
        (UnpivotRows,TableRowsSplit,"选定多列，展开为原列名和取值","年度矩阵 → 每个词每年一行","宽表","长表","取消透视 unpivot 拆列"),
        (SelectKeys,ListChecks,"用右表的键选出左表记录，不放大重复行","文献表与入选 ID → 文献子集","数据表与键表","命中或未命中行","子集 分区 反选 筛选 semi join"),
        (TermSet,Tags,"清除空项，按首次出现顺序去重计数","关键词列 → 唯一候选词列表","含词项的表","词集合","词表 候选词 列表 词项 去重"),
    }
}

#[cfg(all(test, feature = "capture"))]
mod inventory;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_builtin_has_one_card_and_its_original_name_is_searchable() {
        let catalog: serde_json::Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))
                .unwrap();
        let standard = catalog["node_definitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["type"].as_str().unwrap(), d["title"].as_str().unwrap()));
        let mut kinds = HashSet::new();
        for (kind, title) in standard
            .chain(textflow_core::semantic::NODES.iter().copied())
            .chain(textflow_core::workflow::DOCUMENT_NODES.iter().copied())
            .chain(textflow_core::views::NODES.iter().copied())
        {
            assert!(kinds.insert(kind), "duplicate built-in {kind}");
            let card = entry(kind).unwrap_or_else(|| panic!("missing card for {kind}"));
            assert!(card.matches(title), "{kind} must match {title}");
            assert!(card.matches(kind));
        }
        assert_eq!(
            kinds.len(),
            51 + textflow_core::semantic::NODES.len()
                + textflow_core::workflow::DOCUMENT_NODES.len()
                + textflow_core::views::NODES.len()
        );
        assert_eq!(ENTRIES.len(), kinds.len());
        assert!(entry("wasm_abc").is_none());
        assert!(entry("future_node").is_none());
    }

    #[test]
    fn cards_stay_short_and_distinct_in_the_compact_picker() {
        assert_eq!(GROUPS.len(), 10);
        let mut ids = HashSet::new();
        let mut titles = HashSet::new();
        let mut group_icons = HashSet::new();
        for group in GROUPS {
            assert!(ids.insert(group.id));
            assert!(group_icons.insert(group.icon));
            assert!((4..=7).contains(&group.label.chars().count()));
            assert!((12..=16).contains(&group.summary.chars().count()));
            let mut icons = HashSet::new();
            for card in ENTRIES.iter().filter(|c| c.group == group.id) {
                assert!(titles.insert(card.title), "duplicate title {}", card.title);
                assert!(icons.insert(card.icon), "repeated icon in {}", group.id);
                assert!((4..=9).contains(&card.title.chars().count()), "{card:?}");
                assert!(
                    (12..=28).contains(&card.summary.chars().count()),
                    "{card:?}"
                );
                for port in [card.input, card.output] {
                    assert!((2..=9).contains(&port.chars().count()), "{card:?}");
                }
            }
            assert!(icons.len() >= 4, "sparse group {}", group.id);
        }
        assert_eq!(titles.len(), ENTRIES.len());
    }

    #[test]
    fn each_example_shows_a_searchable_input_and_outcome_in_one_line() {
        let mut examples = HashSet::new();
        for card in ENTRIES {
            let example = card.example();
            let (before, after) = example
                .split_once(" → ")
                .unwrap_or_else(|| panic!("missing example for {}", card.kind));
            assert!(
                !before.trim().is_empty() && !after.trim().is_empty(),
                "{example}"
            );
            assert!(
                !example.contains(['\n', '\r']) && example.chars().count() <= 22,
                "{example}"
            );
            assert_ne!(example, card.summary);
            assert!(examples.insert(example), "{example}");
            assert!(card.matches(example), "{}", card.kind);
        }
        assert!(entry("tokenize").unwrap().matches("轨道交通方便"));
        assert!(entry("normalize_metadata").unwrap().matches("北京大学"));
    }

    #[test]
    fn searches_distinguish_similar_tasks_and_support_mixed_queries() {
        for (query, kind, group) in [
            ("文档去重", "deduplicate_documents", "corpus"),
            ("语义去重", "semantic_duplicates", "semantic"),
            ("词频统计", "frequency_statistics", "counts"),
            ("  词频 逐年  ", "term_year_analysis", "counts"),
            ("停用词 合并同义词", "apply_dictionary_rules", "terms"),
            ("按用词聚类", "document_clustering", "topics"),
            ("按语义聚类", "semantic_clusters", "semantic"),
            ("社区发现", "community_detection", "network"),
            ("命名实体识别", "semantic_ner", "semantic"),
            ("kEyBeRt", "semantic_keywords", "semantic"),
            ("复核状态", "manual_review_gate", "flow"),
            ("绿豆 tts", "save_wav", "export"),
            ("Kokoro", "save_wav", "export"),
            ("excel 冻结", "save_xlsx", "export"),
        ] {
            let hits: Vec<_> = ENTRIES
                .iter()
                .filter(|e| e.matches(query))
                .map(|e| (e.kind, e.group))
                .collect();
            assert_eq!(hits, [(kind, group)], "{query}");
        }
        assert!(ENTRIES.iter().all(|e| e.matches("  ")));
        assert!(!ENTRIES.iter().any(|e| e.matches("词频统计 excel")));
    }
}
