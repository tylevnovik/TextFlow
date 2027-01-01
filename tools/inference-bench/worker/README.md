# 测量单批和分组推理

从仓库根目录运行工具。请使用和当前代码匹配的推理程序，提前安装待测模型。工具通过标准输入输出调用本地进程，报告只包含测量结果和标识信息。

~~~powershell
$worker = 'D:\TextFlow\textflow-infer.exe'
$models = 'D:\TextFlowModels'
$corpus = 'D:\bench\documents.txt'
$manifest = 'tools/inference-bench/worker/Cargo.toml'
$common = @('--worker', $worker, '--model-dir', $models, '--corpus', $corpus,
            '--model', 'bge-small-zh-v1.5', '--threads', '6', '--batch', '16', '--repeats', '3')

cargo run --release --locked --manifest-path $manifest -- @common --backend rten
cargo run --release --locked --manifest-path $manifest -- @common --backend rten_parallel --group 4
cargo run --release --locked --manifest-path $manifest -- @common --backend specialized --group 4
cargo run --release --locked --manifest-path $manifest -- @common --backend specialized --group 4 --plain
cargo run --release --locked --manifest-path $manifest -- @common --backend specialized_q8 --group 4
~~~

使用 Windows x64 和兼容的 Vulkan 驱动时，可以显式传入 `--backend specialized_gpu --group 4`。工具不会自动把普通 CPU 测试切到 GPU。保持 `TEXTFLOW_GPU_FORCE_TILED` 未设置可观察自动选择结果。设为 `1` 时，内核应为 `vk-tiled`，报告的 `precision` 应为 `fp32`。清除这个变量后再测自动路径。

## 输入

| 模型 | 每条记录 |
| --- | --- |
| BGE Small 中文两个版本、多语 E5 Small、BGE M3 | 一行原文，使用文档前缀 |
| `chinese-sentiment-bert`、`chinese-ner` | 一行原文 |
| `minilm-xnli` | 一行 JSON，`text` 为前提，`pair` 为假设 |
| `mmarco-reranker` | 一行 JSON，`text` 为查询，`pair` 为候选文档 |

例如用以下 UTF-8 JSONL 文件测量 `minilm-xnli`，命令中的 `--corpus` 指向该文件。

~~~json
{"text":"小王坐地铁去上学。","pair":"小王乘坐公共交通出行。"}
{"text":"今天下了一场雪。","pair":"今天的天气晴朗。"}
~~~

每个字段必须是非空文本，最多 256 KiB。整个文件最多 128 MiB。空行会被跳过，其他行的顺序、空格和重复项均保留。文本对只接受 `text`、`pair` 两个字段。使用 `--corpus -` 可从标准输入提供相同的字节流，读到文件尾后开始测试。

## 分组和报告

- `--batch` 控制每个逻辑批的记录数，范围 1 到 64。`--group` 控制一帧最多包含几个批次，范围 1 到 8，两者的乘积最多为 128。默认每帧一批。只有 `rten_parallel`、`specialized`、`specialized_q8` 和 `specialized_gpu` 接受多批请求。`rten` 和 `ort` 只接受单批。使用 `ort` 时在测试模型库安装 `ort-cpu-x64`。
- 工具保留逻辑批边界。请求帧超过 16 MiB 会报错，此时请调小 `--group` 或 `--batch`。每帧收到完整回复后才发送下一帧。
- 支持分组的后端对向量任务默认使用紧凑回复，单批和末批也一样。`reply_format` 为 `f32_le_base64` 时，每帧把向量的原始小端 FP32 字节合并为一个 Base64 字符串。词元数和截断标志按行保留，不改变数值精度。加上无值开关 `--plain` 可改用 JSON 数字数组，对照测量传输与解析的开销。其他任务或后端始终使用 `json`。
- `batches_per_pass`、`frames_per_pass`、`last_batch` 分别表示每轮逻辑批数、请求帧数和最后一批记录数。以 33 条输入、`--batch 16`、`--group 2` 为例，每轮共 3 批，先发 32 条，再发 1 条，合计 2 帧。
- `source_precision` 记录安装模型的精度。`precision` 记录编码器主干线性层的矩阵精度。例如 `specialized_q8` 对 BGE Small 中文 FP32 做运行时量化时，两者分别为 `fp32` 和 `int8`。`activation_quantization` 的 `per_token` 表示专用引擎逐词元量化，`onnx_dynamic` 表示遵循 ONNX 的动态量化，`none` 表示未量化。
- 专用引擎的 `engine` 包含版本、CPU 特性、精度和计算内核。工具会校验这些信息，旧版专用引擎缺少 CPU 特性时需要重新编译。
- 工具检查每条回复的词元数和截断标志。向量要符合维度且具有单位长度，分类和重排的分数要符合维度且为有限值。实体识别检查原文 UTF-8 字节范围、标签和置信度。只有向量任务报告 `max_abs_l2_error`，其他任务该字段为 `null`。
- 启动、整轮预热和各轮热运行分别计时。比较速度时，请保持输入、模型、线程、批次大小和推理程序一致，记录实际分组和精度。输出格式校验无法评估模型质量，量化后的检索、分类或标注质量需另做对照。

## 验证工具

~~~powershell
cargo test --locked --manifest-path tools/inference-bench/worker/Cargo.toml
cargo clippy --locked --manifest-path tools/inference-bench/worker/Cargo.toml --all-targets -- -D warnings
~~~

单元测试只使用内存中的合成输入。计时口径、进程超时及输出文件说明见[上层说明](../README.md)。
