# 三个参考项目的 NASA 题录来源

三个项目共用 **480 条不同的公开题录**，来自 [NASA STI Compliance and Distribution Services 的 NTRS 资料库](https://sti.nasa.gov/harvesting-data-from-ntrs/)。TextFlow 使用英文原题作为分析文本。题名、发表年、署名机构和出处已经保存在项目中，断网也能核对内容、运行流程和导出结果。原文链接供联网复核。

## 先核对一条记录

在语料中找到下表的编号。去掉 `NTRS-` 前缀，余下的数字对应 NASA 页面上的 Document ID。年份请查看 Publication Date，资料库收录日期 Date Acquired 可能晚很多年。

| 项目 | 可直接核对的题录 | 在题名里看什么 |
| --- | --- | --- |
| 01 · NASA 光学会议论文 | [NTRS-19930018521](https://ntrs.nasa.gov/citations/19930018521) · 1990 年 · NASA Langley Research Center | 原题 *Optical Disk Technology Spaceflight Optical Disk Recorder (SODR)* 中有两处 Optical。这一篇可给词频贡献两次，给文档频率贡献一篇。 |
| 02 · NASA 光学专利 | [NTRS-19850021437](https://ntrs.nasa.gov/citations/19850021437) · 1985 年 · JPL | 原题 *Optical fiber coupling method and apparatus* 包含 method 和 apparatus。页面上美国专利号为 US-PATENT-4,523,810，项目中记作 `US4523810`。 |
| 03 · NASA 光学论文与专利 | [NTRS-19930018521](https://ntrs.nasa.gov/citations/19930018521) 和 [NTRS-19900014834](https://ntrs.nasa.gov/citations/19900014834) | 一篇会议论文和一项专利均在 1990 年发表，首位署名人的单位同为 NASA Langley Research Center，题名都含 optical。 |

项目 03 的前五条还包括 [NTRS-19900017837](https://ntrs.nasa.gov/citations/19900017837)、[NTRS-19910005043](https://ntrs.nasa.gov/citations/19910005043) 和 [NTRS-19900018966](https://ntrs.nasa.gov/citations/19900018966)。这五条的机构、年份相同，原题都含 optical。**机构关键词表只统计单篇关键词中入选的词**。默认每篇取前 6 个词时，optical 在 19930018521 排第 4，在 19900017837 排第 6，在 19910005043 排第 5。将每篇上限改为 4 后，只有第一条的 optical 保留，机构表中该词的计数从 3 降到 1。

## 数据范围与抽样

2026 年 12 月 29 日通过 NTRS OpenAPI 取得题录，并逐一按编号复核详情。发表年份从 1973 年至 2004 年。论文按资料库的 `Conference Paper` 类型检索 optical 和 laser，专利取 `Other - Patent` 类型并要求能提取美国专利号。筛选包含光学、激光、光纤、成像、光谱、摄影和相关仪器术语的题名，保留首位署名记录有 NASA 或喷气推进实验室机构名称的条目。各组按编号和题名去重，专利号也不重复。

| 项目 | 本地语料 | 默认运行的抽样量 | 随机种子 | 聚焦词数量上限 |
| --- | --- | ---: | ---: | ---: |
| 01 | 240 篇会议论文 | 180 | 202601 | 8 |
| 02 | 240 项美国专利 | 180 | 202602 | 80 |
| 03 | 180 篇会议论文和 180 项美国专利 | 260 | 202603 | 60 |

项目 03 复用前两个项目的记录。构建时先保留上述五条，再用固定种子从每类其余题录中不放回抽取，补足每类 180 条。运行时，普通的“语料抽样”节点从混合后的 360 条中抽取 260 条。两次抽样含义不同。三个项目均使用原有的 34 个节点和标准词典，未额外添加项目词条。聚焦词上限决定哪些词参与共现计算，短题名在过窄的词表下会丢掉可供比较的词对。

样本按题名和机构有意筛选，光学术语在这里自然更常见。题录覆盖一段历史时期，频次和机构排名只能解释这批资料，不能推断 NASA 全部研发成果、全球技术趋势或专利权归属。

## 字段与使用范围

| TextFlow 字段 | 来源与处理 |
| --- | --- |
| `doc_id`、`id`、`ntrs_id`、`source_url` | NTRS 的 `id`。前两项加上 `NTRS-`，后两项保存原编号和该题录的公开链接。 |
| `title`、`raw_text` | 均逐字保留 `title`。不翻译题名，不拼接摘要。大小写转换等清洗在工作流运行时发生。 |
| `year`、`publication_date` | 取 `publications[0].publicationDate` 的年份和日期。年份以题录为准，不能从编号前四位推断。 |
| `institution`、`institution_role` | 取 `authorAffiliations[0].meta.organization.name`，要求 `sequence = 0`。仅代表首位署名人的所属机构。保留 JPL、Jet Propulsion Lab. 等原始写法，未合并别名。 |
| `category_or_tag`、`sti_type` | 第一个 `subjectCategories` 类别和原始 `stiTypeDetails`。 |
| `source`、`source_profile` | 中文来源标签和导入标识 `ntrs-paper` 或 `ntrs-patent`，由题录类型映射。 |
| `patent_number` | 仅专利保留，从 `copyright.patent` 中的美国专利号移除逗号和分隔符，保留 US 前缀。 |
| `distribution`、`copyright` | 原公开级别和 `copyright.determinationType`。编号、链接和这些补充字段保存在项目的附加元数据中。 |

只采用状态为 `CURATED`、分发级别为 `PUBLIC`、出口管制标志为 `NO`、使用判定为 `GOV_PUBLIC_USE_PERMITTED` 的题录。另检查版权声明、出版方、承包商、作者及第三方材料标记均为否。随包只保留题名及必要的事实字段，不收录署名人姓名、联系方式、摘要、PDF、图件或其他附件。

NASA 允许通过 [NTRS OpenAPI 采集公开元数据](https://sti.nasa.gov/harvesting-data-from-ntrs/)，并要求注明数据来源。其他材料可能有各自的权利限制，详见 [NASA STI 版权与使用条款](https://sti.nasa.gov/disclaimers/)及[美国版权局对标题的说明](https://www.copyright.gov/help/faq/faq-protect.html)。这里的来源标注不表示 NASA 为 TextFlow 背书。

## 离线检查与重建

维护者可在仓库根目录使用 [scripts/reference_data.py](../scripts/reference_data.py)。生成器使用 Python 3.11 及以上版本的标准库，桌面版无需安装 Python。脚本固定了 480 个编号、顺序和投影字段的 SHA-256，避免搜索排序变化影响复现。

```powershell
# 离线核对三份 seed.db、元数据、流程配置和还原后的八张表
python scripts/reference_data.py

# 把四份题录投影另存到新目录，用普通 JSON 导入即可检查字段
python scripts/reference_data.py --export-json ./ntrs-export

# 按固定编号重新读取 NASA 详情，逐项检查原始来源，不写入工作区
python scripts/reference_data.py --online
```

如需重建，可运行 `python scripts/reference_data.py --from-json ./ntrs-export --rebuild`。脚本从前两个项目的投影重新选出混合项目，更新三份 `seed.db` 和 `resources/teaching-checksums.json`。也可以用 `--online --rebuild` 从公开来源重建。来源字段或公开状态变化时校验会终止，应先核对变化再决定是否修订数据。

这批资源的 `source_set` 为 `nasa-ntrs-public`，修订号为 9。只有首次建立项目目录时才会装入内置项目。已经存在的个人项目、旧版示例和历史结果保持原样。
