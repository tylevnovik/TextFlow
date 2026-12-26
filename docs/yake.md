# 提取 YAKE 关键词

在流程里打开“关键词提取”，选择算法，设置每篇和全项目的保留数量。YAKE 适合从一篇摘要或一小批文献里找出有意义的连续短语。TF-IDF 适合在多篇文本中找相对突出的词项。两种算法都可以在本地运行，结果表和下游的机构关键词统计保持原有格式。

| 节点参数 `keyword_method` | 本机计算行为 |
| --- | --- |
| `engine` 或未填写 | 使用 TF-IDF，保持已有 Rust 请求的算法语义 |
| `yake` | 逐篇提取，始终使用 YAKE |
| `tfidf` | 使用语料的稀疏 TF-IDF 矩阵 |
| `auto` | 默认使用 YAKE。当文档数达到 2,000 篇，或过滤后词项数达到 150,000，且有可构建词项矩阵的内容时使用 TF-IDF |

`engine` 是 Studio 的节点参数值，表示既有的默认关键词算法。通过[迁移旧项目](migration.md)创建副本时，未标注原生执行方式的旧流程会将这个默认值改为 `auto`。独立 Compute 请求可省略 `keyword_method`，或指定 `yake`、`tfidf`、`auto`。需要以后精确复算时，建议显式指定算法并保存运行记录中的请求和引擎版本。更改算法或保留数量时，可复用已经完成的分词和词典处理，重新计算排名。

## 试一篇文本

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

## 如何解释分数

- 每篇按标题、过滤后的词项和关键词字段的顺序组装文本。汉字数大于或等于英文字母数时使用中文功能词表，否则使用英文功能词表。算法内部保留部分功能词作为上下文和短语连接词。标题和关键词字段会额外参与排名，即使正文中过滤了同一个词。
- 从连续的一到三个词生成候选。词的大小写、出现句序号的中位数、频次、左右相邻词的多样性和跨句覆盖率共同影响权重。相邻词窗口为 1。短语去重检查词项集合、首尾字符和词数差异。
- 文档分数为 `1 / (1 + YAKE 原始分)`，保留六位小数，越高越靠前。长度不超过两个字符的词无法单独作为 YAKE 候选。如果没有可用候选，例如一篇只有“稀土”“磁体”这样的双字词，就按过滤后的词频排名，分数直接取出现次数，可能大于 1。空文档不生成占位关键词。
- 项目分数为入选文档的平均分乘以 `1 + ln(1 + 入选文档数)`。项目排名分数也可以超过 1。请按同一算法和同一语料范围比较排名。

使用 YAKE 或自动选择时，在 `report.json` 的 `operations.keyword_extraction.details` 中，`requested_keyword_method` 和 `keyword_method` 分别标明请求和实际使用的算法。YAKE 还记录词频回退篇数 `fallback_documents` 和没有产出关键词的篇数 `empty_documents`。同类节点有多条分支时，附加节点按 `@节点编号` 记录。通过 `batches` 中的 `yake_keywords` 或 `tfidf_keywords` 可核对计算路径。单独运行 YAKE 时不构建 TF-IDF 矩阵，其他分析节点仍可按需使用该矩阵。多个文档可用 `--threads` 设定线程上限，输出按输入顺序汇总。

## 实现和兼容范围

原生实现依据 Campos 等人的 [YAKE 方法概览](https://www.di.ubi.pt/~rcampos/assets/files/ECIR2018Poster1.pdf) 和[作者介绍局部特征与计算公式的材料](https://www.di.ubi.pt/~rcampos/assets/files/TPDL2018Apr.pdf#page=16) 独立编写。Rust 实现使用自己的词表、切句、词形归并和去重逻辑。中英文混排、标点、罕见功能词和几乎同分的候选可能与旧版结果不同。已有项目的原始结果应保留作历史对照。

开发时可运行 `bun run test:workflows` 检查教学流程的关键词结果。`textflow-compute` 的 `yake`、`incremental`、`analysis_passes` 和 `text_routes` 测试覆盖固定样例、阈值、缓存、分支和输出。`textflow-core` 的 `keyword_methods_map_engine_defaults_and_validate_known_methods` 测试检查工作流参数转换。
