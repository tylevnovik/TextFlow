# 实验、反例与证据边界

[总览](README.md) · [运行账本](cases.csv) · [43 张自定义图](graph-cases.csv) · [产物指纹](artifacts.csv) · [文档覆盖](coverage.csv) · [回放帧](frames.csv)

## 版本和方法

2026-12-30，Windows，0.4.6，提交 `354b666a70c0ebb4504bffbd4c2384a052dff64a`。工作区起始为干净状态。用该提交的源码副本构造临时 Rust 探针，正式仓库没有改动引擎。读取原工作区 resources，发行包目录文件 native-catalog.json 与源码逐字节相同。发行包 Compute 和推理进程用隔离用户库，运行时目录来自 GetNodeCatalog。实验不读用户项目。临时探针、原始调查答复、评论、模型和完整工作区未写入本报告。

- **Studio 核心实际执行**　调用 Config::for_workspace、Session、LoadWorkspace、OpenProject、SaveProject、RunWorkflow，先 inspect_workflow，再读结果、执行计划和 SQLite 全表。三个基线项目、43 个自定义图状态、49 项连通图和一项元数据变化。43 个中 33 次成功、9 次预检拒绝、1 次运行拒绝。自定义图不等于在 GUI 内逐项手工绘制。
- **独立 Compute**　9 份成功结构化请求和一次外表回送失败，另有 6 次计算边界回归。研究任务使用 `textflow-compute.exe --input <请求> --export <新目录> --reports --threads 4`，RTen CPU。报告和 CSV 按记录解析，不能按肉眼看到的预览行数计数。输入 SHA 和各表行数在账本中。不同层的毫秒字段范围不同，不能横比运行快慢。
- **GPUI**　实际运行 [smoke-native.ps1](../../scripts/smoke-native.ps1)，分别为 NodeLibraryOnly、PortsOnly、NodesOnly、RoutesOnly、SemanticOnly、ExtensionsOnly、TopicsOnly 和默认完整场景，传入本地 0.4.6 包的 ApplicationRoot。实际 GUI 为 pinned toolchain 的 debug capture 可执行程序配发行资源。八组均有 verified.txt 并通过脚本，截图分别 57、19、31、27、36、15、15、201 张，共 401 张。对帧做尺寸与摘要登记，人工抽查见[界面走查](product.md)，非逐像素验收，也没有对每个研究任务逐一做端到端 GUI 重演。
- **常规验证**　bun run lint 成功。bun run test:desktop 各组共 1,171 通过，41 忽略。工作流套件初次把可选模型来源指向整个 bundled-models，两个 InstallModel 用例失败。按[开发说明](../development.md)改指向其中的 bge-small-zh-v1.5-int8 单模型目录，bun run test:workflows 全部 33 项通过，包含真实模型、旧图迁移、空项目和插件。两套测试存在忽略项与补跑关系，不将数字相加作为独立覆盖率。
- **源码覆盖**　[scope.csv](scope.csv) 对应用、工作区 crate、插件、发行工具、脚本、文档及资源下 624 份 rs/ps1/mjs/toml/md/json 文本建立逐文件索引，包含文件指纹与标识命中。共 233,821 行（以新增审查入口之前的基线计），排除本报告、生成目录和退役代码。按调用链精读关键路径并对照执行。文本扫描不等于逐行人工审阅，枚举命中也不等于功能测试。没有重跑安装器、macOS、所有硬件后端和全部参数组合。

## 真实任务与前后路径

### A　论文关键词、网络、主题变化

[公开 NTRS 题录与处理方式](../reference-data.md)。会议论文 240 篇，原流程抽 180，输出关键词 1,035 行，词年 1,091 行，图 17 点 17 边，NMF 四主题。关键词表混合逐篇和项目，行数不是词种数。另建 240 篇不抽样的分支，分别连接词频、关键词、聚类和两种 PNG。词频 838 种。两条最小词长分支在 `long-route` 分别得 838 与 127 行，核查同一篇的两个过滤预览和分支表，首篇分别保留 8 和 1 项。多路样本没有观察到串用。

当前能查看词年、主题和运行对照，但不同年度独立重训的局部主题编号没有自然连续含义。建议“统一语料范围→词集合→共现边→图分析”，并行“固定主题拟合→成员表×文档年份→按年聚合→趋势”。若要求逐年重训，则先出主题匹配、未匹配和证据表，再显示演变。固定空间份额与主题自身变化分开报告。

### B　专利技术聚类、关联与机构比较

专利 240 篇抽 180 篇，词频与技术指标各 249 行，网络 107 点 358 边，机构主题 146 行。独立全表反查发现 NTRS-19780005931 有过滤记录但没有保留词，聚类和 LDA 主题各 179 行。混合 360 抽 260，另有 NTRS-19740005323 同样为空。三项目 filtered_documents、clustering_result、document_topic_table 按 ID 取差，均与空词集合完全相同，见 [coverage.csv](coverage.csv)。只验证到空词阶段，没有把具体删除原因猜作停用词。

**额外对照**　混合归档的 request.json.gz 中按原序各取 24 篇专利、会议论文，将 category_or_tag 映射为 discipline，缺值填 unknown。使用 multilingual-e5-small，研究参数 top_k=3、min_similarity=0.3、prior_limit=128、cluster_k=4。开启重复检测、关键词、混合检索和重排，查询 laser optics。两次检索和重排均 5 条。首次用 source，第二次保持原文和来源，在 metadata 增加 research_kind=paper/patent 并重绑。两次的 5 张公共研究表分别为新颖 48、学科 57、机构 24、新兴 7、漂移 19。第二次增加转移 42、融合 14、路径 14、覆盖差 1。字段识别影响可计算性，不能据 0 行断言没有技术联系。样本是英文题名和受限机构字段，不能外推真实机构能力或因果关系。

建议“多源映射→预检类型和年份→向量→可替换分组→研究模块”，并行生成机构×成员表和热图。先公布缺失报告和计算口径。保留旧技术得分公式版本。

### C　评论清洗、情感和主题

[ChnSentiCorp 酒店评论 CSV](https://github.com/SophonPlus/ChineseNlpCorpus/blob/master/datasets/ChnSentiCorp_htl_all/ChnSentiCorp_htl_all.csv) 按原序取标注 1、0 各前 12 条，长度 38–108 字符，排除连续五位及以上数字。数据行从 1 开始，选中 1、3、6、7、10、13、14、15、18、20、21、23、5324、5328、5329、5331、5334、5341、5345、5349、5352、5357、5359、5362。只保存行号和汇总，原 CSV SHA256 为 `1d414b9c65caf3a836abdb4efded621968502ad3338e1a9d885ae131c86083f0`。

`review` 开启 HTML 和 URL 清洗、保留词项、频次、三主题 NMF、情感、BGE 小型 INT8、三组语义聚类、PCA、近邻和最小主题大小 2 的语义主题。24 行过滤结果、377 个词、24 行情感，模型 11 正 13 负，24 行语义主题分配、10 行代表词。分类默认入口有自己的原文选择，连在词项之后不保证所见文本相同。未把数量近似当作准确率。

目标“文本修订→并行词项与原文模型分支→按文档 ID、文本版本和主题成员连接→按主题聚合情感→证据抽查”。分类输入另显实际摘要，文本已去隐私而模型仍读原文时应当警告。

### D　开放题分类、编码与统计

取 [Go 2024 H1 官方问卷报告](https://go.dev/blog/survey2024-h1-results)中的公开引语，HTML 的第 4–12 个 blockquote，去掉署名 span、标签并合并空白。前三段是同一条长回答，未拆成三人。保留九个已公开摘录用于流程验证，包含不同问题，不能代替完整问卷或估计总体比例。页面本次 SHA256 为 `5b0889fd49ecbb5069af796c70d151822639fa010aa80b1ce87ef59c435dcc6d`。

`survey` 候选为 performance and deployment、learning resources、language ecosystem。最高分对应 5/4/0，最低置信度 0.6 后 8 条待确认，仅 1 条放行。另用 `ner` 和 `ner2` 核对共享分类与实体路径。包内 8 条法律请求取样没有产生非空实体 CSV，18 条[机构材料](../workshop-sources.md)题文拼接后 71 条提及。实体提及数不能当机构数。

目标“题目和回答键→标签集版本→预测分→阈值裁决→复核快照→分题频数与分歧”。真实任务需把题目、答复、编码者和多选基数分开，只有独立真值才能画混淆矩阵。当前不能直接从复核队列得到通用可连的人工标签端口。

### E　多源合并、去重、分组和对照

混合项目实际包含两类资料，24+24 的研究对照见 B。另用 `merge` 在 C 的 24 条上追加第一条的异号、异组副本作为受控碰撞。使用原标注分组以核查数据流，不用于模型输入推断。raw_text 精确去重，keep_first，25→24，组 0 为基线、组 1 为比较组，各 12 篇，组间表 602 行。此项是人为重复的验证用例，不是新自然样本。`two-source` 阻止同图两次放项目语料源，现有合并为项目内分支汇合。

目标“来源 A+B → 各自字段映射与命名空间→追加→冲突组→保留映射→分层取样→组间计数与显著性”。保留删除项来源和去重前后组权重。

### F　表示、聚类与参数实验

在相同 240 篇论文、同一分词过滤路径，三种权重乘两个 k。evaluation_space=tfidf、欧氏距离、两次稳定性重启，实录原表示均 838 维。表中指标来自总体行。

|权重|k|轮廓系数|稳定性 ARI|
|---|---:|---:|---:|
|TF-IDF|3|0.005212|0.043410|
|TF-IDF|5|0.006168|0.098599|
|二值|3|0.040356|0.799576|
|二值|5|0.029030|0.520633|
|平方根|3|0.006354|0.011017|
|平方根|5|0.012583|0.302056|

另在 24 条评论分别用 BGE 小型 INT8 和 multilingual-e5-small 做球面聚类，k=3，大小依次 13/8/3 和 18/5/1。前者另算 PCA、后者另算 UMAP，仅用于展示。组号不能逐号相减。两个稠密模型都走球面聚类，未将不同向量冒充不同算法。NMF、LDA、密度主题和不同图社区有各自任务，不能替代同一矩阵上的可切换文档聚类算法。`semantic-evaluate` 强制接入被拒。因此不能在当前节点内完成同一评估器下的跨表示、跨文档聚类方法全因子对照。

目标“共享样本→不同表示→统一聚类接口→成员对齐→按相同评估空间和多种种子比较”。两次重启只证明控制生效，不足以宣布最佳模型。

### G　外部结果的二次分析

把 `multi` 的 377 行频次 CSV 当作独立来源重新读入。包括 term、tf、df、ratio 等，无正文。Compute 报缺正文类列。检查 Studio 目录，只有项目语料、项目词表两个输入定义。允许的请求阶段或已保存结果重建，并不等于可拖入任意外表。未对未知外部模型文件执行代码。

目标“表快照→键与单位映射→筛选→按 df 排序和按 tf 绘云”。图网络、矩阵或向量需专用轴和维度校验。验收不依赖词项重建，外表值与图的来源表逐行一致。

### H　一份结果用于多图和报告

`multi` 输出 7 张图。Studio 的 `figures` 把同一关键词端口同时接两个 PNG（96 DPI/12 个候选、144 DPI/6 个候选）和一个 HTML，产生两张排名、两张词云和一份报告。分别查看了文件和报告中的云标记。`freq-fig` 的词频表给排行和网页，无法用此端口直接做词频云。目标是同数据多种规格、同规格多种编码，单独比较数据变更与版面变更。

### I　补充反例与缓存检查

- `hidden-join` 与 `explicit-join` 的 2,367 行输出同摘要 ac340fc7fd…。`inst-base` 与 `inst-after` 的词簇摘要由 2a1d6e9cd4… 变为 3d44251a56…，机构表均为 df1352574b…。按数据库内各次 artifacts 的 payload_json_gz 解压，逐行保序、对象键排序再做 SHA256，完整值见 [artifacts.csv](artifacts.csv)。没有只比较预览。
- `all` 是异工作区复用 49 项连通测试图，不存在原 review_id，142 行受阻。`meta` 基线机构别名改为 NASA Langley Research Center 到 LaRC，元数据审计 46 行。额外用例保留在账本。
- `orig / same-no-save / layout / restyle` 的输入摘要前缀均为 6b2acfb366，复用文档 240，total_compute_ms 依次为 11.128、0、10.202、10.36。无保存重跑命中 result_reuse_source，另两项均经历保存。不能用这次毫秒值推断大规模收益。
- 压力图只建立语料、分词、其余全为同一分词的词频叶子。未加检测字段的原始检查器每种规模连续运行 9 次。35/100/300/600 节点的图 JSON 分别 27,022/77,332/232,730/465,830 字节，检查中位数 9.894/43.939/103.323/249.789 ms，最大 64.130/88.925/119.330/280.340 ms。是 debug 构建、极端同类扇出、单机顺序运行，不能当作发行版帧耗时、真实大图分布或渐近复杂度证明。

<a id="boundary"></a>

### J　补充回归验证

以下六条只用隔离的工程测试输入，分别验证词表冲突和预览边界，不属于研究样本。均使用同版 Compute 的 --input、--output 和 --threads 4，检查输出 JSON，摘要及耗时见[账本](cases.csv)。下列说明给出构造请求所需的全部非默认值，文档按所列顺序输入。

- **rule 系列**　stage=tokens，唯一文档 doc_id=d，tokens 只有 Alpha。规则 m 为 standard_terms，source 为 Alpha，target 为 Beta。规则 s 为 stopwords，source 为 Beta。后缀 1 再加 x 为 exclusion_terms，source 为 Alpha，后缀 0 不加。options 中 audit、include_tokens 为 true，conflict_resolution 分别为 priority、first_match。未加 x 时，priority 的 audit_table 是 m 替换、s 删除，最终 0 词，first_match 仅 m 替换，最终保留 Beta。加 x 时两者仅 x 删除。说明“冲突处理”的含义会延伸到映射后过滤。
- **preview-boundary**　stage=raw，options 中 preview_stages、include_tokens、audit 为 true。doc_id 用从 0 开始的十进制字符串。raw_text 以单个空格连接重复 50、51、49、48、47、52 次的 Alphaaa。filtered_documents 逐篇保留相应数量，stage_previews 只有前五篇，tokens 和 applied_tokens 长度都为 50、50、49、48、47。原文片段都是 350 字。
- **preview-length**　同上，三篇原文各由 43 份 Alphaaa 加尾随单个空格组成，再分别追加 5、6、7 个小写 x。输入长 349、350、351，stage_previews 的 raw_text 长 349、350、350。这证明按预览计数会低估实际规模。当前只能据此判断阶段数据中的截断，不能推断其他窗口的显示上限。

## 如何复核

可按 [复核笔记](reproduction.md) 重建隔离测试。全量中间结果不纳入版本库。[schemas.csv](schemas.csv) 从真实非空结果及运行样本合并得到 62 个结果键、740 个字段组合，类型表示实际 JSON 解码观测，不能代替必填、完整精度或可空契约。未观测字段不可当作永远不存在，未生成的批准分支也不能自动视为没有实现。
