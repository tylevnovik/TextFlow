# 在本地测量 TextFlow 推理进程

`worker/` 是独立的 Rust 命令行工具，直接启动发布版 `textflow-infer.exe`，以协议 2 的标准输入输出接口发送文档。它只需要当前项目的 Rust 工具链和已装好的推理程序、模型库。独立锁文件避免编译本目录下的其他研究引擎。工具不会下载模型、写项目、保存原文或向量。

## 开始测量

1. 在 Studio 模型中心或 Compute 中安装需要的模型。运行 `textflow-compute.exe --models` 可以查看模型库路径和状态。RTen 和专用 CPU 可直接使用。Windows x64 还可使用 [Vulkan GPU](../../docs/semantic.md#vulkan-gpu)，Windows x64 上的 `ort` 和 `directml` 另需安装加速包。
2. 向量、情感、实体识别使用 UTF-8 文本文件，每行一条文档。XNLI 和重排使用含 `text` 和 `pair` 的 JSONL。支持 BOM、LF、CRLF，跳过空白行，保留其他行的空格、顺序和重复项。整个文件上限 128 MiB，每个文本字段上限 256 KiB。请选取模型能完整处理的文本。
3. 在仓库根目录打开 PowerShell，替换下列三个本地路径后运行。程序只向标准输出写一份 JSON。可加 `--output D:\bench\rten.json` 另存到新文件，父目录须存在，已存在的报告不会被覆盖。

```powershell
$worker = 'D:\TextFlow\textflow-infer.exe'
$models = 'D:\TextFlowModels'
$corpus = 'D:\bench\documents.txt'
$manifest = 'tools/inference-bench/worker/Cargo.toml'

cargo run --release --locked --manifest-path $manifest -- `
  --worker $worker --model-dir $models --corpus $corpus `
  --model bge-small-zh-v1.5 --backend rten --threads 6 --batch 16 --repeats 3
```

只指定 `--worker`、`--model-dir` 和 `--corpus` 时，其余选项默认使用示例中的值。`--model` 支持八个内置推理模型。每次可请求 1–256 个线程，1–64 条文本一批，1–1000 轮热运行。最后一批按实际行数发送。请求帧超过 16 MiB 时应调小批量。

`rten_parallel`、`specialized`、`specialized_q8` 和 `specialized_gpu` 支持 `--group` 合并多批发送。用 `--plain` 对照普通向量回复。模型、分组和传输格式见[工作进程工具](worker/README.md)。用[质量对照和自动选参工具](compare-cpu/README.md)检查预测、检索、标签和批次稳定性，或让 `cargo xtask cpu-tune` 在本机为每个后端分别试选线程数和批量。引擎适用范围见[本地 CPU 推理](../../docs/cpu-inference.md)。

## 读懂结果

- `startup_ms` 从创建子进程前计至读完并解析 ready 握手，包含本地模型校验、载入及后端初始化。操作系统可能已缓存文件。首次实际推理发生在随后单列的 `warmup_seconds`。
- 语料加载和请求编码在计时前完成。一个新进程先完整预热一轮，再重复全量语料。每个批次按固定次序写入、刷新、等候并解析回复、验证输出，再发送下一批。每轮耗时 `passes_seconds` 包含进程间传输、分词、填充、推理、池化、归一化、结果编码、解析和校验，不含 Studio 的项目操作、长文分窗、缓存或导出。
- `median_seconds` 为热运行耗时中位数。`texts_per_second` 和 `tokens_per_second` 用单轮文本数和非填充 token 数分别除以该中位数。token 包含特殊标记和模型文档前缀。`last_batch` 标识最后一批行数，`threads` 记录请求的线程数，GPU 和系统调度可能改变实际并发度。
- 校验模型安装凭据中的指纹、后端名、协议、回复条数、token 范围和任务输出。任一行发生截断、向量 L2 长度误差超过 0.00001、分数无效或实体区间有误即失败。握手或批次超过 180 秒未回复时终止进程。仅在完整测量并正常退出后写报告。
- 比较不同后端时，请使用相同的程序、模型、语料、行序、线程和批量，依次运行，核对 `worker_sha256`、`fingerprint`、`corpus_sha256`。语料哈希按原始文件字节计算，包括换行和 BOM。短语料适合验证流程，可靠比较需要足够长且代表实际任务的文本。长度校验不能证明检索质量或不同后端的逐项数值一致性。

## 测试

```powershell
cargo test --locked --manifest-path tools/inference-bench/worker/Cargo.toml
cargo clippy --locked --manifest-path tools/inference-bench/worker/Cargo.toml --all-targets -- -D warnings
```

单元测试使用内存中的合成帧。实机冒烟可准备 33 条文本并使用默认批量，预期每轮 3 批，末批仅 1 条。另给 BGE Small 中文输入一行 550 个“测”，应以超出 token 预算错误退出。已有研究记录保留在 [results](results/)，背景和语料口径见[推理基准](../../docs/benchmark-inference.md)。
