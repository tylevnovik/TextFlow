# 本地神经网络推理实测

本文保留 v0.3.0 及其发布前的测试条件和结果。文中 DirectML 数据仅供历史对照。当前 GPU 使用 Vulkan，ORT CPU 已改用[独立安装包](model-center.md)。新增的并行 RTen、专用 CPU、逐词元量化和质量差异见[本地 CPU 推理引擎](cpu-inference.md)。

2026-12-26，在一台 Windows 11 Pro x64（26200）电脑上测试。CPU 为 Ryzen 7 7800X3D，8 核 16 线程，内存 96 GB，GPU 为 Radeon RX 7900 XTX，Rust 1.101.0。这组数字只适用于本次机器、模型、输入和批次。电源策略、驱动、后台任务、批次中的最长文本都会影响结果。

**默认使用 [RTen](https://github.com/robertknight/rten) 运行 Rust CPU 推理。** 在批量为 16 的中文 FP32 测试中，它在四个 CPU 引擎中吞吐最高，且可直接运行全部八个内置模型。当时可选的 Windows x64 加速包提供 ONNX Runtime（ORT）CPU 和 [DirectML](https://onnxruntime.ai/docs/execution-providers/DirectML-ExecutionProvider.html)。该轮较长的段落以 DirectML 较快，量化短句以 ORT CPU 较快。一次只查少量短句时，先考虑模型加载成本。使用方法见[模型中心](model-center.md)和[语义分析](semantic.md)。

## 发行工作进程复测

下表使用正式发布前的 Windows x64 原生构建，供比较推理后端。v0.3.0 正式包的结果见[发行包的端到端复测](#发行包的端到端复测)。

基线程序 `textflow-infer.exe` 使用第 2 版协议，大小 9,155,072 字节，SHA-256 为 `f7e5e235730b5aff17c37ee9c443e7f4385dff9796034ec1320a4ae646bb26a6`。采用下文相同的分词、冷启动与热运行口径。此次为 6 线程、批量 16。短句取 512 条 ATEC 与 LCQMC 真实样本，段落取 64 条 T2Retrieval 样本。表中给出三次热运行的中位吞吐量，短句启动时间单列。[完整原始记录](../tools/inference-bench/results/worker-protocol2.json)保留各轮耗时、合并 AUC、工作集峰值和模型指纹。

| BGE Small 中文 | 执行方式 | 短句/秒 | 段落/秒 | 短句启动 ms | 短句合并 AUC |
| --- | --- | ---: | ---: | ---: | ---: |
| FP32 | RTen | 803.20 | 119.87 | 154 | 0.9040 |
| FP32 | ORT CPU | 644.07 | 95.05 | 303 | 0.9040 |
| FP32 | DirectML | 1,084.92 | 624.74 | 702 | 0.9040 |
| INT8 | RTen | 1,267.09 | 214.51 | 84 | 0.9006 |
| INT8 | ORT CPU | 1,585.34 | 264.18 | 197 | 0.8999 |
| INT8 | DirectML | 397.93 | 389.55 | 593 | 0.9005 |

两次独立测量的绝对吞吐量有波动。中文 FP32 批量计算中，RTen 仍领先已打包的另一个 CPU 后端。DirectML 在段落上优势明显，短句 INT8 吞吐量则低于两个 CPU 后端。工作进程只负责模型推理。终端用户通过 Compute 或 Studio 发起的完整任务还包含分窗、分析、缓存和结果保存。

## 发行包的端到端复测

[验收程序](../tools/xtask/src/semantic/mod.rs)对独立 Compute 和 Studio 包中的原生程序使用相同的输入、模型与参数。复核时分别记录各场景表格指纹、行数和模型摘要，同时检查缓存限额、中文示例与离线导入。复现命令见[文末](#复现)。

### v0.3.0 正式版

对照 [GitHub Release](https://github.com/tylevnovik/TextFlow/releases/tag/v0.3.0) 的 `SHA256SUMS` 核验三个发行文件。两个 ZIP 中的 Compute、推理程序和示例 Wasm 模块分别一致。两种包各通过 8 个模型、18 个场景的测试。16 个场景的结果表行数和 SHA-256 逐项一致，其余两项验证缓存容量限制和随包中文示例。[完整复测记录](../tools/inference-bench/results/release-v0.3.0.json)包含源码提交、发行文件与模型摘要、运行参数和逐项结果。

以下使用 256 条论文摘要、86 条专利标题和多语言 E5，运行在 RTen CPU 上，使用 6 个线程。分窗内容与查询合计产生 894 个输入。每个包从独立空缓存开始。原样重跑时，所有输入均命中缓存，结果表与首次运行一致。

| 操作 | 独立 Compute（秒） | Studio 随包 Compute（秒） | 缓存命中 | 重新推理 |
| --- | ---: | ---: | ---: | ---: |
| 首次运行 | 11.635 | 10.095 | 0 | 894 |
| 原样复跑 | 0.569 | 0.596 | 894 | 0 |
| 一处等长修改 | 1.646 | 1.451 | 885 | 9 |

每种情况各测一次，计时含进程通信和结果读写。测试期间另有安装验证、编译或回放任务。两种包内的计算程序相同，耗时差异不能用来判断哪种分发形式更快。

### 原生开发版基线

[开发构建的逐次记录](../tools/inference-bench/results/release-native.json)保留了正式发布前的原始测量。该构建使用 0.2.0 开发版本号，和 2026 年 5 月发布的旧版安装包采用不同的引擎。

| 342 条论文与专利，E5 | 独立 Compute 包（秒） | Studio 便携包中的 Compute（秒） | 命中输入数 | 实际推理输入数 |
| --- | ---: | ---: | ---: | ---: |
| 首次运行 | 10.058 | 9.413 | 0 | 894 |
| 原样复跑 | 0.605 | 0.538 | 894 | 0 |
| 一处等长修改 | 1.481 | 1.381 | 885 | 9 |

计时含进程往返、序列化和结果读取，每种情况各测一次。后台还有构建和回放任务。同一二进制在两次测量中存在波动，不能据此比较两种分发形式的速度。容量受限时，640 条缓存测试数据有 400 条命中，计算结果与禁用缓存相同。

使用[原生计时程序](../tools/inference-bench/README.md)对上文同一组 512 条中文短句再次计时。各后端每轮均得到 6,987 个词元，无截断。BGE FP32 的热运行中位吞吐量为 RTen 885、ORT CPU 750、DirectML 1,138 条/秒。BGE INT8 依次为 1,408、1,803、436 条/秒。实际排序取决于硬件、模型精度和输入长度。

## 首轮工作进程与计时方法

执行 `textflow-infer.exe` 的工作区 release 构建，`opt-level = 2`，本次文件 9,151,488 字节。工作进程单独发布，模型和加速库均按需获取。下表来自[工作进程逐轮记录](../tools/inference-bench/results/worker.json)。每个组合启动新进程，设 6 个 CPU 线程，每批 16 条，完成一整轮预热，另跑三轮，表中列出中位耗时换算的吞吐量。用时包括 Rust 分词、前向计算、池化、L2 归一化、进程间 JSON 传输和测试程序解析回复。启动至 ready 另计，包含模型校验和载入。上层分窗、缓存、分析、导出和界面刷新另计。

| BGE 精度 | 后端 | 短句/秒 | 段落/秒 | 短句进程启动 ms | 短句峰值 MiB | 段落峰值 MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| FP32 | RTen 0.28.0 | 854.17 | 131.59 | 142 | 191 | 191 |
| FP32 | ORT 1.24.4 CPU | 757.58 | 105.38 | 292 | 256 | 256 |
| FP32 | ORT 1.24.4 + DirectML 1.15.4 | 1123.60 | 656.61 | 617 | 287 | 287 |
| INT8 | RTen | 1335.97 | 218.43 | 79 | 58 | 113 |
| INT8 | ORT CPU | 1762.28 | 292.51 | 187 | 123 | 176 |
| INT8 | ORT + DirectML | 441.74 | 399.20 | 484 | 125 | 125 |

短句来自 [C-MTEB/ATEC](https://huggingface.co/datasets/C-MTEB/ATEC) 和 [LCQMC](https://huggingface.co/datasets/C-MTEB/LCQMC)，共 512 句、6,987 个非填充词元。段落来自 [T2Retrieval](https://huggingface.co/datasets/C-MTEB/T2Retrieval) 的语料库，筛选长度 100 至 180 字符，按记录 ID 的 SHA-256 排序取前 64 条，共 8,409 个非填充词元。这里只测段落吞吐量，未用这 64 条评估检索质量。所有输入均未截断。

峰值为 Windows 进程工作集，包含共享页，未计显存。DirectML 通过 ORT 注册执行提供程序。设备初始化失败时报错，成功运行时部分算子仍可能由 ORT 在 CPU 上执行。可选包下载两个微软 NuGet 文件，共 214,751,266 字节，保存校验过的 x64 库与许可文件共 36,226,346 字节。工作进程限定模型和加速库来源，拒绝项目自定义 DLL，单测也覆盖 `ORT_DYLIB_PATH` 不能覆盖实际载入位置。

### 可选后端的遥测范围

[发布工作进程](../crates/textflow-infer/src/windows.rs)和[对照程序](../tools/inference-bench/src/main.rs)创建 ORT 环境时均显式调用 [`with_telemetry(false)`](https://docs.rs/ort/2.0.0-rc.15/ort/environment/struct.EnvironmentBuilder.html#method.with_telemetry)。该版本的 Rust 接口在环境初始化时调用 [`DisableTelemetryEvents`](https://onnxruntime.ai/docs/api/c/struct_ort_api.html)，出错会中止初始化。设置适用于 ORT CPU 和 DirectML 后端所用的 ORT 环境。

这项设置只关闭 ORT 自身的遥测事件。[DirectML 1.15.4](https://www.nuget.org/packages/Microsoft.AI.DirectML/1.15.4) 随附的 `DirectML-LICENSE.txt` 第 2(a) 条说明软件可能收集使用信息并发送给微软。ORT 的开关无法保证 DirectML 组件、Windows 或驱动程序的其他诊断机制同步关闭。本次核对了调用路径与许可说明，未做网络抓包。希望完全避开这两个可选推理库时，可保留默认的 RTen 后端。

## 同一模型在五条执行路径上的对照

[独立测试程序](../tools/inference-bench/)使用独立的 Cargo 工作区和锁文件，额外的 [Candle](https://github.com/huggingface/candle)、[tract](https://github.com/sonos/tract) 等依赖仅供开发者比较。这里的 ORT CPU 使用微软 [1.32.0 独立包](https://github.com/microsoft/onnxruntime/releases/tag/v1.32.0)，DirectML 仍用微软 NuGet 版本。两组 ORT CPU 版本和计时范围有差异，不能跨表推算传输开销。

使用 [BAAI/bge-small-zh-v1.5](https://huggingface.co/BAAI/bge-small-zh-v1.5) 的配置、分词器和 FP32 safetensors（95,827,648 字节），以及 [Xenova ONNX](https://huggingface.co/Xenova/bge-small-zh-v1.5/tree/main/onnx) 的 `model.onnx`（94,851,877 字节）。逐一比对 ONNX 的 69 个初始化张量，允许矩阵转置，数值全部与原权重相同。原文件额外的 pooler 两个张量和 position_ids 不参与对比。FP32 安装量含分词器和配置共 95,291,778 字节。当前可安装模型的清单和校验规则见[模型中心](model-center.md)。

所有后端采用相同的 token ID、句段 ID 和 attention mask，按该批最长输入右填充。取最终层的 CLS 向量，归一化到单位长度，输出 512 维。推理前单独分词，先测第一批，再预热每个批次，另测三轮取中位数。吞吐量包含构造后端张量、前向、CLS 提取和归一化，分词、加载、写文件和评价单独计算。每个设置都用新进程。单条模式只取两个语料各 32 句，批量模式使用全部 512 句，填充后共 12,112 个词元。单条数字用于观察延迟趋势。

| FP32 后端 | 单线程批 16 句/秒 | 六线程批 16 句/秒 | 六线程批 1 句/秒 | 批 16 六线程峰值 MiB |
| --- | ---: | ---: | ---: | ---: |
| Candle 0.11.1 | 114.2 | 290.3 | 140.8 | 191 |
| tract 0.23.12 | 168.9 | 405.7 | 360.2 | 195 |
| RTen 0.28.0 | 180.0 | 834.7 | 467.8 | 123 |
| RTen 预打包权重 | 188.6 | 858.4 | 550.7 | 169 |
| ORT CPU | 190.3 | 641.5 | 725.6 | 185 |
| ORT + DirectML | 未测 | 1168.6 | 98.9 | 216 |

预打包在六线程批 16 模式下将 RTen 吞吐量提高约 2.8%，峰值工作集增加约 46 MiB，默认关闭。单条时 ORT CPU 在本机更快。DirectML 单条模式有较高的调度成本。完整 38 组数据包括线程数、分词、模型加载、首批、各轮耗时和质量指标，见 [engines.json](../tools/inference-bench/results/engines.json)。

### 量化与质量

从 ATEC 和 LCQMC 测试集各取 128 对。以 `textflow-v1/{dataset}/{row_index}` 的 SHA-256 升序选取，抽样不读取标签，分别包含 20 和 66 个正例。以句对向量余弦作打分，计算 ROC AUC。下面的已知正例首位率以 86 个正例的左句为查询，从全部 256 个右句中寻找原配右句，同分按样本顺序排。其余候选缺少完整相关性判定，因此该指标只适合检查同一批数据上的排序差异。

| 六线程批 16 | 句/秒 | 合并 AUC | 与 Candle 平均余弦 | 已知正例首位率 |
| --- | ---: | ---: | ---: | ---: |
| RTen FP32 | 834.7 | 0.9040 | 1.00000 | 94.19% |
| RTen `model_quantized.onnx` | 1098.4 | 0.9006 | 0.99092 | 94.19% |
| ORT CPU `model_quantized.onnx` | 1533.2 | 0.9005 | 0.99096 | 94.19% |
| RTen `model_int8.onnx` | 1180.4 | 0.9001 | 0.96473 | 95.35% |
| ORT CPU `model_int8.onnx` | 828.7 | 0.9010 | 0.96469 | 95.35% |

所有 FP32 后端在批 16 六线程上与 Candle 基准的归一化向量最大分量差均小于 0.000001，ATEC AUC 为 0.7481，LCQMC 为 0.9367，已知正例 MRR 为 0.9628。两组语料难度不同，合并 AUC 只用于横向对照。小样本不足以据此预测其他领域的准确率。

模型中心的 `bge-small-zh-v1.5-int8` 采用 `model_quantized.onnx`，权重 24,010,842 字节，含配置与分词器 24,450,743 字节。这个版本在本次样本上更接近 FP32 向量。量化模型的激活范围会随同一批中的其他输入而变。缓存按有序批次保存 INT8 结果，FP32 按每条输入保存。更换模型、后端或处理规则后应重新校准相似度阈值，避免混用不同模型的向量。

## 自然语言推断与量化的影响

零样本分类和立场识别共用 [MiniLMv2-L6-MNLI-XNLI](https://huggingface.co/MoritzLaurer/multilingual-MiniLMv2-L6-mnli-xnli)。使用同一配置和分词器，标签索引 0、1、2 分别为蕴含、中性、矛盾。对照 [ONNX 导出](https://huggingface.co/onnx-community/multilingual-MiniLMv2-L6-mnli-xnli-ONNX/tree/ca5daf3d11b6c4b3143b1f4602a2edfb64c3ad7e/onnx) 的两个候选版本后，模型中心只保留 **FP32**。该结论只针对这个模型。前面的 BGE INT8 在相似度任务中表现接近 FP32。

评测读取 [facebook/xnli](https://huggingface.co/datasets/facebook/xnli) 的中英文测试集。每种语言 5,010 对，三类各 1,670 对。两个版本都用 RTen、6 线程、按前提与假设总字符数稳定排序、批量 16。模型输出取最大 logit 的类别，不另调阈值。未发生截断。

| 版本 | 安装量 MB | 中文准确率 | 英文准确率 | 中文蕴含命中数 | 英文蕴含命中数 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [原 INT8 候选](../tools/inference-bench/results/xnli-int8-full.json) | 124.5 | 53.33% | 53.21% | 245 / 1670 | 162 / 1670 |
| [选用 FP32](../tools/inference-bench/results/xnli-fp32-full.json) | 445.2 | 72.06% | 78.88% | 1224 / 1670 | 1236 / 1670 |

另以 `textflow-v1/xnli/{row_index}` 的 SHA-256 升序，从两种语言各取相同的 512 个记录编号。对比逐条、每批 16 条、按长度排序再每批 16 条三种输入方式。在 [INT8 候选记录](../tools/inference-bench/results/xnli-int8.json)中，单条改为按长度组批后，中文有 21 至 26 对换了预测类别，英文有 23 至 29 对。采用 [FP32](../tools/inference-bench/results/xnli-fp32.json) 后，RTen、ORT CPU 与 DirectML 在本次抽样中各自更换批次前后都没有类别变化，最大 logit 差小于 0.00001。这项对照采用相同工作进程源码、独立构建和不同的固定目录清单，在其他开发任务同时运行期间完成，单轮用时仅供检查。每份记录都保留混淆矩阵，行表示真值，列表示预测，按 0、1、2 排列。

当前 `minilm-xnli` 模型指纹为 `6cf354045da57376d2bc6768b9c2f6d2dc047722834cf2626ebdc4782f3af69b`。原候选指纹 `5b982c5b5990903b98e3acd558cbc97414cfeafdb3463bdd2877215efe4d42be` 仅用于开发对照。若需独立复核原候选，请在单独的开发源码副本中将该项精度改为 `int8`，仅将其 ONNX 文件的 remote 改为 `onnx/model_int8.onnx`，大小 107,415,176 字节，SHA-256 为 `55614f3c7da74184742eaa0006b978744437aa91de9ba4913db42f94d7844a8f`。仓库和修订号不变。重新构建该副本的 Compute 和工作进程，在单独的 `TEXTFLOW_MODEL_DIR` 下安装并按同样方式运行。两种目录不混用。

**适用边界**　测试集衡量三类自然语言推断。把候选主题改写成假设后再比较，或将长文分窗合并为立场，仍需对实际语料抽样复核。发布版小例中，对“一只猫坐在沙发上”的判断，“没有任何一只猫在沙发上”得到反对，较短的“沙发上没有猫”误判为支持。验收记录保留 `short_negation_correct` 这一结果，不将模型误判固化为期望答案。

## 首轮发布版分析与导出

首次验收在临时工作区使用已安装的离线模型。启动 Compute 时只保留系统搜索路径，在独立的临时模型库中验证一次中文实体模型的离线导入、校验和移除。原有模型库只读。报告记录二进制、语料和模型指纹，语义表按键排序后计算 SHA-256，未保存原文、向量或本机路径。完整的 16 个场景见 [release.json](../tools/inference-bench/results/release.json)。

首轮基准从 [OpenAlex](https://developers.openalex.org/) 抽取 2017 至 2024 年 256 篇论文摘要，按原始倒排位置恢复文本，保留作者记录中首个可用的机构和主主题所属领域。从 [美国专利申请样本](https://huggingface.co/datasets/AiMasterful/uspto-patents-sample) 取 86 条带受让方、申请年和 CPC 的标题，按 2024 至 2025 年的申请日分组。专利样本缺少摘要，研究字段采用首个 CPC 的前四位，论文年份采用发表年。各来源字段和时间含义有差异。这是流程验证样本，不能将关联分数解读为真实的技术转移或因果效应。另见[研究指标说明](semantic-research.md)。

- **全文集**共 342 条，255 个机构名称，57 个学科或 CPC 标签。多语言 E5 以 448 字符为窗口上限，结合精确近邻、混合检索、聚类、主题、PCA 和研究分析。九个研究表都有输出，包括 430 条论文与专利关联候选、36 行年度漂移和 342 行新颖度。检查匹配文献早于目标年份。
- **中文摘要子集**按正文实际含汉字筛出 13 篇。OpenAlex 标记 31 条记录语言为中文，部分只有英文摘要。该子集同时启用 14 个语义节点，覆盖 HNSW、UMAP、BM25 融合检索、重排、去重、主题与关键词、中文情感、实体、零样本分类、立场等。验证了 12 个实体的原文 UTF-8 偏移、分类概率、候选集合和重排次序。18 份非空语义与研究 CSV 与 JSON 的行数和关键列相符，XLSX 含 22 个工作表，另有 HTML 和 20 张 PNG。检查文件结构和内容字段，图表美观度另需目检。
- **模型与接口**覆盖 `--models`、`--model-verify`、`--model-import`、`--model-remove`、`--embed`、`--search`、`--output`、`--export --reports`、`--vector-cache` 和 `--stdio` 错误恢复。BGE M3 用于分句，另测标题加正文分段及过滤后词项输入。默认 RTen 运行全部八个模型，历史版本的 `--accelerated` 另测两个后端，现行命令只对照 ORT CPU 与 RTen 的 BGE FP32 向量。
- **另设十条手写用例**，单独检查酒店评论情感方向、立场三类、两种候选主题和包含英文、表情的实体。跨分窗的多字节文本按 UTF-8 字节偏移回查原文。通过这些回归检查只说明数据衔接与已测用例符合预期。中文实体模型在中英混排中可能只识别英文姓名的一部分，例如将“Jack Smith”只标出“Jack”。

| E5 全集一次执行 | 进程往返秒 | 命中输入数 | 实际推理输入数 |
| --- | ---: | ---: | ---: |
| 空缓存 | 8.366 | 0 | 894 |
| 原样复跑 | 0.374 | 894 | 0 |
| 在副本中仅替换一个字母 | 1.172 | 885 | 9 |

这里的 894 条包含摘要窗口和检索查询。上表是包含启动、序列化、写出和读取 JSON 的单次墙钟时间。热缓存与空缓存两次的语义和研究表逐项相等。INT8 修改测试保持文字长度不变，触发一个批次重算。另取 32 个标题与一个查询使用 FP32，替换一条正文后 32 条复用，1 条重算。对中文 INT8 重做这次长度变化较大的编辑，批次顺序随长度改变，两批均需重算，结果与禁用缓存完全相同。

### 超长输入与进程异常的复核

首轮工作进程与第一份端到端记录保留了升级前的原始测量。第 2 版协议的推理吞吐量见文首。新增的单窗注意力上限为 2,048 个词元，含前缀和特殊标记。较短模型仍执行自身上限。超过任一上限的行只返回词元数和 `truncated` 标志，不执行前向计算，也不返回截断文本的向量、分类分数或实体。主进程从原始文本重新分窗。输入为单独的查询且无法拆分时会提示缩短。按协议版本区分向量缓存，旧缓存不会混入新结果。

实测 BGE M3 对连续 513 个 U+FDFA 字符得到 2,054 个词元，2,048 个同样的字符超过模型上限，报告 8,192。两条都跳过前向计算，同批前后的短句仍各自得到有效向量。另用 160 个该字符检查多语言 E5、重排、两标签分类和立场分析，正文拆成两段，普通对照句保持一段。复跑各表逐项相等。混合溢出批次会按原始顺序分成若干可执行的连续子批，INT8 分数可能随批次组成改变。

独立进程测试还覆盖缺失帧终止符、超长请求、回复格式错误、意外退出和推理后端不符。模拟子进程握手后暂停读取，向管道发送约 66 KB 的请求，在 100 ms 发出取消信号，约 124 ms 返回取消结果。同一调用方重新开启会话后可处理下一条请求。这里的时间用于定位阻塞写入问题，不能作为所有设备或负载的延迟上限。

## 复现

[独立计时工具](../tools/inference-bench/README.md)直接启动原生推理程序。该开发工具会额外核对用户库中的安装记录。先指定单独的测试用户库，使用模型中心或 Compute 的 `--model-import` 离线导入待测模型。若用完整包，可直接从程序旁的 `bundled-models/<模型编号>/` 导入。日常运行 Studio 或 Compute 无需此步骤。准备 UTF-8 文本文件，每行一份不超过模型上限的文本。定长和长短混排语料请分开记录。在相同的输入、线程、批量与工作进程版本下比较后端。测试 Vulkan GPU 时把 `rten` 换成 `specialized_gpu`。安装 `ort-cpu-x64` 后可改成 `ort`。

```powershell
$bin = 'D:\TextFlow\Compute'
$env:TEXTFLOW_MODEL_DIR = 'D:\TextFlow\models'
$bench = 'D:\TextFlowBench'
$manifest = 'tools/inference-bench/worker/Cargo.toml'
& "$bin\textflow-compute.exe" --model-import bge-small-zh-v1.5 "$bin\bundled-models\bge-small-zh-v1.5"
cargo run --release --locked --manifest-path $manifest -- `
  --worker "$bin\textflow-infer.exe" --model-dir $env:TEXTFLOW_MODEL_DIR `
  --corpus "$bench\documents.txt" --model bge-small-zh-v1.5 `
  --backend rten --threads 6 --batch 16 --repeats 3
```

[端到端验收](../tools/xtask/src/semantic/mod.rs)需要八个本地模型和实际的论文、专利语料。使用完整 Compute 包时，`TEXTFLOW_MODEL_DIR` 可指定新建的空用户库。请提供 Compute 查询格式的 `query.json`，包含至少 32 条编号唯一的文档、标题、年份、中英文正文、机构、来源与研究领域，至少五条含中文。报告路径必须尚不存在。普通测试不会联网获取这些数据。

混合检索的固定查询是“机器学习”。若中文原文含这个词，验收要求实际命中 BM25。其他语料若无词面命中，先核实回退原因、余弦分数和原始排名，再从首篇中文原文取前 48 个字符单独运行 `zh_hybrid_control`。对照必须产生词面命中。验收按权重、排名和常数独立复算 RRF 的两项贡献与总分，核对重排前后五个候选的身份，并检查重排分数降序排列。若首段只有标点或停用词，请换用有内容的中文材料。报告保留命中数、计数和摘要，不写入查询原文。

```powershell
$scratch = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ("tf-eval-" + [guid]::NewGuid()))
cargo xtask verify-semantic-release --exe "$bin\textflow-compute.exe" `
  --model-dir $env:TEXTFLOW_MODEL_DIR --corpus "$bench\real\query.json" `
  --scratch $scratch.FullName --threads 6 --report "$scratch\release.json"
```

下面的 Cargo 测试使用新编译的推理程序。请先将 `TEXTFLOW_MODEL_DIR` 指向已安装全部八个模型的测试用户库。可以像上文一样，从完整包逐个离线导入。

```powershell
$env:TEXTFLOW_INFER_TEST_BACKEND = 'rten'
cargo test --locked -p textflow-infer --release --test verified_models -- --ignored
```

装好 `ort-cpu-x64` 后为验收脚本添加 `--accelerated`，并按需单独设置 `TEXTFLOW_INFER_TEST_BACKEND`。Cargo 测试对八个模型逐一比对官方分词器生成的词元数，包括检索前缀、成对文本、特殊标记、截断与右填充。另检查中英 NLI 类别顺序、文本对重排、组合字符、重复实体、表情偏移和拒绝超长或缺失终止符的请求。

OpenAlex 引用次数随时间改变。复跑同一语料要保留原始响应、来源说明和 `query.json`。首轮输入 SHA-256 为 `36e8000807d9d370246d756e684f598099c1cb0e32060d588942b0e1e6341bc3`。新工具对任意语料报告吞吐量和校验信息。历史标注集上的 AUC、XNLI 准确率以及不同引擎的权重对齐数据保留在原始记录中。
