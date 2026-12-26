# 安装与管理本地模型

在左侧打开“模型中心”，也可以从“设置”进入。无需先打开项目。Studio 与 Compute 共用本机模型目录。发行包附带 Rust 推理程序 `textflow-infer.exe`，模型权重与可选加速库均按需安装。首次使用中文向量时可以选择约 24.5 MB 的 **BGE Small 中文 · INT8**。普通分词、TF-IDF、YAKE 和词频统计仍能离线运行。

1. 选择“下载”，核对用途、来源、大小、许可标识和本机保存位置。确认后才会连接模型仓库。下载和校验期间可点顶部的“停止”。网络连接没有响应时，停止可能需要等待当前网络读写返回。
2. 安装完成后，点“校验”可按固定的 SHA-256 确认文件。状态列表只做轻量检查，每次创建推理会话都会重新校验实际载入的字节。
3. 回到工作流，添加所需的[语义分析](semantic.md)节点。向量检索与聚类可共享向量。多个项目共用本机模型。安装模型不会改动项目、工作流或运行历史。

遇到连接中断等临时故障，下载器会在本次安装中为每个文件最多重试两次。服务器支持分段下载时从断点继续，否则重新获取文件，已写入的部分不会重复计入进度。最终仍会核对整个文件的大小和 SHA-256。主动停止或重试失败会清理本次临时文件，保留原有模型。再次安装时会重新下载。

## 按任务选择模型

下载大小按 1 MB 等于 1,000,000 字节计算，含必需的分词器与配置。模型的语言、效果和输入长度各有差异。以下上限按模型分词后的词元计，含特殊标记，文本对共用同一上限。工作流还会依照配置分段或截断，长文请抽查片段与原文。

| 模型编号 | 下载 | 用途和边界 |
| --- | --- | --- |
| `bge-small-zh-v1.5-int8` | 24.5 MB | [中文 BGE](https://huggingface.co/BAAI/bge-small-zh-v1.5) 的 [INT8 版本](https://huggingface.co/Xenova/bge-small-zh-v1.5)。512 维，512 词元 |
| `bge-small-zh-v1.5` | 95.3 MB | 同一中文模型的 FP32 版本。512 维，512 词元 |
| `multilingual-e5-small` | 135.4 MB | [多语言 E5](https://huggingface.co/intfloat/multilingual-e5-small)，384 维，512 词元。跨语言检索可优先试用 |
| `bge-m3` | 585.6 MB | [BGE M3](https://huggingface.co/BAAI/bge-m3) 的 [INT8 版本](https://huggingface.co/Xenova/bge-m3)。使用稠密向量，1,024 维，模型上限 8,192 词元。为控制注意力矩阵的内存开销，本机推理单窗最多使用 2,048 词元，超长正文会自动分窗 |
| `chinese-sentiment-bert` | 103.5 MB | [中文评论情感](https://huggingface.co/monica-2/chinese-sentiment-bert)，256 词元。酒店评论任务训练，只有负面和正面，跨领域请人工抽查 |
| `chinese-ner` | 13.1 MB | [中文实体识别](https://huggingface.co/TomatoMTL/bert-mini-finetuned-ner-chinese-onnx)，512 词元。标签含人名、机构、地名和其他 |
| `minilm-xnli` | 445.2 MB | [多语言自然语言推断](https://huggingface.co/MoritzLaurer/multilingual-MiniLMv2-L6-mnli-xnli) 的 [FP32 ONNX 转换版](https://huggingface.co/onnx-community/multilingual-MiniLMv2-L6-mnli-xnli-ONNX)，512 词元。用于候选标签分类和立场识别，表述会影响结果 |
| `mmarco-reranker` | 135.7 MB | [多语言交叉编码器](https://huggingface.co/cross-encoder/mmarco-mMiniLMv2-L12-H384-v1)，512 词元。联合读取查询和候选片段，适合在初筛之后重排 |

INT8 量化会影响相似度、排序和分类边界。即使两个模型维数相同，也应只比较相同模型和处理策略生成的向量。跨机器复算时保留完整模型目录和运行记录。

自定义分类和立场识别固定使用 FP32 版 MiniLM。测试中，动态量化版本会受同一批其他文本的影响，可能改变同一条文本的判断。FP32 版的下载量和内存需求更大。判断来自文本与候选说法之间的蕴含关系，不能用作事实核查，建议人工抽查临界样本。

## 离线导入和磁盘空间

在联网机器安装后，把对应目录复制到移动介质或目标机器的临时目录。目标机器打开模型中心，点对应条目的“离线导入”，选择目录内的 `config.json`。程序从同一目录读取 `tokenizer.json` 和 `model.onnx`，按内置清单核对后复制到模型库。不要把临时文件直接放入目标模型库。

也可以点“详情”再“复制下载清单”，在联网机器按清单中的固定地址获取三个文件。离线导入接受清单列出的原始文件名、`onnx/` 子目录或统一的本地文件名。不要混用同一名称下的其他版本。只导入清单列出的文件，模型目录中的自定义脚本不会执行。

默认保存在工作区的 `models` 子目录。Windows 通常是 `%LOCALAPPDATA%\com.textflow.studio\models`。模型中心显示模型库的使用量与磁盘剩余空间。安装前会再检查磁盘，重装时要预留另一份模型所需的空间。

若系统盘空间紧张，点模型中心的“更改位置”，选择其他盘上的本地文件夹，核对后点“确认切换”。重启后仍然生效。同一工作区的 Studio、独立计算程序和推理程序共用此设置。切换只会更改模型库位置，原文件保留在原位置。需要旧模型时可离线导入，或点“恢复默认”后确认。

命令行和测试环境可以在启动前设置 `TEXTFLOW_MODEL_DIR`，其优先级高于界面设置。要恢复界面选目录，取消该环境变量后重启。模型库选择保存在工作区的 `native-model-root.json` 中，不随单个项目导入导出。

可运行 `textflow-compute --models` 检查当前目录与已安装状态。若用户数据目录缺失或模型库设置无法读取，程序会报告错误，不会改用系统临时目录。

“移除”仅删除安装记录对应的文件。使用同一模型的所有项目都会受到影响，历史结果仍保留。需要再次计算时请重装对应版本。若显示文件异常，请先校验再重新导入。安装记录缺失、目录含有其他版本或链接时，程序会保留文件并要求核对。

## Windows x64 可选加速包

默认推理采用 RTen。本机需使用 ONNX Runtime CPU 或 DirectML 时，可安装 `ort-directml-x64`。DirectML 需要支持 DirectX 12 的显卡和驱动。速度与硬件、批次、文本长度和模型有关，建议先比较同一任务的运行记录。

下载来自微软发布的 [ONNX Runtime DirectML 1.24.4](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime.DirectML/1.24.4) 和 [DirectML 1.15.4](https://www.nuget.org/packages/Microsoft.AI.DirectML/1.15.4)。下载约 214.8 MB，解包后保留约 36.2 MB 的库与许可文件，安装时建议预留至少 260 MB。离线安装请按下载清单取得两个原始 `.nupkg` 包，放在一起，选择其中一个。只复制 DLL 无法导入。

安装过程校验两个包的大小、摘要与每个保留文件的摘要。加载时再次检查文件并持有只读句柄。安装目录内含 Microsoft DirectML 许可条款、ONNX Runtime 许可文件和第三方声明。TextFlow 初始化 ONNX Runtime 时关闭其遥测。使用前请查阅 Microsoft DirectML 软件许可条款中的数据收集说明，安装后可在加速包目录打开 `DirectML-LICENSE.txt`。

## 复核模型版本

“详情”中的下载清单记录原模型与 ONNX 文件的来源、固定修订号、文件字节和 SHA-256。项目文件不能指定下载地址或本机 DLL 路径。安装过程会向模型仓库发出文件请求，运行时推理在本机完成。

界面中的“原模型许可”来自原模型卡。部分 ONNX 文件由另一家仓库发布，转换仓库可能未单独声明许可。使用或转发前请逐一查阅清单中各来源的具体条款。

所有输入都是形状为“批次 × 词元”的 64 位整数。BERT 模型输入为 `input_ids`、`attention_mask` 和 `token_type_ids`。XLM-R 系列的 BGE M3、XNLI 和重排模型只输入前两项。输出为 32 位浮点数。

- BGE 使用 `last_hidden_state` 首词元，E5 对有效词元求均值，向量再作 L2 归一化。
- 中文情感的 `logits` 第 0 和第 1 项依次是负面、正面。实体识别每个词元有九项，顺序为 `O, B-PER, I-PER, B-ORG, I-ORG, B-LOC, I-LOC, B-MISC, I-MISC`。
- 零样本模型的 `logits` 依次表示蕴含、中性、矛盾。重排输出为每个文本对一个分数。模型分数不能直接解释为经校准的事实概率。
