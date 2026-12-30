# 离线比较 CPU 推理质量

这个开发工具让同一个 `textflow-infer` 可执行文件，用多种 CPU 后端处理同一组请求。模型必须已安装。工具不下载模型、不连接项目，也不把语料或预测写入报告。计时和吞吐量请用[工作进程测速工具](../README.md)。

默认只比较 CPU。要比较 Vulkan，在 Windows x64 上为质量或吞吐量命令显式指定 `--backends rten,specialized_gpu`。设置 `TEXTFLOW_GPU_FORCE_TILED=1` 可验证 FP32 分块回退。查看报告的 `engine` 字段区分 `vk-coop` 和 `vk-tiled`。自动模式在设备不支持协作矩阵时也会使用分块路径。用 `--check-group 6` 检查分组送入同一引擎时的输出一致性。

## 运行

在仓库根目录执行。将路径替换为已准备的本地文件，输出路径应当尚不存在。

```powershell
cargo xtask compare-cpu `
  --worker '<textflow-infer.exe>' --model-dir '<模型库>' `
  --model bge-small-zh-v1.5 --corpus '<句对.jsonl>' `
  --order length --batch 16 --threads 6 --output '<新报告.json>'
```

始终先执行 `rten` 作为参考。默认还比较 `rten_parallel` 和 `specialized`，使用中文 BGE FP32 或 MiniLM XNLI 时还会比较 `specialized_q8`。该路径在加载时量化这两个模型的 FP32 权重，推理时按词元量化激活。已有 INT8 权重的 BGE 等模型直接复用 `specialized`。可用 `--backends rten,specialized` 限定本轮后端，或用 `--backends rten` 单独复核早期协议 2 的工作进程。

默认保留文件顺序（`--order source`），批量 16，线程数 6。`--order length` 按原文和配对文本的 Unicode 标量总数稳定升序排列，推理后恢复输入顺序再评测。相似度句对先展开成两个独立输入。主对照使用协议 2 的普通单批请求，每个后端收到完全相同的请求字节。指纹包括程序、模型、原始语料及实际批次。跨报告比较时核对这些指纹和参数，尤其不要将动态量化模型在不同批次上的变化视为后端差异。

加 `--check-group 6` 可按测速时的发送方式再跑一遍支持分组的后端。逻辑批次与排序保持不变，每帧最多发 6 批。分组数可设 1 到 8，乘批量后最多 128 条。向量使用紧凑回复，比较前将普通 JSON 数值还原到 FP32，其余任务使用 JSON。报告的 `grouped.changed_rows` 统计相对同一后端单批预测发生变化的行数，`frames` 记录实际帧数。

加 `--check-stability` 可以独立检查逐行缓存是否会受到分批和线程数影响。每个后端各自以本轮结果为参考，额外执行一次批量为 1 的推理和一次线程数为 1 的推理，每次只改一个参数，跳过原本就为 1 的设置。`stability` 单列批量、线程数、请求指纹和 `changed_rows`。即使首选标签没变，任一向量分量、分类得分、实体标签、区间、顺序或置信度有变化都会计入。可再看 `labels_changed`、`spans.changed`、`top1_changed` 区分数值变化和决策变化。此检查只适用于本机、本次版本和输入。

## 输入

UTF-8 JSON 数组或每行一条记录的 JSONL。保留重复记录，不做分窗。输入文件最大 32 MiB，向量模型最多 4,096 个输入（2,048 个句对），其他任务最多 20,000 条。任一输入截断、模型指纹不匹配、回复条数或逐行词元数改变、数值非有限、向量维度或归一化异常，均中止评测。单个工作进程的时限为 600 秒，报告只在全部后端成功后输出。以下每行示例对应不同的测试文件。

| 任务 | 一条记录 | 评测内容 |
|---|---|---|
| 四个向量模型 | `{"text":"城市公交","query":true}` | 相对同一模型 RTen 向量的平均和最小余弦、最大分量误差 |
| 向量模型的二元句对 | `{"sentence1":"火车站","sentence2":"铁路车站","score":1}` | 额外报告 ROC AUC、正例数和已知正例首位命中数 |
| 情感分类 | `{"text":"酒店干净","label":"positive"}` | 类别变化数、准确率、混淆矩阵 |
| MiniLM XNLI | `{"text":"有人散步。","pair":"有人在走路。","label":0}` | 同上，两个字段合为一个模型输入 |
| 实体识别 | `{"text":"北京","entities":[{"start":0,"end":6,"label":"LOC"}]}` | UTF-8 字节边界检查、标签和区间完全相同的实体匹配数、微平均 F1、变化的文本数 |
| 重排 | `{"text":"学校在哪","pair":"学校在市中心","score":1}` | 同一查询下的首位变化组数、有正例组的平均倒数排名 |

句对必须带 `score`。向量输入的 `query` 默认为 `false`，句对可给左句指定 `query`，右句始终按文档编码。其他任务的标注字段可整份省略，此时只比较预测差异。分类标签接受模型目录中的标签名或从 0 开始的索引。情感类别依次为负面、正面，XNLI 为蕴含、中性、矛盾。混淆矩阵行是真值，列是预测。实体标签不带 BIO 前缀，区间为左闭右开。

相似度和重排的 `score` 均为 0 或 1。AUC 基于句对余弦，平分算半，单一类别返回 `null`。首位命中用标为 1 的每条左句在全部右句中找原配，同分按原始行序。其他配对缺少完整相关性判断，不能据此推断实际检索召回率。若全部为正例，另报前五命中数、平均倒数排名 MRR 和反向结果 `reverse`。反向沿同一得分矩阵按列排序，不更换查询前缀。

重排按完全相同的查询文本分组，只比较至少两个候选的组，同分保留原始行序。没有正例组时 MRR 返回 `null`。实体的 `max_matched_score_delta` 仅比较区间和标签完全相同的实体，无匹配时返回 `null`。预测与参考均无实体时 F1 返回 `null`。没有金标准时，分类的 `predictions` 按标签顺序统计预测数，实体的 `vs_rten` 仅表示与 RTen 的一致性。

## 复现本地样本

自备 JSONL 可直接用 `cargo xtask compare-cpu`，无需下面的步骤。复核[历史基准](../../../docs/benchmark-inference.md)时，可在本机用已经取得的 ATEC、LCQMC 与 XNLI 测试集，以及 T2Retrieval 语料库生成相同的子集。保留原始记录顺序。抽样会将原文写到指定的新目录，源数据和抽样目录都应放在仓库外，勿上传。只有下列 Parquet 转换示例需要开发机已安装 Python 和 PyArrow，产品和评测工具均不依赖它们。

将 Parquet 文件依次命名为 `atec.parquet`、`lcqmc.parquet`、`nli/zh.parquet`、`nli/en.parquet` 和 `t2.parquet`，在本地开发环境中运行以下示例。若已经按同样格式准备好 UTF-8 JSONL，可跳过转换。

```python
import json
from pathlib import Path
import pyarrow.parquet as pq

source, output = Path("<Parquet 目录>"), Path("<新 JSONL 目录>")
output.mkdir()
for name in ("atec", "lcqmc", "t2", "nli/zh", "nli/en"):
    data = pq.ParquetFile(source / (name + ".parquet"))
    target = output / (name.replace("nli/", "xnli-") + ".jsonl")
    with target.open("xb") as out:
        for batch in data.iter_batches(batch_size=1024):
            for row in batch.to_pylist():
                if name == "t2" and not 100 <= len(row["text"] or "") <= 180:
                    continue
                out.write((json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n").encode())
```

```powershell
cargo xtask cpu-samples --source '<JSONL 目录>' --output '<新样本目录>'
```

抽样器只读取本地文件，`manifest.json` 保留源文件和样本的行数、SHA-256。默认以 `textflow-v1/{dataset}/{row_index}` 的 SHA-256 升序抽样，下标从 0 开始。用 `--order length --batch 16` 比较，按报告中的 `frames_sha256` 核对实际推理请求。输入文件、抽样方法和用途如下。

| 样本文件 | 选取方法与用途 |
|---|---|
| `pairs-256.jsonl`、`pairs-2048.jsonl` | 按 `atec` 和 `lcqmc` 顺序分别取前 128、1,024 对并拼接，评估中文相似度 |
| `rerank.jsonl` | 以上两个完整测试集按原始顺序合并，只保留同一左句兼有正负候选的组。用同义句判断近似评估重排，本地样本 105 组、217 行 |
| `xnli-zh.jsonl`、`xnli-en.jsonl` | 两种语言均使用 `xnli` 取相同的前 512 行，评估三分类 |
| `parallel.jsonl` | 沿同一个 XNLI 抽样顺序，取 512 个不重复的中英文前提句对。双方都按文档编码，检查双向翻译句检索。须使用同一版本、逐行对齐的语言文件，程序额外核对标签和重复前提的对应关系 |
| `t2.jsonl` | 在 100–180 个 Unicode 标量的段落中按记录 ID 字符串的 SHA-256 升序取前 64 条。可检查向量、实体和情感预测漂移，无人工标注 |

复核完整 XNLI 时，每种语言使用测试集原始顺序的全部 5,010 条。以下代码接在上面的 Python 转换示例后。为与完整评测文件的字节指纹一致，使用带空格的 JSON 和 CRLF，文件名带 `-full` 以区别于 512 行样本。

```python
for language in ("zh", "en"):
    source_rows = (output / f"xnli-{language}.jsonl").read_bytes().splitlines()
    with (output / f"xnli-{language}-full.jsonl").open("xb") as out:
        for line in source_rows:
            row = json.loads(line)
            item = dict(text=row["premise"], pair=row["hypothesis"], label=row["label"])
            out.write((json.dumps(item, ensure_ascii=False) + "\r\n").encode())
```

### 对照参数

比较八个模型时，依次运行同一个可执行文件，统一使用 `--threads 6 --batch 16 --order length`。四个向量模型使用 `pairs-256.jsonl`，两个 BGE Small 版本另测 `pairs-2048.jsonl`，E5 和 BGE M3 另测 `parallel.jsonl`。BGE Small FP32、实体识别和情感分类分别使用完整 `t2.jsonl`。重排使用 `rerank.jsonl`，MiniLM XNLI 分语言使用两个 512 行样本。

复核逐行稳定性时，在上述参数后加 `--check-stability`。四个向量模型各用完整的 `pairs-256.jsonl`（展开为 512 行），MiniLM 用 `xnli-zh.jsonl` 的 512 行。重排、实体和情感沿用上面的完整输入。复核分组时改用 `--check-group 6`，并补测 BGE Small FP32 的 `t2.jsonl`。两种检查均使用同一可执行文件、相同模型指纹和相同基准请求。报告中的后端名称和 CPU 内核、模型与程序指纹均应一并保留。

## 复测工作进程吞吐

`cargo xtask cpu-throughput` 和质量评测共用语料校验、句对展开和长度排序。它把整理后的文档或句对通过标准输入交给 [Rust 计时工具](../worker/README.md)。无需另存文本，报告不含逐条输入和预测。文档必须为单行且不能指定查询前缀。XNLI 和重排的两个字段均按 JSON 字符串传输。

```powershell
cargo build --locked --release --manifest-path tools/inference-bench/worker/Cargo.toml
$bench = 'tools/inference-bench/worker/target/release/textflow-worker-bench.exe'
# 如果设置了 CARGO_TARGET_DIR，计时工具位于该目录的 release 子目录。
$worker = 'D:\TextFlow\textflow-infer.exe'
$models = 'D:\TextFlowModels'
$samples = 'D:\bench\samples'
cargo xtask cpu-throughput --bench $bench --worker $worker `
  --model-dir $models --model bge-small-zh-v1.5 --corpus "$samples\pairs-256.jsonl" `
  --threads 6 --batch 16 --group 6 --rounds 4 --repeats 5 --output D:\bench\bge-speed.json
```

每轮按报告的 `orders` 依次启动各后端，轮流改变起始后端。每个进程载入并完整预热一次，再重复测量。热运行取全部轮次的单次耗时中位数，启动时间独立统计。`speedup` 是同组普通 RTen 热运行耗时中位数除以该后端的中位数。用 `--group 1 --plain` 可以固定为逐批发送及 JSON 数字回复，分开观察调度和传输的作用。常规 RTen 始终使用这套传输方式。用 `--order source` 测试原始行序。默认 `--order length`。不指定 `--group` 时按主程序中固定批量的规则分组。最多 8 批、128 条，并行 RTen 在部分线程可能闲置时会收窄组宽。基准工具使用固定批量，不含主程序对超长文本的动态缩批。

两类报告中，速度报告的 `source_sha256` 应等于质量报告的 `corpus_sha256`。速度报告的 `corpus_sha256` 是展开并排序后传给 Rust 计时工具的字节指纹。相同输入下，程序、模型、总词元数和精度也应相符。不要同时运行多个测速程序。

### 在自己的 CPU 上选线程数和批量

用 `cargo xtask cpu-tune` 在同一型号和环境下逐组试跑。准备一份代表实际工作负载的样本。如果需要验证，再准备一份同格式且内容不重复的样本。短句和长段落建议分开测。下面复用上例中的路径，`new-pairs.jsonl` 是另外准备的验证集。

```powershell
cargo xtask cpu-tune --bench $bench --worker $worker `
  --model-dir $models --model bge-small-zh-v1.5 --corpus "$samples\pairs-256.jsonl" `
  --validation "$samples\new-pairs.jsonl" --threads 4,6,8,12,16 --batch 8,16,32 `
  --rounds 2 --repeats 3 --output D:\bench\bge-grid.json
```

两个列表取所有组合。默认试 4、6、8 线程和每批 8、16、32 条，执行顺序与列表一致。输入按长度排序，分组按固定批量的主程序规则。每个后端分别选择预热后耗时中位数最低的组合，如果完全相同就保留先出现的组合。每次运行会核对模型、程序、输入内容、词元总数和执行精度。

提供 `--validation` 时，先检查展开后的完整输入是否与筛选集重合。每个选中的参数组合在验证集上运行一次完整的后端轮换，各后端均有一次排在第一位，仍按 `--repeats` 指定的次数计时。复测不再调整选择。终端打印每个后端的选中参数，`--output` 指定的新文件还会保存全部原始计时。报告不含原文或预测。省略验证集时只提供初选结果。

- `selected[].validation_speedup` 比较各自选参后的验证吞吐量，参照组是同样做过筛选的 RTen。`trials`、`validation` 内每次试跑自己的 `speedup` 仍与同一组参数下的 RTen 比较。
- 选参不评价模型精度。尤其原始 INT8 的 RTen 结果可能随批量改变。切换前用 `cargo xtask compare-cpu` 和实际下游任务核对结果。
- 选参不会改写项目或设备配置。Compute 用 `--threads` 传线程数，在 JSON 请求的 `options.semantic` 中填写 `backend` 和 `batch_size`。`group` 由主程序自动决定。

### 复现 Windows x64 对照

完整的测试条件和结论见[专用 CPU 引擎说明](../../../docs/cpu-inference.md)。[质量记录](../results/cpu-quality-windows-x64.json)按 `workloads` 的键关联[工作进程与 Compute 耗时](../results/cpu-speed-windows-x64.json)和[参数筛选与复测记录](../results/cpu-tuning-windows-x64.json)，`sample` 对应上文的样本文件名。复测时用 `cargo xtask compare-cpu` 生成同格式质量记录，可同时检查稳定性和分组。

| 工作负载 | 文件 | 测速参数 |
| --- | --- | --- |
| `bge`、`bge-int8`、`e5`、`m3` | `pairs-256.jsonl` | 512 条短句，4 个向量模型 |
| `bge-long`、`ner-t2`、`sentiment-t2` | `t2.jsonl` | 64 段，中文 BGE Small FP32、实体、情感 |
| `xnli-zh-512` | `xnli-zh.jsonl` | 512 对，MiniLM |
| `rerank` | `rerank.jsonl` | 217 对，mMARCO |

每个后端在启动顺序中各占一次首位。FP32 权重模型设置 4 轮，其余设置 3 轮，每轮预热 1 遍，计时 5 遍。每次启动到首遍结束的毫秒数等于同一进程的 `startup_ms` 加上 `warmup_seconds` 的 1,000 倍。`first_pass_ms` 取这些和的中位数，操作系统文件缓存可能已热。`median_abs_deviation_seconds` 是各次热运行耗时相对中位数的绝对偏差中位数。

**参数筛选。** 用中文 BGE Small FP32 分别测短句和段落。测试 6、8、12、16 线程与每批 4、8、16、32、64 条的所有组合，再加上 1 和 4 线程、每批 16 条，共 22 组。除主表的 6 线程、每批 16 条外，各组运行 2 轮，每轮预热 1 遍再计时 3 遍，每项显式指定 `--group` 为线程数、8 和 ⌊128 / 每批条数⌋ 三者中的最小值，普通 RTen 始终为 1。这样在 6 线程、每批 32 条时也能保留原始 4 批与自动调整后 3 批的对照。另测原始行序以及 `--group 1 --plain`，各 2 轮、每轮计时 5 遍，单批传输还测中文 BGE Small INT8 的短句。这些附加对照不参与选参。

参数筛选所在的机器还有其他任务运行。对主表、筛选和附加对照的每一整组，从开始到结束采样两次其他常驻进程的累计 CPU 时间，差值之和除以经过时间，估算后台占用的逻辑处理器数。若超过 2.5 则重测整组，使用第一组不超过阈值的记录，速度高低不参与取舍。56 组中有 17 组因此重测。独立复测和 Compute 的计时按单次进程使用相同的占用上限。各项 `external_cpu_samples` 中最后一个数对应保留的测量，之前的数来自放弃的测量。该方法遗漏中途退出或新启动的进程，无法保证完全隔离。普通的 `cargo xtask cpu-throughput`、`cargo xtask cpu-tune` 不监控其他进程，复测时请自行选择负载较低的时段。

**独立复测。** 对每个后端、每类输入，选热运行耗时中位数最小的一组参数。短句从 `pairs-2048.jsonl` 的两部分各跳过最初的 128 对，去掉任一句出现在筛选集中的句对，剩余 1,792 对展开为 3,584 句。按相同的段落抽样规则取前 320 段，跳过前 64 段并排除与它们完全相同的文本，保留 256 段。按 `orders` 指定的顺序轮换 4 轮，每轮换新进程，预热 1 遍再计时 3 遍。各后端使用各自选中的参数。另用对应参数复核词元数、截断和向量差异。

**分组对照。** 在 `group_selection` 中固定并行 RTen、6 线程、长度顺序。用 `textflow-worker-bench` 的 `--group` 依次测试报告中列出的组宽，再反序测一次，每次预热 1 遍、计时 3 遍。测速工具允许手动固定组宽。Studio 和 Compute 会根据实际批次大小自动调整，例如每批 32 条时，6 线程的并行 RTen 使用 3 批，专用引擎使用 4 批。

内存单独测量。每个用例正序和反序各启动一遍后端，用 `prepare` 和 `grouped` 生成与质量记录中 SHA-256 相同的输入帧，各运行两遍。在 `ready` 后和第二遍输出完成时读取 Windows 进程内存计数器。记录的 `ready`、`end` 为两个时点的工作集字节数，`ready_peak`、`peak` 为相应的进程累计工作集峰值，`private_peak` 为末次读取的峰值提交量。数值只覆盖推理进程。

Compute 整体时间从创建进程前开始，到标准输出读完且进程退出为止。将 `pairs-2048.jsonl` 按原序逐对展开，先左句后右句，取前 32、512 和全部 4,096 条，各写一份 UTF-8 无 BOM 的 CSV。第一列 `id` 从 1 开始，第二列 `text` 为原文，按需加双引号，行尾为 CRLF。每次执行 `textflow-compute.exe --input <CSV> --embed bge-small-zh-v1.5 --backend <后端> --threads 6`，不指定向量缓存或导出路径，捕获 JSON 输出。四轮轮换后端顺序，每次核对命中数、截断数、向量结果表和模型标识。计时不含生成 CSV、解析和比较 JSON 的时间。

`compute.group_check` 另用 256 条不同的合成中文文本核对真实提交组数。以 BGE Small 中文 INT8、6 线程、每批 32 条导出向量，普通 RTen、并行 RTen、专用 CPU 均处理 8 批，分别提交 8、3、2 组。对向量结果表按键排序后计算 SHA-256，普通与并行 RTen 的结果完全一致。

### 在同一台机器对照矩阵内核

`avx2_gemm_check` 是数值检查。哈希按发布版、隔离测试版的顺序列出。两次都在同一台支持 VNNI 的 CPU 上运行，完整引擎名的架构字段相同。末尾的内核字段指首层投影所用算法。已有 INT8 权重中，若一层的整数值都在安全范围内，就无需拆分高低位，该层可直接显示 `rten-i8`。

复核时只在独立源码副本中修改内核选择。令专用投影的 `vnni::Packed::supported` 返回假，并使用相同版本 RTen GEMM 0.28.0 的本地副本。在两个默认执行器中跳过 AVX-512 选择，确认浮点可用 FMA、整数可用 AVX2 且 `may_saturate()` 为真。保持整数分拆判断、权重、分词与其他运算不变。先运行下面的真实模型测试，再按主表的 9 组输入、3 线程、每批 16 条、每组 3 批，对两份工作进程的专用输出使用 `stability` 逐项比较。这种构建仅供测试，不进入安装包。

## 测试

```powershell
cargo test --locked --manifest-path tools/xtask/Cargo.toml --lib cpu::
$env:TEXTFLOW_MODEL_DIR = '<八个已校验模型所在的目录>'
cargo test --locked --release -p textflow-infer --test specialized -- --ignored --test-threads=1
```

第一条命令使用合成帧和随源码保存的实测记录，离线复核文件标识、选参、分组、吞吐和加速比，无需下载权重。Rust 集成测试实际运行工作进程，检查八个模型刚好达到上限和超出一个词元的情形、句子与词元输出、专用后端跨线程和批量的重复性，以及单批和合并发送多批时的顺序和量化边界。针对向量模型还对照紧凑回复与普通 JSON，确认混有截断行时仍能还原相同的向量和词元数。XNLI 的 Q8 得分允许偏离 FP32，测试会核对中英文样例的蕴含、中性和矛盾标签。评估量化对真实任务的影响时，需一并查看带金标准的准确率、混淆矩阵和分类变化数。
