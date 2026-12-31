# 工作流重构验收

[审查基线](README.md) · [原研究任务](validation.md) · [使用指南](../workflow-system.md)

## 外部材料复算

[集成测试](../../crates/textflow-core/tests/composition/field_cases.rs)通过项目命令向临时目录导入真实材料、保存工作流、运行、重开和读取归档。只记录来源、行号、摘要和汇总。原文、模型和临时项目均不随测试入库。普通离线回归不需要这些材料。要重测本节，准备有权使用且摘要相同的文件，设置两个目录，执行以下命令。源站内容改变时测试会停止，不能沿用旧数字。

```powershell
$env:TEXTFLOW_FIELD_MATERIAL = (Resolve-Path 'target/workflow-system/field-material').Path
$env:TEXTFLOW_FIELD_MODELS = (Resolve-Path 'models').Path
$env:TEXTFLOW_MODEL_DIR = $null
$env:TEXTFLOW_NATIVE_RESOURCES = (Resolve-Path 'resources').Path
cargo build --locked -p textflow-infer
cargo xtask test-workflows
$env:TEXTFLOW_TEST_WASM = (Resolve-Path 'target/plugin-sdk/wasm32-unknown-unknown/release/term_share.wasm').Path
$env:TEXTFLOW_INFER_BIN = (Resolve-Path 'target/debug/textflow-infer.exe').Path
cargo test --locked -p textflow-core --test composition field_cases:: -- --ignored --nocapture --test-threads=1
```

### 评论、情感与跨表示对照（C、F）

使用 [ChnSentiCorp 酒店评论](https://github.com/SophonPlus/ChineseNlpCorpus/blob/master/datasets/ChnSentiCorp_htl_all/ChnSentiCorp_htl_all.csv)，本地命名为 `Hotel.csv`。SHA256 为 `1d414b9c65caf3a836abdb4efded621968502ad3338e1a9d885ae131c86083f0`。沿用[基线的 24 条样本和排除条件](validation.md)，两个原标注类别各 12 条。原标注只作为评价输入。

- 词项路径清洗 HTML 和网址，最短词长为 2，得到 377 行频次表。分类与向量路径读取导入正文。运行前用 Ctrl+K 核对读取范围，模型读原文时务必在导入前落实脱敏要求。
- 中文情感模型的最高分类分数不设放行下限。11 正、13 负，对照原标注匹配 23/24。正向为目标类，ROC AUC 为 0.993056，平均精度为 0.993590。小样本且按长度筛选，不用于估计模型在酒店行业的准确率。
- 两个模型各产生一张文档向量表。对同一张表分别做球面 K 均值、余弦 K 中心点分组，各 3 组，最多 30 轮。按语料内次序构造矩阵，使用同一余弦评估器，再做两次独立重启。调整兰德指数（ARI）比较同一批对象的两套归属，允许组号不同。

|文档表示|方法|平均轮廓系数|重启一 ARI|重启二 ARI|
|---|---|---:|---:|---:|
|BGE 小型 INT8，512 维|球面 K 均值|0.060217|1|0.021785|
|同上|余弦 K 中心点|0.087723|1|0.021430|
|多语种 E5 小型，384 维|球面 K 均值|0.007991|0.124099|0.102387|
|同上|余弦 K 中心点|0.023623|1|0.109191|

同一表示跨算法的 ARI 为 0.421570、0.104588。只读两个历史成员表，按文档编号一一配对，球面 K 均值跨模型的 ARI 为 0.260054。两次全新项目得到相同数值。重启后归属变化明显，不能仅凭图上的三种颜色认定存在三个稳定主题。

将成员表的 object_id 改名为 doc_id，将向量输入摘要按编号附到该表，再按编号和 input_digest 两列连接分类结果。两次连接都得到 24 篇有效评论，按组和决策计数后均有 5 个非空单元，合计 24。分别抽查首个单元，反查到 8 篇与 10 篇独立原文，与单元计数相等。两个通路的输入范围可能不同，例如段落向量、去标题和去除首尾空白时，需先检查未匹配记录再解释。

### 开放题编码（D）

[Go 2024 H1 公开问卷报告](https://go.dev/blog/survey2024-h1-results)保存为 `go-h1.html`，SHA256 为 `5b0889fd49ecbb5069af796c70d151822639fa010aa80b1ce87ef59c435dcc6d`。按 HTML 顺序取第 4 至 12 段 blockquote，截去署名，解码引号和省略号，合并空白。九段跨问题摘录用于检验工作流，不代表问卷总体。

MiniLM XNLI 对性能与部署、学习资源、语言生态三个候选类别的最高分计数为 5、4、0。门槛为 0.6 时只放行 1 条，8 条待确认。实际送入复核队列 8 条，测试代码只对其中 1 条模拟核定。保存该版本后，在仅含历史输入、分数、裁决、应用复核的工作流中将门槛降至 0。重开核对 9 条分数标识完全一致、原待确认数仍为 8、新判定无待确认、只匹配 1 个复核编号。没有独立真值，未计算准确率或分类曲线。

### 变量相关与可核对的热图（A、H）

运行 `cargo test --locked -p textflow-core --test composition ntrs_correlation -- --nocapture`。用 NASA 论文项目 240 篇，在空白画布插入「词频指标的秩相关」。这个简化流程得到 853 个词项，次数、覆盖篇数、词长、篇均值四列形成 16 个格子。对次数与覆盖篇数的结果另用逐项计数求两倍平均秩和整数积和公式复核，Spearman 为 0.995111518，Pearson 为 0.999427830，未舍入的差值都小于 1e−13。上游一步定位到唯一一行相关结果，展开来源能查到 853 行观测。改用 Pearson 时保留已完成的词频计算。试验检查 SVG 的配对数和色标。

`cargo xtask smoke --figures-only` 使用同一项目自带的完整论文工作流，沿用原词频筛选，保留 398 行。该路径的结果不与简化流程混在一起。仅检查控件存在无法识别图片解码延后的空白帧，回放额外检查每张实图自身的中间区域，排除页头、图题和导出按钮。

运行 `cargo test --locked -p textflow-core --test composition batch_evidence -- --ignored --nocapture`。固定这 853 个词项的证据，重开项目，作为普通表输入读回。逐个查询词项、逐页比较全部字段。2,447 条贡献记录、2,499 次命中一致，包含词序区间、原文和定位方式。该次本机调试版一次性追溯从 5.455 秒降至 0.209 秒，单次观察只用于定位重复读取，不用于推断发行版性能。另用 `keyword_workflow` 的 `paper_keywords` 测试在修改原文后核对标题、导入关键词、正文的普通语境与图表追溯。

### 从历史表继续（G、H、I）

`cargo test --locked -p textflow-core --test composition resume::`。以 NASA 论文原始频次表为输入，更新一个词云或共同上游的两个图，核对 110 篇、112 次，核对未执行文件输出与原画布摘要。把两张表换位并改掉右表的值后，两次历史运行分别得到各自的连接结果。另在临时项目中改动归档所属节点、切换输入、插入人工复核、制造一条下游缺列。验收包括拒绝过期预览和错误来源、保留有效分支与上次成果。

### 外部结果、词云、排行与插件（G、H）

普通 `cargo xtask test-workflows` 在隔离项目中从随附 NASA 论文与专利项目的真实词频端口写出 CSV，另检查上文的批量追溯。外部材料命令用 24 篇评论复做同一操作。两组数据的处理配置、词条和分母分开核验。

1. 用空项目把 CSV 作为文件快照接入。检查预报的行数，删除临时测试源 CSV，关闭来源项目。目标项目不导入正文。
2. 直接映射 tf 为云中权重、df 为排行数值。另一条支路先将 tf 转成整数，再经手动检查并按摘要安装的 Rust 插件“词频占比”分析。设置最低次数为 1 并保留次数，用返回的次数和百分比分别生成云与排行。分母为传入插件的所有行的 tf 之和。
3. 逐行核对词、词次和百分比。四张图分别输出 SVG，另接一份四图 HTML。前三个不同口径的排行按数值降序、同值按词序独立复算前 15 项。两份云的表与 SVG 字节均相同。关闭、重开和再次运行后重新核对。直接映射可回到输入文件中的记录，插件分支只追到插件输出，不将输出行号充当输入行号或虚构文档。

|来源|词项行数|传入的词次合计|最高次数|最高覆盖篇数|最高占比|
|---|---:|---:|---:|---:|---:|
|混合项目，沿用自带配置|526|1,887|115|110|6.09%|
|评论，沿用本节 C 的配置|377|563|22|18|3.91%|
