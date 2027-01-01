# 安装与管理本地模型

**完整离线包可以直接运行[语义分析](semantic.md)。** 当前 Studio 便携包带有 `textflow-infer.exe` 和下表的 11 个模型。首次启动无需联网，也不会把权重再复制到工作区。新建文本向量时默认使用 **BGE Small 中文**（FP32）。也可选 INT8 或多语言模型。已有节点沿用保存的设置。

换电脑时请完整复制并解压便携包。保留程序旁的 `bundled-models` 目录，里面的模型、分词器与配置共 1,742,557,953 字节，约 1.74 GB。旧版 v0.3.0 未附带模型。直接从源码启动也不会自动准备权重。若缺少模型，可按下文离线导入。

从侧栏或“设置”打开“模型中心”，无需打开项目。点“本机已有”核对来源，点“校验”按固定 SHA-256 检查文件。列表仅作轻量检查，每次新建推理会话时都会再核验实际载入的字节。

- **内置** 表示直接读取程序目录中的只读文件。更换用户库、移除用户副本、导出项目都不会移动或删除内置模型。
- **用户库** 表示使用本机另外安装的副本。同名副本优先。若该副本有异常，请先校验，再修复或移除它。程序会报告异常，避免悄悄换用其他来源。
- **可选加速包** 仅在 Windows x64 选择 ONNX Runtime CPU 时需要。默认 CPU 推理无需此包。

## 按任务选择模型

文件大小按 1 MB 等于 1,000,000 字节计算，含必需的分词器与配置。模型的语言、效果和输入长度各有差异。以下上限按模型分词后的词元计，含特殊标记，文本对共用同一上限。工作流还会依照配置分段或截断，长文请抽查片段与原文。

| 模型编号 | 大小 | 用途和边界 |
| --- | --- | --- |
| `kokoro-zh` | 91.91 MB | [Kokoro 1.1](tts.md)，中文男女声、美式英语 Maple、Sol、Michael、Fenrir。 |
| `kokoro-v1` | 112.28 MB | [Kokoro 1.0](tts.md)，8 种中文、20 种美式英语和 8 种英式英语音色。 |
| `lvdou-tts` | 0.116 MB | [绿豆 TTS](https://github.com/di404/lvdou-tts)，中文语音合成。内置拼音转换，输出 24 kHz 单声道。仅限非商业用途。 |
| `bge-small-zh-v1.5-int8` | 24.5 MB | [中文 BGE](https://huggingface.co/BAAI/bge-small-zh-v1.5) 的 [INT8 版本](https://huggingface.co/Xenova/bge-small-zh-v1.5)。512 维，512 词元 |
| `bge-small-zh-v1.5` | 95.3 MB | 同一中文模型的 FP32 版本。512 维，512 词元 |
| `multilingual-e5-small` | 135.4 MB | [多语言 E5](https://huggingface.co/intfloat/multilingual-e5-small)，384 维，512 词元。跨语言检索可优先试用 |
| `bge-m3` | 585.6 MB | [BGE M3](https://huggingface.co/BAAI/bge-m3) 的 [INT8 版本](https://huggingface.co/Xenova/bge-m3)。使用稠密向量，1,024 维，模型上限 8,192 词元。为控制注意力矩阵的内存开销，本机推理单窗最多使用 2,048 词元，超长正文会自动分窗 |
| `chinese-sentiment-bert` | 103.5 MB | [中文评论情感](https://huggingface.co/monica-2/chinese-sentiment-bert)，256 词元。酒店评论任务训练，只有负面和正面，跨领域请人工抽查 |
| `chinese-ner` | 13.1 MB | [中文实体识别](https://huggingface.co/TomatoMTL/bert-mini-finetuned-ner-chinese-onnx)，512 词元。标签含人名、机构、地名和其他 |
| `minilm-xnli` | 445.2 MB | [多语言自然语言推断](https://huggingface.co/MoritzLaurer/multilingual-MiniLMv2-L6-mnli-xnli) 的 [FP32 ONNX 转换版](https://huggingface.co/onnx-community/multilingual-MiniLMv2-L6-mnli-xnli-ONNX)，512 词元。用于候选标签分类和立场识别，表述会影响结果 |
| `mmarco-reranker` | 135.7 MB | [多语言交叉编码器](https://huggingface.co/cross-encoder/mmarco-mMiniLMv2-L12-H384-v1)，512 词元。联合读取查询和候选片段，适合在初筛之后重排 |

INT8 量化会影响相似度、排序和分类边界。即使两个模型维数相同，也应只比较相同模型和处理策略生成的向量。跨机器复算时保留完整模型目录和运行记录。

自定义分类和立场识别固定使用 FP32 版 MiniLM。测试中，动态量化版本会受同一批其他文本的影响，可能改变同一条文本的判断。FP32 版的文件和内存需求更大。判断来自文本与候选说法之间的蕴含关系，不能用作事实核查，建议人工抽查临界样本。

## 离线导入和磁盘空间

若显示“内置异常”，先点“校验”，再看“恢复说明”。便携版请把同一版本的完整压缩包重新解压到空目录，安装版请用原安装程序重装。不要用“更改位置”指向 `bundled-models`。

“语音”分类里的两版 Kokoro 都可直接使用。离线导入时，从同版本程序的 `bundled-models/kokoro-zh/`（1.1）或 `bundled-models/kokoro-v1/`（1.0）里选 `tokens.txt`。保留同目录下的 `kokoro.tfk`、`voices.bin`、`lexicon-zh.txt`、`lexicon-us-en.tfe`，以及 1.1 的 `am_michael.bin` 和 `am_fenrir.bin` 或 1.0 的 `lexicon-gb-en.tfe`。程序会核对整套文件。原始 ONNX 需要先转换。

如果曾在用户库手动导入四音色版 `kokoro-zh`，它会优先于新版内置副本。关掉程序后，将用户库里的旧目录完整备份并移出用户库，重新启动后校验内置模型即可。只用过便携包内置模型的用户无需这一步。

绿豆 TTS 在“语音”分类中。语音权重、拼音权重与转换模块作为一套安装并校验。离线导入时将 `lvdou.lvd`、`g2p.zg2u` 和 `g2p.wasm` 放在同一目录，任选一个文件。可从完整包的 `bundled-models/lvdou-tts/` 取得。语音合成使用本机 CPU，不受语义推理加速选项影响。详见[朗读与合成](tts.md)。

若缺少语义模型且无法连接下载站，可以从完整包的 `bundled-models/<模型编号>` 或另一台机器的用户库取得该模型目录。将目录复制到移动介质，点目标机器对应条目的“离线导入”，选择其中的 `config.json`。程序从同一目录读取 `tokenizer.json` 和 `model.onnx`，按内置清单核对后复制到用户库。请勿把这三个文件直接放进用户库，缺少安装记录会导致校验失败。

也可以点“详情与文件来源”再点“复制下载清单”，在联网机器按清单中的固定地址获取三个文件。离线导入接受清单列出的原始文件名、`onnx/` 子目录或统一的本地文件名。不要混用同一名称下的其他版本。只导入清单列出的文件，模型目录中的自定义脚本不会执行。

也可直接点“下载”，核对来源、体积、许可和保存位置。确认后才会连接模型仓库。临时网络故障时，每个文件最多重试两次，服务器支持时续传。下载或校验期间可点顶部的“停止”，可能需等待当前网络读写返回。停止或重试失败会清理本次临时文件，保留原有模型。再次安装时会重新下载。

用户库默认在工作区的 `models` 子目录。Windows 通常是 `%LOCALAPPDATA%\com.textflow.studio\models`。模型中心分别显示内置和用户库用量。安装前会再检查磁盘，重装时要预留另一份模型所需的空间。

若系统盘空间紧张，点模型中心的“更改位置”，选择其他盘上的本地文件夹，核对后点“确认切换”。同一工作区的 Studio、独立计算程序和推理程序共用此设置，重启后仍然生效。原文件保留在原位置。需要旧模型时可离线导入，或点“恢复默认”后确认。要把内置文件放到其他盘，可在目标盘安装 Studio 或完整解压便携包。

命令行和测试环境可以在启动前设置 `TEXTFLOW_MODEL_DIR`，它仅指定用户库，优先级高于界面设置。要恢复界面选目录，取消该环境变量后重启。模型库选择保存在工作区的 `native-model-root.json` 中，不随单个项目导入导出。

在程序目录运行 `.\textflow-compute.exe --models`。顶层 `directory` 是用户库。每个条目的 `state` 是状态，已就绪的条目用 `path` 表示实际目录，`bundled` 为 `true` 表示正在使用随包文件。若模型库设置无法读取，程序会报告错误，不会改用系统临时目录。

移除用户库副本只删除安装记录对应的文件。所有项目都会切回同名内置版本，历史结果保留。若没有内置版本，重新计算时需要补齐对应模型。安装记录缺失、目录含有其他版本或链接时，程序会保留文件并要求核对。

## Windows x64 可选加速包

要选推理引擎，去“设置 → 本机计算 → 推理引擎”。默认使用 RTen CPU。新设置用于新建的语义方案和独立模型节点，已有工作流请双击画布上的模型节点修改。

程序内置的[并行 RTen 和专用 CPU 引擎](cpu-inference.md)共用八个语义模型，无需重新下载权重。专用 CPU 的量化方式可能影响排名、标签和实体范围。复核历史结果时，沿用原引擎和批次设置。

从 v0.4.2 起，Windows x64 用户还可以在语义分析的“推理引擎”选 [Vulkan GPU](semantic.md#vulkan-gpu)。它和 RTen 共用同一份模型，只需要兼容的显卡驱动。

要运行 ONNX Runtime CPU，请在模型中心的“加速包”中下载 `ort-cpu-x64`，或执行 `textflow-compute.exe --model-install ort-cpu-x64`。下载来源是微软 [Microsoft.ML.OnnxRuntime 1.24.4](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.24.4)。仅需这一个包，下载约 125.2 MB，解包保留约 14.6 MB，安装时建议预留 160 MB 以上。

离线安装请保留原始文件名 `microsoft.ml.onnxruntime.1.24.4.nupkg`。点击“离线导入”选中该文件，或执行 `textflow-compute.exe --model-import ort-cpu-x64 D:\离线包`，将路径替换为包所在目录。再运行 `textflow-compute.exe --model-verify ort-cpu-x64` 核验。只复制 DLL 无法导入。

程序校验 NuGet 包及提取文件的大小和 SHA-256。只安装两个 x64 库、ORT 许可与第三方声明，并生成安装记录。推理前再次校验并锁定文件，从核验过的绝对路径加载 `onnxruntime.dll`，关闭 ORT 遥测。

### 旧引擎和版本锁迁移

DirectML 已退役。旧安装目录、流程与运行记录保留。新版本不会使用 `ort-directml-x64` 中的 DLL，也不会用别的引擎代跑。需要严格复现旧结果时请保留原程序、模型、运行库和快照。

1. 旧默认引擎为 DirectML 时，先在“设置 → 本机计算 → 推理引擎”明确选择新默认值。已有流程请另存副本，双击每个受影响的模型节点，展开专家参数，修改“推理引擎”后保存。GPU 选 Vulkan（`specialized_gpu`），CPU 可选 RTen（`rten`）或独立安装后的 ORT（`ort`）。
2. 旧流程已选 `ort` 时可保留该选择，仍需安装新包。旧包和新包的 ORT 同为 1.24.4，库文件不同。新引擎标识为 `ort/1.24.4+cpu`，首次运行重新计算向量。
3. 对已保存的 Compute 请求，只改副本。逐个核对语义方案中的 `backend` 和 `model_versions`。切换到内置引擎时移除旧包这一项，保留权重锁。选用 `ort` 时把旧包一项替换为 `ort-cpu-x64` 与新包核验输出中的 `model_sha256`，不能沿用原摘要。也可为新实验省略整个版本表，让程序重新绑定，再逐一核对输出摘要。用相同输入对照行序、相似度、排名和标签后再决定是否采用新结果。

## 复核模型版本

程序目录中的 `bundled-models.json` 记录随包模型清单，`model-licenses` 保存许可和来源声明。也可在内置模型的“详情与文件来源”中点“复制来源清单”，核对原模型与 ONNX 文件的来源、固定修订号、文件字节和 SHA-256。项目文件不能指定下载地址或本机 DLL 路径。加载内置模型和离线导入均无需访问模型仓库。

界面中的“原模型许可”来自原模型卡。部分 ONNX 文件由另一家仓库发布，转换仓库可能未单独声明许可。使用或转发前请逐一查阅清单中各来源的具体条款。

所有输入都是形状为“批次 × 词元”的 64 位整数。BERT 模型输入为 `input_ids`、`attention_mask` 和 `token_type_ids`。XLM-R 系列的 BGE M3、XNLI 和重排模型只输入前两项。输出为 32 位浮点数。

- BGE 使用 `last_hidden_state` 首词元，E5 对有效词元求均值，向量再作 L2 归一化。
- 中文情感的 `logits` 第 0 和第 1 项依次是负面、正面。实体识别每个词元有九项，顺序为 `O, B-PER, I-PER, B-ORG, I-ORG, B-LOC, I-LOC, B-MISC, I-MISC`。
- 零样本模型的 `logits` 依次表示蕴含、中性、矛盾。重排输出为每个文本对一个分数。模型分数不能直接解释为经校准的事实概率。
