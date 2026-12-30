# 关键词与术语提取

**先试一篇，再看全库。** 打开语料库，筛选一批摘要，点“快速统计”，勾选“提取特征词、关键词和机构共现”，选择算法。快速统计可直接导出。要留存完整记录，在工作流里双击“关键词提取”，设置每篇和全项目保留数量，按 F5 运行。分析结果里选中一行，按 Ctrl+E 核对语境。

**需要领域术语时先试 C-Value。** 想快速读英文摘要，可比较 RAKE。想覆盖几个不同主题，可用 TopicRank。希望对意思相近、字面不同的表达去重，打开“工作流 → 语义分析 → 关键词”，用 KeyBERT 或 EmbedRank 并勾选 MMR。前九种算法由 Rust 直接执行，只有两种语义方法需要[本机向量模型](model-center.md)。

## 选算法

| 目的 | 方法和参数值 | 选择依据 |
| --- | --- | --- |
| 找出一篇文章相对全库突出的词 | TF-IDF · `tfidf` | 词频高且跨文档少见，保护过的词组可以整体入选 |
| 单篇局部显著短语 | YAKE · `yake` | 综合词频、位置和左右语境。可分别纳入真实标题和导入关键词 |
| 快速看连续搭配 | RAKE · `rake` | 按边界切分，综合词频和搭配数，长短语有优势 |
| 找连接紧密的核心词 | TextRank · `textrank` | 在词共现图中迭代计分，组合相邻候选 |
| 重点通常在摘要开头 | PositionRank · `positionrank` | 在词图中优先考虑较早出现的词 |
| 每个词汇主题取一个代表 | TopicRank · `topicrank` | 先按共享词项聚类，再给主题排序 |
| 希望同一主题的多个变体都有机会入选 | MultipartiteRank · `multipartiterank` | 跨主题连边给各短语计分，兼顾首次出现位置 |
| 找能独立使用的专业术语 | C-Value · `c_value` | 结合长度和频次，扣除嵌在更长术语中的贡献 |
| 结合典型上下文筛查术语 | NC-Value · `nc_value` | 将种子术语周围的邻词证据加到 C-Value 上 |
| 用全文向量找相关短语 | KeyBERT · `keybert` | 复用已有文本向量，按短语与文本的余弦排序 |
| 更关注名词性概念 | EmbedRank · `embedrank` | 筛选候选短语，单独编码内容词序列 |

表中的参数值分别写入对应节点。Compute 普通方法用 `options.keywords=true` 和 `options.keyword_method`。语义方法写在 `options.semantic.analysis` 下，另需设置 `options.semantic.embedding`。两类可以在同一次运行中并存。MMR 是语义方法可选的重排步骤。具体候选规则、算法变体和可运行算例见[图排序](keywords-graph.md)、[短语与领域术语](keywords-terms.md)和[语义关键词](semantic-algorithms.md#语义关键词)。参阅[中英文实测](benchmark-keywords.md)对照不同语料的速度和命中率。在 Studio 按 F1 搜索“无模型方法的效果”，也能离线查看对照表。

## 做一组可信的比较

1. 选中“关键词提取”节点按 Ctrl+D，给新节点起名，保留输入连线，只换算法。让两边使用相同词表、每篇保留数和实际输入。对多词术语，先在分词节点保留原始词序，检查“过滤词项”是否删掉了专业缩写。
2. 打开对应输出表。范围列显示“单篇”或“全项目”，导出值分别为 `scope=doc` 和 `scope=project`。语义表 `semantic_keywords` 按文档、句子或段落分别排名。按 `rank` 比较同篇前几名，避免直接比较不同算法的分值大小。
3. 按 Ctrl+E 抽查完整术语。新增的七种普通算法和 EmbedRank 会尽可能对照原文断开已被过滤的标点、连接词及换行。只有过滤词项或词序已重排时，无法恢复被删掉的边界。分词词典里的受保护短语整体参与排名。选中一行可以提交复核。
4. 要做评测，先把参考答案从主文本和词典移除。选择 YAKE 或自动算法后，可在快速统计或正式节点关闭“使用文档标题”和“使用导入的关键词字段”。检查首篇输入示例，确认正文映射也已排除答案列。详见[来源预览与逐词核对](word-analysis.md#从首篇预览到候选来源)。

**保留原词序，让短语算法自己找搭配。** 例如 `solar。power` 在分词时可能追加组合词 `solar_power`。从原文开始并保留词序时，YAKE、七种新增的普通算法和文档级 EmbedRank 会跳过自动追加的组合。词典保护短语和原文已有的下划线术语仍可入选。运行记录中的 `boundaries.excluded_appended_ngrams` 可查跳过的词项数。

词频、TF-IDF 和 KeyBERT 仍接收追加的词项。词项排序后或直接导入分词结果时，无法区分组合词来自原文、词典还是上游生成。比较不同算法时建议统一关闭“生成 n-gram”。

普通方法均输出 `keyword_result`。除 C-Value、NC-Value 外，项目分数默认将单篇入选分取平均，再乘以 `1 + ln(1 + 入选文档数)`，也可改用均分、最高分或入选文档数。C-Value 和 NC-Value 重新在整个语料上统计，减少每篇保留数不会改变它们的项目排名。机构关键词表按单篇入选结果统计。

## 默认值与自动选择

| 节点参数 `keyword_method` | 本机计算行为 |
| --- | --- |
| `engine` 或未填写 | 使用 TF-IDF，保持已有 Rust 请求的算法语义 |
| `yake` | 逐篇提取，始终使用 YAKE |
| `tfidf` | 使用语料的稀疏 TF-IDF 矩阵 |
| `auto` | 默认使用 YAKE。当文档数达到 2,000 篇，或过滤后词项数达到 150,000，且有可构建词项矩阵的内容时使用 TF-IDF |

`engine` 仅是 Studio 的默认节点参数。通过[迁移旧项目](migration.md)创建副本时，未标注原生执行方式的旧流程会将这个默认值改为 `auto`。Compute 请求可省略 `keyword_method`，也可以指定[算法表](#选算法)中的九种普通方法或 `auto`。自动选择仍只在 YAKE 和 TF-IDF 之间切换。更改算法或保留数量时，可复用已经完成的分词和词典处理，重新计算排名。

## 用一篇文本复算 YAKE

把下面内容存为 UTF-8 编码的 `yake.json`，在 [TextFlow Compute](compute.md) 解压目录中运行 `.\textflow-compute.exe --input yake.json --export result-yake --reports`。输出目录使用新名称。

```json
{
  "stage": "filtered",
  "documents": [
    {
      "doc_id": "D1",
      "filtered_tokens": ["blue", "sky", "and", "green", "earth"]
    }
  ],
  "options": {
    "keywords": true,
    "keyword_method": "yake",
    "top_k_per_doc": 3,
    "top_k_project": 10
  }
}
```

在 `keyword_result.csv` 中，`scope=doc` 表示单篇排名。第一项 `blue sky` 的 `score` 为 0.952922。`scope=project` 表示全项目排名。未设置数量时默认每篇保留 10 项，全项目保留 100 项。原始文档也可以走正常的分词与过滤流程。已有标题可放入 `title`，外部关键词文本可放入 `metadata.keyword_field`，Studio 会读取项目中映射的“关键词”字段。

## 如何解释 YAKE 分数

- 每篇依次处理已启用的真实标题、过滤后的正文词项、导入关键词。每个来源单独生成候选，字段之间断开相邻词窗口，再共享单篇统计。文件名补出的标题仅用于显示。每段汉字数大于或等于英文字母数时使用中文功能词表，否则使用英文功能词表。标题和关键词字段可额外参与排名，即使正文中过滤了同一个词。
- 从连续的一到三个词生成候选。词的大小写、出现句序号的中位数、频次、左右相邻词的多样性和跨句覆盖率共同影响权重。相邻词窗口为 1。短语去重检查词项集合、首尾字符和词数差异。
- 文档分数为 `1 / (1 + YAKE 原始分)`，保留六位小数，越高越靠前。长度不超过两个字符的词无法单独作为 YAKE 候选。如果没有可用候选，例如一篇只有“稀土”“磁体”这样的双字词，就按过滤后的词频排名，分数直接取出现次数，可能大于 1。空文档不生成占位关键词。
- 项目分数默认采用入选文档的平均分乘以 `1 + ln(1 + 入选文档数)`。项目排名分数也可以超过 1。请按同一算法、汇总方式和语料范围比较排名。

使用 YAKE 或自动选择时，在 `report.json` 的 `operations.keyword_extraction.details` 中，`requested_keyword_method` 和 `keyword_method` 分别标明请求和实际使用的算法。YAKE 还记录词频回退篇数 `fallback_documents` 和没有产出关键词的篇数 `empty_documents`。同类节点有多条分支时，附加节点按 `@节点编号` 记录。通过 `batches` 中的 `yake_keywords` 或 `tfidf_keywords` 可核对计算路径。单独运行 YAKE 时不构建 TF-IDF 矩阵，其他分析节点仍可按需使用该矩阵。多个文档可用 `--threads` 设定线程上限，输出按输入顺序汇总。

## 实现和兼容范围

原生实现依据 Campos 等人的 [YAKE 方法概览](https://www.di.ubi.pt/~rcampos/assets/files/ECIR2018Poster1.pdf) 和[作者介绍局部特征与计算公式的材料](https://www.di.ubi.pt/~rcampos/assets/files/TPDL2018Apr.pdf#page=16) 独立编写。Rust 实现使用自己的词表、切句、词形归并和去重逻辑。中英文混排、标点、罕见功能词和几乎同分的候选可能与旧版结果不同。已有项目的原始结果应保留作历史对照。

开发时可运行 `cargo xtask test-workflows` 检查教学流程的关键词结果。`textflow-compute` 的 `yake`、`incremental`、`analysis_passes` 和 `text_routes` 测试覆盖固定样例、阈值、缓存、分支和输出。`textflow-core` 的 `keyword_methods_map_engine_defaults_and_validate_known_methods` 测试检查工作流参数转换。
