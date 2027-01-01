# TextFlow Compute

`textflow-compute.exe` 可在 Windows x64 独立运行，与 Studio 共用 Rust 分析库。中文分词和繁简转换词典编入程序。完整解压当前离线包，保留同目录的 `textflow-infer.exe` 和 `bundled-models`，即可离线运行统计和语义分析。Compute 仅处理显式传入的语料与词表，默认与 Studio 共用用户模型库设置。输出文件和目录必须使用新名称。

## 朗读 UTF-8 文本

使用[本地语音合成](tts.md)将最多 64 KiB 的 UTF-8 文本保存到未占用的 WAV 路径。语速 0.5 到 2 倍，默认 1。在语速后填写[音色标识](tts.md)。1.1 沿用 `kokoro_female`、`kokoro_male`、`kokoro_maple`、`kokoro_sol`，另有男声 `kokoro_michael`、`kokoro_fenrir`。1.0 用 `kokoro_v1_` 加上原版音色名，如 `kokoro_v1_am_michael`。省略时使用 `lvdou`（绿豆，仅限非商业用途）。成功后返回模型指纹、采样率和采样数。

```powershell
.\textflow-compute.exe --model-verify lvdou-tts
.\textflow-compute.exe --speech .\文章.txt .\朗读.wav 1.1
.\textflow-compute.exe --model-verify kokoro-zh
.\textflow-compute.exe --speech .\文章.txt .\女声.wav 1.2 kokoro_female
.\textflow-compute.exe --speech .\report.txt .\report.wav 1 kokoro_maple
.\textflow-compute.exe --model-verify kokoro-v1
.\textflow-compute.exe --speech .\report.txt .\british.wav 1 kokoro_v1_bf_emma
.\textflow-compute.exe --speech .\report.txt .\michael.wav 1 kokoro_v1_am_michael
```

## 先试一份轨道交通文件

随包的 `example.json` 和 `example.csv` 都取自同一批 18 条公开条文，包括《城市轨道交通运营管理规定》和《城市公共交通条例》各 9 条摘录。两份文件使用的正文范围和词表不同。先在解压目录打开 PowerShell，运行下面的命令。

```powershell
.\textflow-compute.exe --input example.json --export study
.\textflow-compute.exe --input example.csv --all --reports --export full-study --threads 6
```

第一条命令只统计条文，共保留 427 词次。每条的 `metadata.source_url` 可回查发布页。打开 `study\frequency_table.csv`，找到“轨道交通”，共 12 次、8 条。JSON 请求先把“城市轨道交通”保留为整词，再按本例的同义词规则归为“轨道交通”。在 `study\audit_table.csv` 搜 `synonym-01` 可找到 12 次替换，其中 T08 有 3 次。也可以打开 `filtered_documents.csv` 核对每条保留的词。

第二条命令读取 CSV，默认拼接“标题”和“摘要”，共保留 546 词次。标题包括文件名和条号，摘要列保存原条文。T01 至 T09 的文件名都含“轨道交通”。这次在 `full-study\frequency_table.csv` 中可查到 21 次、10 条。对照 T06 就能看到，有的词只出现在文件名里。第二条命令不会继承第一条请求的词表。要单独验证标题的影响，请固定词表后只改正文列。

打开 `full-study\report.html` 浏览摘要，完整数据在 `tables.xlsx`、CSV 和报告 JSON 中。图表在 `charts` 下分别保存为 PNG 和 SVG。独立图保留完整标签，分享时请单独检查文档标题与编号。

| 参数 | 行为 |
| --- | --- |
| `--input <文件>` | 读取一个本地文件。省略时读取标准输入中的一个 UTF-8 请求对象 |
| `--output <新文件.json>` | 只写完整 JSON。与 `--export` 互斥。二者都省略时将报告写到标准输出 |
| `--export <新目录>` | 输出完整报告 JSON 和非空表格的 CSV，向标准输出写摘要 |
| `--reports` | 与 `--export` 同用，增加工作簿、离线 HTML、可绘制的 PNG 和 SVG。HTML 每表展示前 12 条 |
| `--all` | 开启四类计数、文档相似度、特征词、关键词、机构共现、文档与关键词聚类、机构主题、审计和逐篇词项。主题模型和网络等需要在请求中单独配置 |
| `--threads N` | 1 到 32 的整数，受可用硬件线程数限制。命令行优先于环境变量 `TEXTFLOW_THREADS`。默认最多 16 个，小任务按需串行 |
| `--resources` | 单独运行，读取全机与当前进程的 CPU、内存及本次可用空间 |
| `--estimate` | 读取请求并校验输入，只输出预计峰值、运行建议和分项。可与 `--all`、`--embed`、`--threads` 同用，不启动推理或写入结果 |
| `--memory-reserve-mib N` | 给系统保留 N MiB 可用内存。正整数，优先于 `TEXTFLOW_MEMORY_RESERVE_MIB`。与 `--stdio` 同用时对每个请求检查 |
| `--stdio` | 常驻，逐行读写 JSON，可搭配 `--threads` 与显式 `--plugin`。语义参数写入每条请求 |
| `--help`、`--version` | 查看帮助、版本 |

运行前可以用 `.\textflow-compute.exe --input example.csv --estimate` 快速检查。`mode` 为 `blocked` 时可查看 `summary`、`advice` 和 `estimate.parts`。正式运行会重新检查，结果的 `resources` 字段记录当时的决定。[资源监控与内存预估](resources.md)给出预留公式、线程调整和复算示例。

## 用本机模型检索

在解压目录中运行。完整离线包已经包含下列示例指定的 BGE Small 中文 · INT8。默认新建的 Studio 向量节点使用同系列的 FP32 版，两者都能直接用。

```powershell
.\textflow-compute.exe --models
.\textflow-compute.exe --model-verify bge-small-zh-v1.5-int8
```

第一条列出本机状态。全新用户库中，完整包有 11 个模型的 `state` 为 `ready`、`bundled` 为 `true`，`path` 指向各自的内置目录。可选的 `ort-cpu-x64` 加速包可以保持 `missing`。第二条核对实际文件的 SHA-256。旧版或直接编译的程序若缺少模型，可执行 `.\textflow-compute.exe --model-import bge-small-zh-v1.5-int8 "D:\离线模型\bge-small-zh-v1.5-int8"`，将目录替换成实际位置。

校验通过后，连续运行两次同一份请求，观察哪些向量可以复用。

```powershell
.\textflow-compute.exe --input example-semantic.json --threads 6 --vector-cache .\vectors --reports --export study-1
.\textflow-compute.exe --input example-semantic.json --threads 6 --vector-cache .\vectors --export study-2
```

随包的 `example-semantic.json` 使用《中华人民共和国消费者权益保护法》2013 年修正文本的 63 条正文，检索“哪些条文提到七日内退货？”。在 `study-1\semantic_search.csv` 中核对 A25 和 A24。用随包 INT8 模型和原设置时，两条的融合分相同，语义排名与词面排名顺序相反。A54 也排在前面，原文有“退货”却没有“七日”。回到[原始条文](https://www.samr.gov.cn/zw/zfxxgk/fdzdgknr/fgs/art/2023/art_0a323e046fba43f0b6e9e977f1e8d5fc.html)核对每个条件，再判断该条是否回答了问题。

打开 `report.html` 和 `tables.xlsx` 查看主题与地图。若没有符合条件的重复文档对，可能不会生成 `semantic_duplicates.csv`。第二次计算复用向量，可在两份 `report.json` 中对比 `operations.semantic_embedding.details.batches` 的 `cache_hits`、`repeated` 与 `inferred`。`truncated` 记录超出模型或安全长度后交给上层拆分的条数。计数单位包括文档片段、查询和候选词。

对于没有配置语义任务的输入，可在命令行直接指定模型与查询，或只用 `--embed` 导出向量。

```powershell
.\textflow-compute.exe --input example.csv --embed bge-small-zh-v1.5-int8 --search "乘客需要什么乘车凭证？" --export matches
.\textflow-compute.exe --input example.csv --embed bge-small-zh-v1.5 --backend specialized --threads 6 --export cpu-vectors
```

- `--backend` 配合 `--embed` 使用。默认 `rten`，也可选 `rten_parallel`、`specialized`、`specialized_q8`、`specialized_gpu` 或 `ort`。已有请求直接设置 `options.semantic.backend`。[Vulkan GPU](semantic.md#vulkan-gpu) 需兼容的 Windows x64 驱动。专用 CPU 和 GPU 采用不同的计算和量化方式，建议在同一批材料上[比较速度与结果](cpu-inference.md)。
- `--all` 不会选择或下载模型。模型管理命令单独执行。`--model-import <ID> <文件夹>` 离线导入，`--model-install <ID>` 联网下载，均写入用户库。用户库中的同名副本优先，`--model-remove <ID>` 只移除该副本，移除后恢复使用同名内置模型。`TEXTFLOW_MODEL_DIR` 只指定用户库的绝对路径。安装来源和加速包见[模型中心](model-center.md)。
- `--vector-cache <目录>` 仅与一次性语义查询同用，首次运行会建立 `textflow-vectors-v1.sqlite`。目录请按数据权限隔离。默认每个缓存数据库最多 1,024 MiB，可用 `TEXTFLOW_VECTOR_CACHE_MIB` 更改上限或设为 0 停用。省略 `--vector-cache` 后不使用该磁盘缓存。常驻 `--stdio` 可在 `query.options.semantic` 中声明模型，无需将整个模型数据放入请求。
- 复算已保存的请求时保留 `model_versions`。它固定文件内容和处理约定。新建配置时可省略，程序在编译时绑定。已有 `options.semantic` 的请求请直接修改副本，不能再叠加 `--embed`。
- DirectML 已退役。请在请求副本中手动改选引擎。旧 `ort-directml-x64` 版本锁会触发错误，使用 ORT CPU 请先安装 `ort-cpu-x64` 并按[迁移步骤](model-center.md#旧引擎和版本锁迁移)核对新摘要。示例为 `textflow-compute.exe --input example.csv --embed bge-small-zh-v1.5 --backend ort --export ort-study`。

### 配置语义操作

以下对象放入 `options.semantic`。它按文档检索并启用 BM25 融合。更多开关组合可直接查看随包示例。

```json
{
  "embedding": {"model": "bge-small-zh-v1.5-int8", "source": "original", "unit": "document", "window_chars": 320, "export_vectors": false},
  "analysis": {"search": true, "hybrid": true, "top_k": 5},
  "query": "哪些条文提到七日内退货？",
  "backend": "rten",
  "batch_size": 16
}
```

| 字段 | 含义 |
| --- | --- |
| `embedding` | `source` 选择 `original`、`title_body` 或 `terms`。`unit` 选择 `document`、`paragraph` 或 `sentence`。过滤后的词项按文档处理。窗口 32 至 2,048 字符。直接请求默认导出完整向量，设置 `export_vectors: false` 只保留编号与摘要信息 |
| `analysis` | `neighbors`、`duplicates`、`search`、`hybrid`、`clusters`、`topics`、`keywords` 分别控制近邻、去重、检索、词项融合、聚类、主题和关键词。`projection` 可选 `none`、`pca` 或 `umap`，`index` 可选 `auto`、`exact` 或 `hnsw`。详见[方法与复核](semantic-algorithms.md) |
| `analysis.keyword_method` | 设 `analysis.keywords=true` 后可选 `keybert`（默认）或 `embedrank`。每个单元保留 `keyword_k` 个结果，默认 5，候选上限 `candidate_limit` 默认 16。`mmr` 默认关闭，启用后 `mmr_lambda` 在 0 至 1 间控制相关性权重，默认 0.7。参照[语义关键词算例](semantic-algorithms.md#语义关键词) |
| `query`、`rerank` | 开启 `search` 时提供 1 至 384 字的查询，`rerank: true` 还需要本地重排模型 |
| `research` | 指定 `kind_field`、`discipline_field` 和 `options`。需要文档向量。参照[研究趋势与关联](semantic-research.md)准备元数据 |
| `sentiment`、`ner`、`labels`、`stance` | 前两项分别为情感和实体开关。`labels` 为 2 到 32 个互不重复的类别，各不超过 60 字。`stance` 为不超过 160 字的陈述。以上任务可独立于 `embedding` 使用 |
| `backend`、`batch_size` | 默认 `rten`，可选 `rten_parallel`、`specialized`、`specialized_q8`、`specialized_gpu`、`ort`。每批上限为 1 至 64 条，默认 16 条，实际批量还受输入长度影响 |

## 从 Studio 复算

在“运行记录”找到本机计算的运行编号，打开项目目录，选择 `runs\<运行编号>\request.json.gz`。请将下例中的路径换成实际位置。旧运行如果没有保存这份请求快照，仍可查看已保留的历史结果，不能单凭日志重建完整请求。

```powershell
.\textflow-compute.exe --input ".\runs\run-示例\request.json.gz" --output replay.json --threads 1
```

重放时保留原有选项，避免额外指定 `--all`。核对 `input_sha256` 和 `tables`。同版本的桌面与命令行对相同请求应给出相同输入摘要和结果表。计时、线程数、缓存信息可能不同。输入摘要依据请求的规范化 JSON 计算。它不能单独证明算法版本和结果相同。

复算压缩快照时会检查 gzip 校验和及 JSON 末尾，遇到截断、错误的校验值或额外数据会报错。压缩请求与单次标准输入先缓冲最多 16 MiB 的解压后内容，超过时使用带缓冲的流式解析。该阈值只限制这一步的前缀缓冲，语料、词表和输出仍需内存。结构化 JSON 文件直接解码为请求，文件顶部的重复请求字段会报错。

快照包含选定的原文、元数据、当时启用的词表和运行参数。它可以离开项目单独使用，请按原始数据要求保管。CLI 的 `--reports` 汇总所有非空结果，Studio 的输出节点则按各自的连线选择表格和文件名。

## 组织自己的数据

- TXT 一文件一篇文档。TXT、CSV、TSV 与逐行 JSONL 支持 UTF-8、带 BOM 的 UTF-16 和自动回退的 GB18030。CSV 和 TSV 默认首条记录是列名，自动判断逗号、制表符、分号或竖线，支持 Excel 分隔符声明。XLS 和 XLSX 读取第一张工作表。手动指定编码、分隔符、工作表和表头时请先用 Studio 预览。
- 独立命令的 JSON 文件使用 UTF-8，可带 BOM。除分析请求外也可以用对象数组、单条记录或等长的列数组。
- 表格正文列识别 `raw_text`、`abstract`、`content`、`text`、`正文`、`摘要`、`AB`、`summary`。标题 `title` 或 `标题` 与正文不同时会拼到正文之前。可附加 `doc_id`、`year`、`source`、`institution`，也识别编号、年份、来源和机构。缺少编号时按行生成，重复编号会报错。
- 需要自定义映射、多文件合并时可以先在 Studio 完成导入。要精确控制正文、词表、阈值或已有分词，使用 `example.json` 所示的请求结构。请求中 `documents` 是文档数组，`doc_id` 是唯一非空字符串。`title` 单独保留，只有 `raw_text` 参与分词。年份缺失的文档仍参与其他统计。

| `stage` | 每篇文档的输入 | 处理范围 |
| --- | --- | --- |
| `raw`（默认） | `raw_text` 字符串 | 清洗、规范化、分词、词典、过滤和分析 |
| `tokens` | `tokens` 字符串数组 | 词典映射、过滤和分析 |
| `filtered` | `filtered_tokens` 字符串数组 | 直接统计提供的词项，跳过清洗、词典和词频过滤 |

## 规则与参数

`rules` 中每条规则包含 `kind`、`source`，可选 `id`、`target`、`enabled`。可用类型为 `regex_rules`、`phrase_lexicon`、`custom_lexicon`、`exclusion_terms`、`standard_terms`、`synonym_map`、`near_synonym_map`、`stopwords`。禁用的规则不参与处理。普通正则优先使用 Rust regex，环视、反向引用与分组替换见[正则示例及限制](regex.md)。

先删除排除词，接着按标准词、同义词、近义词顺序匹配。同类同词去重后，`conflict_resolution` 取 `priority` 时按实际载入顺序选择末条不同的映射，取 `first_match` 时选择首条。显式设置 `check_rewritten_stopwords` 可以独立选择是否对改写结果继续查停用词。未提供该字段的 Compute 请求沿用原来两种组合，分别为继续检查和跳过检查。未命中映射的词仍按停用词开关处理。审计位置从 0 起算，词典命中对应输入词序，词性过滤对应映射后的词序。

下表列出常用 `options`。未指定时采用默认值。

| 选项 | 默认 | 作用 |
| --- | --- | --- |
| `language_mode` | `mixed` | `auto` 与 `mixed` 都处理中文及拉丁词项，`zh` 和 `en` 分别只取中文或英文，保留数字和受保护短语 |
| `convert_traditional_to_simplified` | false | 使用 [zhhz](https://docs.rs/zhhz/0.8.2/zhhz/) 内置的 OpenCC T2s 词组和字符数据 |
| `min_token_length`、`min_term_frequency` | 2、1 | 过滤时的最小词长和全库词频 |
| `filter_numeric_tokens`、`filter_by_pos` | false | 分别排除纯数字，或按 jieba-rs 中文词性排除介词、连词、助词、语气词、代词、叹词和拟声词。词性过滤对单个词判断，不作句法分析 |
| `enable_ngrams` | false | 按分词后相邻位置追加不重复的组合，`ngram_min` 和 `ngram_max` 均为 2 至 5。从 `raw` 开始并保留词序时，[七种新算法](yake.md)和文档级 EmbedRank 会跳过追加项。其他分支保留，可能包含跨标点组合 |
| `keep_original_order` | true | 关闭时在组合词生成后按词项排序，会影响窗口共现 |
| `frequency`、`term_document`、`term_year`、`cooccurrence` | true | 词频、词项文档、词项年份、共现四种计数。可独立关闭 |
| `cooccurrence_window`、`min_cooccurrence` | 5、2 | 向后滑窗大小为 1 至 128，词对保留次数为正整数 |
| `similarity`、`min_similarity`、`similarity_top_k` | false、0.2、200 | 按未取整分数过滤相似文档对，再保留全局前 K 对 |
| `similarity_method` | `cosine` | 稀疏 TF-IDF 余弦，或用 `jaccard`、`dice` 按去重词集计算 |
| `feature_terms`、`feature_term_count` | false、null | 选择特征词，null 表示不限数量 |
| `keywords`、`top_k_per_doc`、`top_k_project` | false、10、100 | 提取每篇及项目级关键词 |
| `keyword_method` | `tfidf` | 还可选 `yake`、`rake`、`textrank`、`positionrank`、`topicrank`、`multipartiterank`、`c_value`、`nc_value` 或 `auto`。见[选算法和自动阈值](yake.md) |
| `table_steps` | 空 | 可将结果表交给显式加载的 [Wasm 插件](wasm.md)。`--plugin-info` 读取清单，`--plugin` 选择模块 |
| `document_clusters`、`keyword_clusters`、`cluster_k` | false、false、4 | 球面 K 均值，1 至 32 组。零向量和重复方向可能减少实际组数 |
| `institution_keywords`、`institution_topics` | false | 按机构统计关键词及主题 |
| `audit`、`include_tokens` | true、false | 生成规则命中记录、逐篇分词与短语命中 |

共现统计在每个起点取一个向后窗口，包括文末的短窗口。同一窗口内每对词只算一次，同频词对按首次遇到的顺序保留。CSV 带 UTF-8 BOM，对可能触发电子表格公式的文本加单引号。原值以 JSON 为准。年度表、网络与机构分析依赖相应输入，缺少数据时可能为空。

### 让词频表只列出多篇文档里出现的词

把下面的请求保存为 `frequency.json`，运行 `.\textflow-compute.exe --input frequency.json --output result.json`。

```json
{
  "stage": "filtered",
  "documents": [
    {"doc_id":"A","filtered_tokens":["solar","solar","wind"]},
    {"doc_id":"B","filtered_tokens":["wind","storage"]}
  ],
  "options": {
    "frequency": true,
    "tuning": {"frequency_min_df":2,"frequency_sort":"coverage"}
  }
}
```

`solar` 和 `wind` 都出现 2 次，只有 `wind` 跨了两篇。因此 `tables.frequency_table` 只保留 `wind`，`tf=2`、`df=2`，占全部 5 个词次的 40%。`solar` 仍在 `tables.term_document_table` 中，文档 A 的计数是 2。

`options.tuning` 用于调整单项分析。`frequency_min_df` 是词频表的最低文档数，`frequency_min_tf` 是最低总词频，均默认为 1。`frequency_sort` 可按总词频（`total`）、覆盖文档数（`coverage`）或平均频次（`average`）排序。若要在所有下游分析前过滤词项，从原文或分词结果开始，在过滤步骤设置 `min_document_frequency` 或 `min_term_frequency`。详见[节点参数与结果](workflow-parameters.md#词频词对和年份)和[可用字段定义](../crates/textflow-compute/src/tuning.rs)。

### 同时提取关键词和比较文档

下面的请求可保存为 `terms-and-pairs.json`。运行 `.\textflow-compute.exe --input terms-and-pairs.json --export terms-and-pairs --reports`。前两篇有共同的 `solar` 和 `energy`，其中第一篇的 `solar` 虽然重复，计算词集时只算一个。

```json
{
  "stage": "filtered",
  "documents": [
    {"doc_id":"A", "raw_text":"Solar energy. Solar.", "filtered_tokens":["solar","energy","solar"]},
    {"doc_id":"B", "raw_text":"Solar energy storage.", "filtered_tokens":["solar","energy","storage"]}
  ],
  "options": {
    "keywords":true, "keyword_method":"c_value",
    "similarity":true, "similarity_method":"jaccard", "min_similarity":0.6
  }
}
```

- `keyword_result.csv` 给出单篇及全库术语。可替换为[图排序](keywords-graph.md)或[其他术语方法](keywords-terms.md)。保留 `raw_text` 和原词序可帮助新增的短语算法识别已删掉的句号。
- `similarity_table.csv` 的 Jaccard 为交集除以并集，即 `2 / 3 = 0.666667`。改用 Dice 得 `2 × 2 / (2 + 3) = 0.8`。两者在取整前的排序一致，可按 `Dice = 2 × Jaccard / (1 + Jaccard)` 换算阈值。TF-IDF 余弦还考虑词频、跨篇稀有度与向量方向。
- 三种方法共用稀疏词项空间，词项内部按空白拆分，启用特征筛选时只看保留维度。只要语料中有词项，与空集比较得 0，包括两个空集。整个语料没有词项时返回空表。每对文档只算一次，先按阈值筛选，再按六位小数和文档编号确定名次。它们与本机模型的语义余弦分别出表。

### 增加主题模型和词项网络

将以下字段合并到请求的 `options` 对象中。主题算法可选 `nmf` 或 `lda`。网络来自共现关系，不能用来证明引证方向。大量节点时可降低 `max_edges` 以控制图计算成本。

```json
{
  "topic_model": {"topic_algorithm":"nmf", "topic_model_k":4, "top_terms_per_topic":6},
  "network": {
    "min_edge_weight":2,
    "max_edges":1000,
    "graph_metrics":true,
    "community_method":"greedy_modularity",
    "link_prediction_top_n":50
  }
}
```

更复杂的分支、聚焦词、分组比较、阈值和复核条件可在 Studio 中配置，使用保存的请求复算。多组分析会在 `options.analysis_passes` 保存附加组的参数与输出绑定。它们共享主请求的语料、规则和准备步骤，每张表都有自己的结果名，例如 `cooccurrence_table__2`。分支不能继续嵌套或覆盖已有表。参见[原生执行计划](native-engine.md)。

### 复算多个文本处理路径

同一份规则可供多条路径使用。在每条路径（含主路径）的 options 中，省略 `dictionary_spans` 使用整个条目池，空数组表示不取词条。`[{"start":0,"end":2},{"start":5,"end":6}]` 选中下标 0、1 和 5。下标从 0 开始，每段包含起点，终点不计入。空段、倒序、重叠、越界都不能执行。共享同一分词结果的分析轮次须使用相同范围。Studio 合并连续范围，压缩索引及展开至各路径和轮次的范围总数分别不得超过 1,048,576。

分词前的正则、词典加载、短语保护和后续改写都受选择范围及开关约束。多路运行的 `text_routes` 分别记载启用规则数量。按范围取值时还记录所选规则的 SHA-256。仅相邻路径的编辑导致下标平移时，本路径内容和顺序相同便可沿用分析缓存。请求整体的校验仍涵盖完整条目池和各条路径的范围。

在原文输入上设置 `options.include_tokens` 为 `true`，通过 `options.text_routes` 追加处理路径。每条路径的 `options` 是一份独立配置，省略的字段使用默认值。各路径共享有序的 `rules` 条目池，分别决定采用的范围。`steps` 给新增步骤分配唯一编号。输出绑定中的 `local` 指向路径内的分析序号，`ordinal` 决定本次输出表的全局编号。路径可以包含 `analysis_passes`。所有跨表操作统一放在主请求 `table_steps` 中。

```json
{
  "documents": [
    {"doc_id": "A", "raw_text": "red red blue"},
    {"doc_id": "B", "raw_text": "red green blue"}
  ],
  "options": {
    "include_tokens": true,
    "text_routes": [{
      "name": "最小词频 3",
      "steps": {"filter_terms": "strict"},
      "options": {
        "include_tokens": true, "min_term_frequency": 3,
        "term_document": false, "term_year": false, "cooccurrence": false
      },
      "outputs": [{
        "local": 1,
        "binding": {"operator": "frequency_statistics", "node_id": "freq2", "ordinal": 2, "label": "过滤后词频"}
      }]
    }]
  }
}
```

第一张表 `frequency_table` 包含三个词，`frequency_table__2` 只保留出现三次的 red。第二条路径的 `filtered_documents__2` 可用于独立追溯。计算时若能直接共用过滤前的词项，`routes[1].shared_from` 为 1。更多条件见[内存复用和计数核对](native-engine.md)。

## 通过标准输入集成

以 `--stdio` 启动，每行一个 JSON 对象，包含 `id` 和 `query`。写完一行刷新输入。收到同一 `id` 的 `result` 或 `error` 后可继续提交。无法解析的输入行会返回空编号的错误，关闭输入结束进程。

```json
{"id":1,"query":{"stage":"filtered","documents":[{"doc_id":"a","filtered_tokens":["city","river","city"]}]}}
```

报告包含引擎版本、输入摘要、选项、并发度、执行批次、文档数、词项数、分析计时和结果表。`duration_ms` 不含文件读写、命令行传输和请求解码。批量任务可关闭不用的表，或持久化原始请求和完整 JSON 以便追溯。

## 多次查询共用词表

持续运行同一个 `--stdio` 进程。下面四行可按顺序输入。第一行加载停用词 the，第二行用它统计一篇短文，第三行释放词表，第四行再用普通请求统计相同的短文。第二次统计会保留 the。

```jsonl
{"id":1,"bind_rules":[{"kind":"stopwords","id":"s1","source":"the"}]}
{"id":2,"rules_sha256":"12e09f4ac85d77ccc1af912e2698750078ea738f70bba6d70c252d9e57088d38","query":{"documents":[{"doc_id":"A","raw_text":"the city and the river"}]}}
{"id":3,"clear_rules":true}
{"id":4,"query":{"documents":[{"doc_id":"A","raw_text":"the city and the river"}]}}
```

- 程序接入时，从第一行回复中取 `rules_sha256` 和 `rule_count`。摘要按完整的规则与默认值计算。示例中的值只适用于示例词表。每条消息只发送一个操作。
- 每个进程只保存一套绑定的规则。新绑定成功后会取代前一套。未绑定、摘要不匹配、引用时同时发送非空 `query.rules` 都会返回错误。普通 `query` 沿用请求自身的规则或空词表。
- 与每次携带完整规则的查询相比，返回的 `input_sha256` 和分析结果相同。绑定在内存中保留规则和最多 16 MiB 的规范 JSON 副本。若编译索引可复用，`batches` 中可见 `reused_rule_program`。这项标记与文档命中无关。没有文档或结果缓存。
- 在 Rust 项目里，使用 `textflow_compute::RuleSession::new(rules)` 创建同类会话。调用 `session.analyze(query)` 时让 `query.rules` 为空。需要反馈与停止时使用 `analyze_cancellable`。不需要共享词表的调用可继续使用 `textflow_compute::analyze`。
